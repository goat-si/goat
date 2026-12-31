package si.goat.mobile.core.media

import android.util.Base64
import java.io.File
import java.net.URLEncoder
import java.util.Locale
import java.util.UUID
import java.util.WeakHashMap
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import org.json.JSONObject
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.artifacts.ArtifactInvalidationEvent
import si.goat.mobile.features.artifacts.ArtifactParityHost
import si.goat.mobile.features.artifacts.ArtifactSavedToWorkspace
import si.goat.mobile.features.bots.avatarPath
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.artifactsByRun
import si.goat.mobile.features.threads.board.decodeRemoteMachineThreadId
import si.goat.mobile.features.threads.openApprovals
import si.goat.mobile.features.threads.openQuestions

internal data class RichMediaRoute(
    val transportEnvironmentId: String,
    val rawThreadId: String,
    val remoteMachine: Pair<String, String>?,
)

internal fun JSONObject.optNonNullString(key: String): String =
    if (isNull(key)) "" else optString(key, "")

internal fun JSONObject.unwrapPayload(key: String): JSONObject =
    optJSONObject(key) ?: optJSONObject("value")?.optJSONObject(key) ?: this

/**
 * Consolidated live [GoatRichContentHost] + [DirectDiskRichMediaHost] + [ArtifactParityHost]:
 * delegates Artifacts RPCs/cache to [LiveGoatRichContentArtifacts] and MCP App sessions to
 * [LiveGoatMcpAppBridge], while owning attachment/workspace media routing and optimistic LRU.
 */
internal class LiveGoatRichContentHost(
    internal val runtime: LiveGoatCoreClientRuntime,
    private val workspaceFlow: StateFlow<WorkspaceSnapshot>,
    private val threadFlows: ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>,
    private val penHttp: LivePenHttp,
    internal val secretStore: SecureSecretStore?,
) : GoatRichContentHost, DirectDiskRichMediaHost, ArtifactParityHost {

    private val linkFlows = ConcurrentHashMap<String, StateFlow<EnvironmentLinkPhase>>()
    private val awaitingFlows = ConcurrentHashMap<String, StateFlow<Boolean>>()
    private val attachmentThreadByKey = ConcurrentHashMap<String, String>()
    private val optimisticLock = Any()
    private val optimisticAttachments = LinkedHashMap<String, HostMediaPayload>(16, 0.75f, true)
    private var optimisticTotalBytes: Long = 0L

    private val artifacts = LiveGoatRichContentArtifacts(this)
    private val mcpApps = LiveGoatMcpAppBridge(this)

    init {
        synchronized(registryLock) { registry[runtime] = this }
    }

    fun recordAttachmentThread(environmentId: String, threadId: String, attachmentId: String) {
        val env = environmentId.trim()
        val tid = HostScopedThreadId.parse(threadId, env).threadId.trim()
        val aid = attachmentId.trim()
        if (env.isNotEmpty() && tid.isNotEmpty() && aid.isNotEmpty()) {
            attachmentThreadByKey["$env::$aid"] = tid
            decodeRemoteMachineThreadId(tid)?.let { remote ->
                attachmentThreadByKey["${remote.nodeId}::$aid"] = tid
            }
        }
    }

    fun cacheOptimisticAttachment(
        environmentId: String,
        threadId: String,
        attachmentId: String,
        name: String,
        mimeType: String,
        bytes: ByteArray,
    ) {
        recordAttachmentThread(environmentId, threadId, attachmentId)
        if (bytes.isEmpty() || bytes.size.toLong() > MAX_OPTIMISTIC_ENTRY_BYTES) return
        val key = "${environmentId.trim()}::${attachmentId.trim()}"
        val payload = HostMediaPayload(
            name = name.ifBlank { attachmentId },
            mimeType = mimeType.ifBlank { "application/octet-stream" },
            bytes = bytes.copyOf(),
            sourceUrl = "local://optimistic/$attachmentId",
        )
        synchronized(optimisticLock) {
            optimisticAttachments.remove(key)?.let { optimisticTotalBytes -= it.bytes.size.toLong() }
            optimisticAttachments[key] = payload
            optimisticTotalBytes += payload.bytes.size.toLong()
            val iter = optimisticAttachments.entries.iterator()
            while (iter.hasNext() && (optimisticAttachments.size > MAX_OPTIMISTIC_ENTRIES || optimisticTotalBytes > MAX_OPTIMISTIC_TOTAL_BYTES)) {
                val eldest = iter.next()
                if (eldest.key == key) break
                optimisticTotalBytes -= eldest.value.bytes.size.toLong()
                iter.remove()
            }
        }
    }

    private fun getOptimisticAttachment(environmentId: String, attachmentId: String): HostMediaPayload? =
        synchronized(optimisticLock) { optimisticAttachments["${environmentId.trim()}::${attachmentId.trim()}"] }

    override fun observeEnvironmentLink(environmentId: String): StateFlow<EnvironmentLinkPhase> =
        linkFlows.computeIfAbsent(environmentId) { envId ->
            workspaceFlow.map { ws ->
                val host = ws.hosts.firstOrNull { it.id == envId }
                when {
                    host?.isOnline == true || runtime.isConnected(envId) -> EnvironmentLinkPhase.CONNECTED
                    ws.connectionState is CoreConnectionState.Connecting && host?.isActive == true -> EnvironmentLinkPhase.CONNECTING
                    ws.connectionState is CoreConnectionState.Reconnecting && host?.isActive == true -> EnvironmentLinkPhase.RECONNECTING
                    else -> EnvironmentLinkPhase.DISCONNECTED
                }
            }.stateIn(runtime.scope, SharingStarted.Eagerly, EnvironmentLinkPhase.DISCONNECTED)
        }

    override fun observeConnection(environmentId: String): Flow<Long> =
        combine(runtime.fastRecovery.connections, observeEnvironmentLink(environmentId)) { connections, link ->
            // A computer behind another one has no connection of its own.
            val carrier = if (environmentId in connections) environmentId else runtime.resolveTransportAndMachine(environmentId).first
            if (link != EnvironmentLinkPhase.CONNECTED) 0L else connections[carrier] ?: connections.values.maxOrNull() ?: 0L
        }.distinctUntilChanged()

    // ---- Artifacts delegation ----
    override suspend fun openArtifactCache(environmentId: String) = artifacts.openArtifactCache(environmentId)
    override suspend fun listArtifacts(environmentId: String) = artifacts.listArtifacts(environmentId)
    override suspend fun getArtifact(environmentId: String, artifactId: String) = artifacts.getArtifact(environmentId, artifactId)
    override suspend fun readArtifactText(environmentId: String, artifactId: String, version: Int) =
        artifacts.readArtifactText(environmentId, artifactId, version)
    override suspend fun setArtifactPinned(environmentId: String, artifactId: String, version: Int, pinned: Boolean) =
        artifacts.setArtifactPinned(environmentId, artifactId, version, pinned)
    override suspend fun renameArtifact(environmentId: String, artifactId: String, title: String) =
        artifacts.renameArtifact(environmentId, artifactId, title)
    override suspend fun setArtifactStarred(environmentId: String, artifactId: String, starred: Boolean) =
        artifacts.setArtifactStarred(environmentId, artifactId, starred)
    override suspend fun deleteArtifact(environmentId: String, artifactId: String, expectedVersion: Int) =
        artifacts.deleteArtifact(environmentId, artifactId, expectedVersion)
    override suspend fun restoreArtifactVersion(environmentId: String, artifactId: String, version: Int, expectedVersion: Int) =
        artifacts.restoreArtifactVersion(environmentId, artifactId, version, expectedVersion)
    override fun subscribeArtifacts(environmentId: String): String? = artifacts.subscribeArtifacts(environmentId)
    override fun unsubscribeArtifacts(environmentId: String, subId: String) = artifacts.unsubscribeArtifacts(environmentId, subId)
    fun handleArtifactUpdatedFrame(environmentId: String, frame: JSONObject): ArtifactInvalidationEvent? =
        artifacts.handleArtifactUpdatedFrame(environmentId, frame)
    override suspend fun createArtifact(environmentId: String, title: String, kind: String, text: String, threadId: String?, projectId: String?) =
        artifacts.createArtifact(environmentId, title, kind, text, threadId, projectId)
    override suspend fun updateArtifact(environmentId: String, artifactId: String, expectedVersion: Int, text: String) =
        artifacts.updateArtifact(environmentId, artifactId, expectedVersion, text)
    override suspend fun promoteArtifact(environmentId: String, threadId: String, path: String, title: String?, kind: String?) =
        artifacts.promoteArtifact(environmentId, threadId, path, title, kind)
    override suspend fun saveArtifactToWorkspace(
        environmentId: String,
        artifactId: String,
        version: Int,
        threadId: String,
        path: String,
        overwrite: Boolean,
    ): HostCallResult<ArtifactSavedToWorkspace> =
        artifacts.saveArtifactToWorkspace(environmentId, artifactId, version, threadId, path, overwrite)

    // ---- MCP App delegation ----
    override suspend fun resolveMcpApp(environmentId: String, threadId: String, itemId: String, revision: String?) =
        mcpApps.resolveMcpApp(environmentId, threadId, itemId, revision)
    override suspend fun openMcpAppSession(
        environmentId: String,
        threadId: String,
        conversationThreadId: String,
        itemId: String,
        bridge: McpAppBridge,
    ) = mcpApps.openMcpAppSession(environmentId, threadId, conversationThreadId, itemId, bridge)

    override suspend fun loadTurnArtifacts(
        environmentId: String,
        threadId: String,
    ): HostCallResult<Map<String, List<TurnArtifactTarget>>> {
        val parsed = HostScopedThreadId.parse(threadId, environmentId)
        val decoded = decodeRemoteMachineThreadId(parsed.threadId)
        val env = decoded?.nodeId ?: parsed.environmentId.ifBlank { environmentId }
        val rawTid = decoded?.threadId ?: parsed.threadId
        val items = threadFlows[HostScopedThreadId.format(env, rawTid)]?.value?.items
            ?: threadFlows[HostScopedThreadId.format(environmentId, parsed.threadId)]?.value?.items
            ?: emptyList()
        val byRun = items.asReversed().artifactsByRun()
        val mapped = LinkedHashMap<String, List<TurnArtifactTarget>>()
        for (item in items) {
            if (item.kind == ThreadMessageKind.ASSISTANT) {
                val targets = (item.artifacts + item.runId?.let { byRun[it] }.orEmpty()).distinctBy { it.artifactId }
                if (targets.isNotEmpty()) mapped[item.id] = targets
            }
        }
        return HostCallResult.Success(mapped)
    }

    override suspend fun loadThreadAttachment(
        environmentId: String,
        threadId: String?,
        attachmentId: String,
    ): HostCallResult<HostMediaPayload> {
        val cleanId = attachmentId.trim()
        if (cleanId.isEmpty()) return HostCallResult.Failure(HostCallError(code = "not_found", message = "Missing attachment id."))
        val optimistic = getOptimisticAttachment(environmentId, cleanId)
        val minted = mintAttachmentRequest(environmentId, threadId, cleanId)
        if (minted is HostCallResult.Failure) return optimistic?.let { HostCallResult.Success(it) } ?: minted
        val (transportEnv, requestPath, relativeUrl) = (minted as HostCallResult.Success).value
        val fetched = downloadAssetPayload(transportEnv, requestPath, cleanId, inferMimeFromName(relativeUrl))
        return if (fetched is HostCallResult.Failure && optimistic != null) HostCallResult.Success(optimistic) else fetched
    }

    override suspend fun fetchThreadAttachmentToFile(
        environmentId: String,
        threadId: String?,
        attachmentId: String,
        sinkFile: File,
    ): HostCallResult<Pair<String, String>> {
        val cleanId = attachmentId.trim()
        if (cleanId.isEmpty()) return HostCallResult.Failure(HostCallError(code = "not_found", message = "Missing attachment id."))
        val optimistic = getOptimisticAttachment(environmentId, cleanId)
        fun fallbackOptimistic(failure: HostCallResult.Failure): HostCallResult<Pair<String, String>> =
            if (optimistic != null) {
                sinkFile.writeBytes(optimistic.bytes)
                HostCallResult.Success(optimistic.name to optimistic.mimeType)
            } else failure

        val minted = mintAttachmentRequest(environmentId, threadId, cleanId)
        if (minted is HostCallResult.Failure) return fallbackOptimistic(minted)
        val (transportEnv, requestPath, relativeUrl) = (minted as HostCallResult.Success).value
        val fetched = downloadAssetToFile(transportEnv, requestPath, sinkFile, cleanId, inferMimeFromName(relativeUrl))
        return if (fetched is HostCallResult.Failure) fallbackOptimistic(fetched) else fetched
    }

    private suspend fun mintAttachmentRequest(
        environmentId: String,
        threadId: String?,
        cleanAttachmentId: String,
    ): HostCallResult<Triple<String, String, String>> {
        val effectiveThreadId = threadId?.takeIf { it.isNotBlank() }
            ?: attachmentThreadByKey["${environmentId.trim()}::$cleanAttachmentId"]
        // A bot chat can open from pool status before its thread card or the fleet list arrives.
        val route = resolveMediaRoute(environmentId, effectiveThreadId) ?: effectiveThreadId?.let { thread ->
            val scoped = HostScopedThreadId.parse(thread, environmentId)
            val owner = scoped.environmentId
            runtime.frames.fleetState.allHostStatuses().values.firstOrNull {
                it.poolOwner?.isReady == true && it.poolOwner.nodeId == owner && runtime.isDirectlyConnected(it.environmentId)
            }?.let { RichMediaRoute(it.environmentId, scoped.threadId, owner to owner) }
        }
        if (route == null || route.rawThreadId.isBlank()) {
            return HostCallResult.Failure(
                HostCallError(
                    code = if (route == null) HostCallError.NOT_CONNECTED else "not_found",
                    message = "Missing thread context for attachment.",
                ),
            )
        }
        val params = JSONObject().put("threadId", route.rawThreadId).put("attachmentId", cleanAttachmentId).apply {
            route.remoteMachine?.let { (nodeId, name) -> put("machine", JSONObject().put("nodeId", nodeId).put("name", name)) }
        }
        val minted = directRpc(route.transportEnvironmentId, "create_asset_url", params)
        if (minted is HostCallResult.Failure) return minted
        val relativeUrl = extractRelativeAssetUrl((minted as HostCallResult.Success).value)
            ?.takeIf(::isAllowedRichAssetPath)
            ?: return HostCallResult.Failure(HostCallError(code = HostCallError.BAD_ANSWER))
        return HostCallResult.Success(Triple(route.transportEnvironmentId, appendMachineQueryIfNeeded(relativeUrl, route.remoteMachine?.first), relativeUrl))
    }

    override suspend fun loadThreadImage(
        environmentId: String,
        threadId: String?,
        source: String,
    ): HostCallResult<HostMediaPayload> {
        val trimmed = source.trim()
        if (trimmed.isEmpty()) return HostCallResult.Failure(HostCallError(code = "not_found", message = "Empty image source."))
        decodeDataUriImage(trimmed)?.let { return HostCallResult.Success(it) }
        val resolved = resolveThreadImageTarget(environmentId, threadId, trimmed)
        if (resolved is HostCallResult.Failure) return resolved
        val (transportEnv, assetPath, fileName) = (resolved as HostCallResult.Success).value
        return downloadAssetPayload(transportEnv, assetPath, fileName, inferMimeFromName(fileName))
    }

    override suspend fun fetchThreadImageToFile(
        environmentId: String,
        threadId: String?,
        source: String,
        sinkFile: File,
    ): HostCallResult<Pair<String, String>> {
        val trimmed = source.trim()
        if (trimmed.isEmpty()) return HostCallResult.Failure(HostCallError(code = "not_found", message = "Empty image source."))
        decodeDataUriImage(trimmed)?.let { dataImg ->
            sinkFile.writeBytes(dataImg.bytes)
            return HostCallResult.Success(dataImg.name to dataImg.mimeType)
        }
        val resolved = resolveThreadImageTarget(environmentId, threadId, trimmed)
        if (resolved is HostCallResult.Failure) return resolved
        val (transportEnv, assetPath, fileName) = (resolved as HostCallResult.Success).value
        return downloadAssetToFile(transportEnv, assetPath, sinkFile, fileName, inferMimeFromName(fileName))
    }

    private suspend fun resolveThreadImageTarget(
        environmentId: String,
        threadId: String?,
        trimmed: String,
    ): HostCallResult<Triple<String, String, String>> {
        val route = resolveMediaRoute(environmentId, threadId)
            ?: return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED))
        val assetPath = if (isAllowedRichAssetPath(trimmed)) {
            appendMachineQueryIfNeeded(trimmed, route.remoteMachine?.first)
        } else {
            val rawPath = trimmed.removePrefix("file://")
            val targetEnv = route.remoteMachine?.first ?: environmentId.trim()
            val threadCwd = resolveAbsoluteWorkspaceCwd(targetEnv, route.rawThreadId)
                ?: return HostCallResult.Failure(HostCallError(code = "invalid_request", message = "Workspace path is unavailable for this thread."))
            val normalizedSource = expandHomeRelativeMediaPath(rawPath, threadCwd)
            val cleanCwd = threadCwd.trimEnd('/')
            val relativePath = if (cleanCwd.isNotEmpty() && normalizedSource.startsWith("$cleanCwd/")) {
                normalizedSource.removePrefix("$cleanCwd/")
            } else normalizedSource
            val params = JSONObject().put("cwd", threadCwd).put("relativePath", relativePath).apply {
                if (route.rawThreadId.isNotBlank()) put("threadId", route.rawThreadId)
                route.remoteMachine?.let { (nodeId, name) -> put("machine", JSONObject().put("nodeId", nodeId).put("name", name)) }
            }
            val minted = directRpc(route.transportEnvironmentId, "workspace_asset_url", params)
            if (minted is HostCallResult.Failure) return minted
            val relativeUrl = extractRelativeAssetUrl((minted as HostCallResult.Success).value)
                ?.takeIf(::isAllowedRichAssetPath)
                ?: return HostCallResult.Failure(HostCallError(code = HostCallError.BAD_ANSWER))
            appendMachineQueryIfNeeded(relativeUrl, route.remoteMachine?.first)
        }
        val fileName = trimmed.substringAfterLast('/').substringBefore('?').ifBlank { "image.png" }
        return HostCallResult.Success(Triple(route.transportEnvironmentId, assetPath, fileName))
    }

    private fun heldRef(scopedOrRawId: String, fallbackEnv: String): HeldThreadRef? {
        val parsed = HostScopedThreadId.parse(scopedOrRawId, fallbackEnv)
        val decoded = decodeRemoteMachineThreadId(parsed.threadId)
        val env = decoded?.nodeId ?: fallbackEnv.ifBlank { parsed.environmentId }
        val tid = decoded?.threadId ?: parsed.threadId
        return if (env.isNotBlank() && tid.isNotBlank()) HeldThreadRef(env, tid) else null
    }

    override fun threadsOnCodexSession(session: String): List<HeldThreadRef> =
        workspaceFlow.value.threads.filter { it.codexSessionId == session }.mapNotNull { heldRef(it.id, it.environmentId) }.distinct()

    override fun heldThreadRefs(): List<HeldThreadRef> {
        val seen = LinkedHashSet<HeldThreadRef>()
        fun addRef(scopedOrRawId: String, fallbackEnv: String) { heldRef(scopedOrRawId, fallbackEnv)?.let(seen::add) }
        workspaceFlow.value.threads.forEach { addRef(it.id, it.environmentId) }
        for (bot in workspaceFlow.value.bots) {
            val home = bot.rosterEnvironmentId.orEmpty()
            (listOfNotNull(bot.sessionThreadId) + bot.chatThreadIds).forEach { addRef(it, home) }
        }
        threadFlows.keys.forEach { addRef(it, "") }
        return seen.toList()
    }

    override fun observeAwaitingUser(environmentId: String, threadId: String): StateFlow<Boolean> {
        val parsed = HostScopedThreadId.parse(threadId, environmentId)
        val decoded = decodeRemoteMachineThreadId(parsed.threadId)
        val scopedKey = HostScopedThreadId.format(decoded?.nodeId ?: parsed.environmentId.ifBlank { environmentId }, decoded?.threadId ?: parsed.threadId)
        return awaitingFlows.computeIfAbsent(scopedKey) { key ->
            val flow = threadFlows[key]
            if (flow != null) {
                flow.map { snap -> snap != null && (snap.openApprovals().isNotEmpty() || snap.openQuestions().isNotEmpty()) }
                    .stateIn(runtime.scope, SharingStarted.Eagerly, false)
            } else {
                workspaceFlow.map { snap ->
                    snap.inboxItems.any { it.requiresAction && (it.threadId == key || it.threadId == threadId) }
                }.stateIn(runtime.scope, SharingStarted.WhileSubscribed(5_000L), false)
            }
        }
    }

    internal fun resolveMediaRoute(environmentId: String, threadId: String?): RichMediaRoute? {
        val explicitEnv = environmentId.trim()
        val parsedThread = threadId?.takeIf { it.isNotBlank() }?.let { HostScopedThreadId.parse(it, explicitEnv) }
        val decodedRemote = parsedThread?.threadId?.let(::decodeRemoteMachineThreadId)
        val rawThreadId = decodedRemote?.threadId ?: parsedThread?.threadId.orEmpty()
        val targetEnv = decodedRemote?.nodeId ?: parsedThread?.environmentId?.takeIf { it.isNotBlank() } ?: explicitEnv
        val route = runtime.resolveRouteTarget(targetEnv)
        if (route != null && runtime.resolveAttachedSocket(route.transportEnvironmentId) != null) {
            return RichMediaRoute(route.transportEnvironmentId, rawThreadId, route.remoteMachine ?: decodedRemote?.let { it.nodeId to it.nodeId })
        }
        if (decodedRemote != null && explicitEnv.isNotEmpty() && runtime.resolveAttachedSocket(explicitEnv) != null) {
            return RichMediaRoute(explicitEnv, rawThreadId, decodedRemote.nodeId to decodedRemote.nodeId)
        }
        return null
    }

    private fun resolveAbsoluteWorkspaceCwd(targetEnv: String, rawThreadId: String): String? {
        val scopedKey = if (rawThreadId.isNotBlank()) HostScopedThreadId.format(targetEnv, rawThreadId) else ""
        val summary = workspaceFlow.value.threads.firstOrNull {
            it.id == scopedKey || (rawThreadId.isNotBlank() && HostScopedThreadId.parse(it.id, it.environmentId).threadId == rawThreadId)
        }
        val fromSummary = summary?.threadCwd?.takeIf(::isAbsoluteWorkspacePath)
            ?: summary?.workspaceRoot?.takeIf(::isAbsoluteWorkspacePath)
        if (fromSummary != null) return fromSummary
        return runtime.frames.allProjects()
            .firstOrNull { (envId, proj) -> envId == targetEnv && !proj.archived && isAbsoluteWorkspacePath(proj.workspaceRoot) }
            ?.second?.workspaceRoot?.takeIf(::isAbsoluteWorkspacePath)
    }

    private fun isAbsoluteWorkspacePath(path: String?): Boolean {
        val trimmed = path?.trim().orEmpty()
        if (trimmed.isEmpty() || trimmed == "." || trimmed == "/") return false
        return trimmed.startsWith("/") || (trimmed.length >= 3 && trimmed[0].isLetter() && trimmed[1] == ':' && (trimmed[2] == '\\' || trimmed[2] == '/'))
    }

    internal fun appendMachineQueryIfNeeded(path: String, machineNodeId: String?): String {
        val node = machineNodeId?.trim().orEmpty()
        if (node.isEmpty() || path.contains("?machine=") || path.contains("&machine=")) return path
        val sep = if ('?' in path) '&' else '?'
        return "$path${sep}machine=${URLEncoder.encode(node, "UTF-8")}"
    }

    internal suspend fun downloadAssetPayload(
        transportEnv: String,
        relativeUrl: String,
        fallbackName: String,
        fallbackMime: String,
    ): HostCallResult<HostMediaPayload> = try {
        val (bytes, headerMime) = penHttp.fetchBytes(transportEnv, relativeUrl)
        val mime = headerMime.substringBefore(';').trim().ifEmpty { fallbackMime }
        HostCallResult.Success(HostMediaPayload(fallbackName, mime, bytes, relativeUrl))
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (error: Throwable) {
        HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED, message = error.message))
    }

    private suspend fun downloadAssetToFile(
        transportEnv: String,
        relativeUrl: String,
        sinkFile: File,
        fallbackName: String,
        fallbackMime: String,
    ): HostCallResult<Pair<String, String>> = try {
        val headerMime = penHttp.fetchToFile(transportEnv, relativeUrl, sinkFile)
        val mime = headerMime.substringBefore(';').trim().ifEmpty { fallbackMime }
        HostCallResult.Success(fallbackName to mime)
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (error: Throwable) {
        HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED, message = error.message))
    }

    internal suspend fun artifactRpc(environmentId: String, method: String, params: JSONObject): HostCallResult<JSONObject> {
        val envId = environmentId.trim()
        if (envId.isEmpty()) return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED))
        val route = runtime.resolveRouteTarget(envId) ?: return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED))
        if (runtime.resolveAttachedSocket(route.transportEnvironmentId) == null) {
            return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED))
        }
        val wiredParams = JSONObject(params.toString()).apply {
            if (!has("machine")) {
                route.remoteMachine?.let { (nodeId, name) -> put("machine", JSONObject().put("nodeId", nodeId).put("name", name)) }
            }
        }
        return directRpc(route.transportEnvironmentId, method, wiredParams)
    }

    internal suspend fun directRpc(transportEnv: String, method: String, params: JSONObject): HostCallResult<JSONObject> {
        if (transportEnv.isBlank() || runtime.resolveAttachedSocket(transportEnv) == null) {
            return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED))
        }
        return when (val res = runtime.performCanonicalRpc(transportEnv, method, params, "crq-${UUID.randomUUID()}")) {
            is CoreValueResult.Failure -> HostCallResult.Failure(
                HostCallError(
                    code = translateRpcErrorCode(res.errorCode) ?: if (res.isUnavailable) HostCallError.NOT_CONNECTED else null,
                    message = res.message,
                ),
            )
            is CoreValueResult.Success -> runCatching { JSONObject(res.value) }.getOrNull()
                ?.let { HostCallResult.Success(it) }
                ?: HostCallResult.Failure(HostCallError(code = HostCallError.BAD_ANSWER))
        }
    }

    private fun translateRpcErrorCode(code: String?): String? = when (code?.trim()) {
        null, "" -> null
        "-32001" -> "permission_denied"
        "-32003" -> "not_available"
        "-32004" -> "not_found"
        "-32009" -> "version_conflict"
        "-32602" -> "invalid_request"
        else -> code.trim()
    }

    internal fun extractRelativeAssetUrl(root: JSONObject): String? {
        val asset = root.unwrapPayload("assetUrl")
        return asset.optNonNullString("relativeUrl").trim().ifEmpty { asset.optNonNullString("url").trim() }.takeIf { it.isNotEmpty() }
    }

    private fun decodeDataUriImage(source: String): HostMediaPayload? {
        if (!source.startsWith("data:image/", ignoreCase = true)) return null
        val comma = source.indexOf(',')
        if (comma <= 0) return null
        val meta = source.substring(5, comma)
        if (!meta.contains(";base64", ignoreCase = true)) return null
        val mime = meta.substringBefore(';').trim().ifEmpty { "image/png" }
        val bytes = runCatching { Base64.decode(source.substring(comma + 1), Base64.DEFAULT) }.getOrNull() ?: return null
        if (bytes.isEmpty()) return null
        return HostMediaPayload("image.${mime.substringAfter('/').substringBefore('+')}", mime, bytes)
    }

    private fun inferMimeFromName(name: String): String = inferMediaMimeFromName(name)

    companion object {
        private const val MAX_OPTIMISTIC_ENTRIES: Int = 24
        private const val MAX_OPTIMISTIC_ENTRY_BYTES: Long = 10L * 1024L * 1024L
        private const val MAX_OPTIMISTIC_TOTAL_BYTES: Long = 24L * 1024L * 1024L
        private val registryLock = Any()
        private val registry = WeakHashMap<LiveGoatCoreClientRuntime, LiveGoatRichContentHost>()
        private val MEDIA_GEN_FILE_PATH = Regex("^/api/media-gen/file/[A-Za-z0-9._-]{1,256}$")

        internal fun forRuntime(runtime: LiveGoatCoreClientRuntime, penHttp: LivePenHttp): LiveGoatRichContentHost =
            synchronized(registryLock) {
                registry[runtime] ?: LiveGoatRichContentHost(
                    runtime = runtime,
                    workspaceFlow = runtime.workspaceFlow,
                    threadFlows = runtime.threadFlows,
                    penHttp = penHttp,
                    secretStore = null,
                ).also { registry[runtime] = it }
            }

        internal fun inferMediaMimeFromName(name: String): String =
            when (name.substringBefore('?').substringBefore('#').substringAfterLast('.', "").lowercase(Locale.US)) {
                "jpg", "jpeg" -> "image/jpeg"
                "gif" -> "image/gif"
                "webp" -> "image/webp"
                "svg" -> "image/svg+xml"
                "heic" -> "image/heic"
                "heif" -> "image/heif"
                "mp4", "m4v" -> "video/mp4"
                "mov" -> "video/quicktime"
                "webm" -> "video/webm"
                "mkv" -> "video/x-matroska"
                "avi" -> "video/x-msvideo"
                "ogv" -> "video/ogg"
                "3gp" -> "video/3gpp"
                "pdf" -> "application/pdf"
                "html", "htm" -> "text/html; charset=utf-8"
                else -> "image/png"
            }

        /** Expands `~/...` against a POSIX home prefix derived from [workspaceCwd] (matching RN `expandHomeWithCwd`). */
        internal fun expandHomeRelativeMediaPath(source: String, workspaceCwd: String?): String {
            if (!source.startsWith("~/")) return source
            val relative = source.removePrefix("~/")
            if ('\\' in relative || relative.split('/').any { it == ".." }) return source
            val cwd = workspaceCwd?.trim().orEmpty()
            val homePrefix = when {
                cwd.startsWith("/Users/") -> {
                    val user = cwd.removePrefix("/Users/").substringBefore('/')
                    if (user.isNotBlank() && user != "." && user != "..") "/Users/$user" else null
                }
                cwd.startsWith("/home/") -> {
                    val user = cwd.removePrefix("/home/").substringBefore('/')
                    if (user.isNotBlank() && user != "." && user != "..") "/home/$user" else null
                }
                else -> null
            } ?: return source
            return "$homePrefix/$relative"
        }

        internal fun isAllowedRichAssetPath(path: String): Boolean {
            val trimmed = path.trim()
            if (!LivePenHttp.isValidMediaPath(trimmed) || '#' in trimmed || '\\' in trimmed) return false
            val base = trimmed.substringBefore('?')
            return when {
                base.startsWith("/api/assets/") -> {
                    val segments = base.removePrefix("/api/assets/").split('/')
                    segments.size == 2 && segments.all(String::isNotBlank)
                }
                avatarPath.matches(base) -> true
                MEDIA_GEN_FILE_PATH.matches(base) -> true
                else -> false
            }
        }
    }
}
