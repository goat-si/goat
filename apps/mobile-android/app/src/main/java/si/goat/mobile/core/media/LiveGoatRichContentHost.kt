package si.goat.mobile.core.media

import android.util.Base64
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.artifacts.ARTIFACT_LIST_MAX_PAGES
import si.goat.mobile.features.artifacts.ARTIFACT_LIST_PAGE
import si.goat.mobile.features.artifacts.ArtifactExportFormat
import si.goat.mobile.features.artifacts.ArtifactInvalidationEpochStore
import si.goat.mobile.features.artifacts.ArtifactInvalidationEvent
import si.goat.mobile.features.artifacts.ArtifactParityHost
import si.goat.mobile.features.artifacts.ArtifactSavedToWorkspace
import si.goat.mobile.features.devtools.mcpapp.MCP_APP_MAX_DOWNLOAD_BYTES
import si.goat.mobile.features.devtools.mcpapp.McpAppLoopbackServer
import si.goat.mobile.features.devtools.mcpapp.isAllowedMcpAppExternalUrl
import si.goat.mobile.features.threads.board.decodeRemoteMachineThreadId
import java.io.File
import java.net.URLEncoder
import java.util.Locale
import java.util.UUID
import java.util.WeakHashMap
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.artifactsByRun
import si.goat.mobile.features.bots.avatarPath
import si.goat.mobile.features.threads.openApprovals
import si.goat.mobile.features.threads.openQuestions
import si.goat.mobile.features.threads.toolResult

/**
 * Consolidated live `GoatRichContentHost` + `DirectDiskRichMediaHost` implementation for [LiveGoatCoreClient]:
 * - Live Artifacts RPCs with remote fleet routing (`artifact_list`, `artifact_get`, `artifact_read_text`,
 *   `artifact_set_pinned`, `artifact_rename`, `artifact_set_starred`, `artifact_delete`, `artifact_restore`)
 * - Sent attachment binary fetch (`create_asset_url` + Pen HTTP download) with shared optimistic cache
 * - Inline Markdown workspace media fetch (`workspace_asset_url` / direct `/api/assets/`, `/api/bots/avatars/`,
 *   `/api/media-gen/file/` with `.jpeg` + `?machine=` support; never falls back to relative `cwd = "."` or `"/"`)
 * - MCP App resolution via `create_asset_url` + hardened `127.0.0.1` loopback server (`P0-18`, `S5-01`)
 * - Full MCP App JSON-RPC 2.0 session with `ui/initialize`, `tool_info` + confirmation security gate on
 *   `tools/call`, `resources/read`, `ui/update-model-context`, `ui/open-link`, `ui/message`, `ui/download-file` (`S5-02`)
 * - Cross-machine `heldThreadRefs()` across all paired and fleet machines.
 */
internal class LiveGoatRichContentHost(
    private val runtime: LiveGoatCoreClientRuntime,
    private val workspaceFlow: StateFlow<WorkspaceSnapshot>,
    private val threadFlows: ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>,
    private val penHttp: LivePenHttp,
    private val secretStore: SecureSecretStore?,
) : GoatRichContentHost, DirectDiskRichMediaHost, ArtifactParityHost {

    private val linkFlows = ConcurrentHashMap<String, StateFlow<EnvironmentLinkPhase>>()
    private val awaitingFlows = ConcurrentHashMap<String, StateFlow<Boolean>>()
    private val cachesByEnv = ConcurrentHashMap<String, ArtifactKeyValueStore>()
    private val attachmentThreadByKey = ConcurrentHashMap<String, String>()
    private val optimisticLock = Any()
    private val optimisticAttachments = LinkedHashMap<String, HostMediaPayload>(16, 0.75f, true)
    private var optimisticTotalBytes: Long = 0L
    private val mcpServerNameByItem = ConcurrentHashMap<String, String>()
    private val mcpToolCallByItem = ConcurrentHashMap<String, McpAppToolCallPayload>()

    init {
        synchronized(registryLock) {
            registry[runtime] = this
        }
    }

    fun recordAttachmentThread(environmentId: String, threadId: String, attachmentId: String) {
        val env = environmentId.trim()
        val parsed = HostScopedThreadId.parse(threadId, env)
        val tid = parsed.threadId.trim()
        val aid = attachmentId.trim()
        if (env.isNotEmpty() && tid.isNotEmpty() && aid.isNotEmpty()) {
            attachmentThreadByKey["$env::$aid"] = tid
            val remote = decodeRemoteMachineThreadId(tid)
            if (remote != null) {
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
            optimisticAttachments.remove(key)?.let { prev -> optimisticTotalBytes -= prev.bytes.size.toLong() }
            optimisticAttachments[key] = payload
            optimisticTotalBytes += payload.bytes.size.toLong()
            val iter = optimisticAttachments.entries.iterator()
            while (
                iter.hasNext() &&
                (optimisticAttachments.size > MAX_OPTIMISTIC_ENTRIES || optimisticTotalBytes > MAX_OPTIMISTIC_TOTAL_BYTES)
            ) {
                val eldest = iter.next()
                if (eldest.key == key) break
                optimisticTotalBytes -= eldest.value.bytes.size.toLong()
                iter.remove()
            }
        }
    }

    private fun getOptimisticAttachment(environmentId: String, attachmentId: String): HostMediaPayload? =
        synchronized(optimisticLock) { optimisticAttachments["${environmentId.trim()}::${attachmentId.trim()}"] }

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    override fun observeEnvironmentLink(environmentId: String): StateFlow<EnvironmentLinkPhase> =
        linkFlows.computeIfAbsent(environmentId) { envId ->
            workspaceFlow
                .map { ws ->
                    val host = ws.hosts.firstOrNull { it.id == envId }
                    when {
                        host?.isOnline == true || runtime.isConnected(envId) -> EnvironmentLinkPhase.CONNECTED
                        ws.connectionState is CoreConnectionState.Connecting && host?.isActive == true ->
                            EnvironmentLinkPhase.CONNECTING
                        ws.connectionState is CoreConnectionState.Reconnecting && host?.isActive == true ->
                            EnvironmentLinkPhase.RECONNECTING
                        else -> EnvironmentLinkPhase.DISCONNECTED
                    }
                }
                .stateIn(runtime.scope, SharingStarted.Eagerly, EnvironmentLinkPhase.DISCONNECTED)
        }

    override suspend fun openArtifactCache(environmentId: String): HostCallResult<ArtifactKeyValueStore> {
        val trimmed = environmentId.trim()
        if (trimmed.isEmpty()) return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED))
        val store = cachesByEnv.computeIfAbsent(trimmed) { env ->
            PrefixedArtifactKeyValueStore(env, secretStore)
        }
        return HostCallResult.Success(store)
    }

    override suspend fun listArtifacts(environmentId: String): HostCallResult<ArtifactListRead> {
        val envId = environmentId.trim()
        if (envId.isEmpty() || !runtime.isConnected(envId)) {
            return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED))
        }
        val listed = LinkedHashMap<String, ArtifactRecord>()
        var cursor: String? = null
        var complete = false
        for (page in 0 until ARTIFACT_LIST_MAX_PAGES) {
            val params = JSONObject().apply {
                put("limit", ARTIFACT_LIST_PAGE)
                if (!cursor.isNullOrBlank()) put("cursor", cursor)
            }
            val res = artifactRpc(envId, "artifact_list", params)
            if (res is HostCallResult.Failure) return res
            val root = (res as HostCallResult.Success).value
            val container = root.optJSONObject("artifactList")
                ?: root.optJSONObject("value")?.optJSONObject("artifactList")
                ?: root
            val arr = container.optJSONArray("artifacts") ?: JSONArray()
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                parseArtifactRecord(obj)?.let { listed[it.artifactId] = it }
            }
            val nextCursor = container.optNonNullString("nextCursor").trim().takeIf { it.isNotEmpty() }
            if (nextCursor == null || nextCursor == cursor) {
                complete = nextCursor == null
                break
            }
            cursor = nextCursor
        }
        return HostCallResult.Success(ArtifactListRead(records = listed.values.toList(), complete = complete))
    }

    override suspend fun getArtifact(environmentId: String, artifactId: String): HostCallResult<ArtifactDetail> {
        val params = JSONObject().put("artifactId", artifactId)
        return when (val res = artifactRpc(environmentId, "artifact_get", params)) {
            is HostCallResult.Failure -> res
            is HostCallResult.Success -> {
                val parsed = parseArtifactDetail(res.value)
                    ?: return HostCallResult.Failure(HostCallError(code = HostCallError.BAD_ANSWER))
                HostCallResult.Success(parsed)
            }
        }
    }

    override suspend fun readArtifactText(
        environmentId: String,
        artifactId: String,
        version: Int,
    ): HostCallResult<ArtifactText> {
        val params = JSONObject().apply {
            put("artifactId", artifactId)
            if (version > 0) put("version", version)
        }
        return when (val res = artifactRpc(environmentId, "artifact_read_text", params)) {
            is HostCallResult.Failure -> res
            is HostCallResult.Success -> {
                val container = res.value.optJSONObject("artifactText")
                    ?: res.value.optJSONObject("value")?.optJSONObject("artifactText")
                    ?: res.value
                val artifact = container.optJSONObject("artifact")?.let(::parseArtifactRecord)
                val ver = container.optJSONObject("version")?.let(::parseArtifactVersion)
                val text = if (container.has("text") && !container.isNull("text")) container.optString("text", "") else null
                if (artifact == null || ver == null || text == null) {
                    HostCallResult.Failure(HostCallError(code = HostCallError.BAD_ANSWER))
                } else {
                    HostCallResult.Success(ArtifactText(artifact = artifact, version = ver, text = text))
                }
            }
        }
    }

    override suspend fun setArtifactPinned(
        environmentId: String,
        artifactId: String,
        version: Int,
        pinned: Boolean,
    ): HostCallResult<ArtifactDetail> {
        val params = JSONObject()
            .put("artifactId", artifactId)
            .put("version", version)
            .put("pinned", pinned)
        return when (val res = artifactRpc(environmentId, "artifact_set_pinned", params)) {
            is HostCallResult.Failure -> res
            is HostCallResult.Success -> {
                val parsed = parseArtifactDetail(res.value)
                    ?: return HostCallResult.Failure(HostCallError(code = HostCallError.BAD_ANSWER))
                HostCallResult.Success(parsed)
            }
        }
    }

    override suspend fun renameArtifact(
        environmentId: String,
        artifactId: String,
        title: String,
    ): HostCallResult<ArtifactDetail> {
        val params = JSONObject().put("artifactId", artifactId).put("title", title)
        return when (val res = artifactRpc(environmentId, "artifact_rename", params)) {
            is HostCallResult.Failure -> res
            is HostCallResult.Success -> {
                val parsed = parseArtifactDetail(res.value)
                    ?: return HostCallResult.Failure(HostCallError(code = HostCallError.BAD_ANSWER))
                HostCallResult.Success(parsed)
            }
        }
    }

    override suspend fun setArtifactStarred(
        environmentId: String,
        artifactId: String,
        starred: Boolean,
    ): HostCallResult<ArtifactDetail> {
        val params = JSONObject().put("artifactId", artifactId).put("starred", starred)
        return when (val res = artifactRpc(environmentId, "artifact_set_starred", params)) {
            is HostCallResult.Failure -> res
            is HostCallResult.Success -> {
                val parsed = parseArtifactDetail(res.value)
                    ?: return HostCallResult.Failure(HostCallError(code = HostCallError.BAD_ANSWER))
                HostCallResult.Success(parsed)
            }
        }
    }

    override suspend fun deleteArtifact(
        environmentId: String,
        artifactId: String,
        expectedVersion: Int,
    ): HostCallResult<ArtifactDeleted> {
        val params = JSONObject()
            .put("artifactId", artifactId)
            .put("expectedVersion", expectedVersion)
        return when (val res = artifactRpc(environmentId, "artifact_delete", params)) {
            is HostCallResult.Failure -> res
            is HostCallResult.Success -> {
                val container = res.value.optJSONObject("artifactDeleted")
                    ?: res.value.optJSONObject("value")?.optJSONObject("artifactDeleted")
                    ?: res.value
                val artifact = container.optJSONObject("artifact")?.let(::parseArtifactRecord)
                    ?: return HostCallResult.Failure(HostCallError(code = HostCallError.BAD_ANSWER))
                val replayed = container.optBoolean("replayed", false)
                HostCallResult.Success(ArtifactDeleted(artifact = artifact, replayed = replayed))
            }
        }
    }

    override suspend fun restoreArtifactVersion(
        environmentId: String,
        artifactId: String,
        version: Int,
        expectedVersion: Int,
    ): HostCallResult<ArtifactWrite> {
        val params = JSONObject()
            .put("artifactId", artifactId)
            .put("version", version)
            .put("expectedVersion", expectedVersion)
        return when (val res = artifactRpc(environmentId, "artifact_restore", params)) {
            is HostCallResult.Failure -> res
            is HostCallResult.Success -> {
                val container = res.value.optJSONObject("artifactWrite")
                    ?: res.value.optJSONObject("value")?.optJSONObject("artifactWrite")
                    ?: res.value
                val artifact = container.optJSONObject("artifact")?.let(::parseArtifactRecord)
                val ver = container.optJSONObject("version")?.let(::parseArtifactVersion)
                if (artifact == null || ver == null) {
                    HostCallResult.Failure(HostCallError(code = HostCallError.BAD_ANSWER))
                } else {
                    HostCallResult.Success(
                        ArtifactWrite(artifact = artifact, version = ver, replayed = container.optBoolean("replayed", false)),
                    )
                }
            }
        }
    }

    // ---- PAR-10: Live Artifacts subscription, invalidation epoch, create/update/promote/save ----

    /**
     * Subscribes to `subscribe_artifacts` strictly 1-hop (`phone_policy.rs:94-142` marks
     * `SubscribeArtifacts { machine: Some(_) }` as `LocalUiOnly` on paired phone connections).
     */
    override fun subscribeArtifacts(environmentId: String): String? {
        val envId = environmentId.trim()
        if (envId.isEmpty() || runtime.resolveAttachedSocket(envId) == null) return null
        return runtime.subscribeOnHostWithId(
            scopeId = "artifacts:$envId",
            environmentId = envId,
            topic = "subscribe_artifacts",
            params = null,
        )
    }

    override fun unsubscribeArtifacts(environmentId: String, subId: String) {
        val trimmedSub = subId.trim()
        if (trimmedSub.isEmpty()) return
        val envId = environmentId.trim()
        runtime.unsubscribeOnHost(envId, trimmedSub)
    }

    /**
     * Handles an incoming `artifact_updated` / `artifact_changed` host frame, bumping the
     * per-environment live invalidation epoch without denying [ArtifactCacheEpochStore].
     */
    fun handleArtifactUpdatedFrame(environmentId: String, frame: JSONObject): ArtifactInvalidationEvent? =
        ArtifactInvalidationEpochStore.handleArtifactUpdatedFrame(environmentId, frame)

    override suspend fun createArtifact(
        environmentId: String,
        title: String,
        kind: String,
        text: String,
        threadId: String?,
        projectId: String?,
    ): HostCallResult<ArtifactWrite> {
        val cleanTitle = title.trim()
        val cleanKind = kind.trim()
        if (cleanTitle.isEmpty() || !ArtifactExportFormat.isCanonicalWireKind(cleanKind)) {
            return HostCallResult.Failure(
                HostCallError(code = "invalid_request", message = "Artifact title and valid kind are required."),
            )
        }
        val params = JSONObject().apply {
            put("title", cleanTitle)
            put("kind", cleanKind)
            put("text", text)
            threadId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("threadId", it) }
            projectId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("projectId", it) }
        }
        return parseArtifactWriteResult(environmentId, directArtifactRpc(environmentId, "artifact_create", params))
    }

    override suspend fun updateArtifact(
        environmentId: String,
        artifactId: String,
        expectedVersion: Int,
        text: String,
    ): HostCallResult<ArtifactWrite> {
        val cleanId = artifactId.trim()
        if (cleanId.isEmpty() || expectedVersion < 1) {
            return HostCallResult.Failure(
                HostCallError(code = "invalid_request", message = "Artifact id and expectedVersion >= 1 are required."),
            )
        }
        val params = JSONObject()
            .put("artifactId", cleanId)
            .put("expectedVersion", expectedVersion)
            .put("text", text)
        return parseArtifactWriteResult(environmentId, directArtifactRpc(environmentId, "artifact_update", params))
    }

    override suspend fun promoteArtifact(
        environmentId: String,
        threadId: String,
        path: String,
        title: String?,
        kind: String?,
    ): HostCallResult<ArtifactWrite> {
        val cleanThread = threadId.trim()
        val cleanPath = path.trim()
        val cleanKind = kind?.trim()?.takeIf { it.isNotEmpty() }
        if (cleanThread.isEmpty() || cleanPath.isEmpty()) {
            return HostCallResult.Failure(
                HostCallError(code = "invalid_request", message = "Thread id and path are required to promote an artifact."),
            )
        }
        if (cleanKind != null && !ArtifactExportFormat.isCanonicalWireKind(cleanKind)) {
            return HostCallResult.Failure(
                HostCallError(code = "invalid_request", message = "Unsupported artifact kind '$cleanKind'."),
            )
        }
        val params = JSONObject().apply {
            put("threadId", cleanThread)
            put("path", cleanPath)
            title?.trim()?.takeIf { it.isNotEmpty() }?.let { put("title", it) }
            cleanKind?.let { put("kind", it) }
        }
        return parseArtifactWriteResult(environmentId, directArtifactRpc(environmentId, "artifact_promote", params))
    }

    override suspend fun saveArtifactToWorkspace(
        environmentId: String,
        artifactId: String,
        version: Int,
        threadId: String,
        path: String,
        overwrite: Boolean,
    ): HostCallResult<ArtifactSavedToWorkspace> {
        val cleanId = artifactId.trim()
        val cleanThread = threadId.trim()
        val cleanPath = path.trim()
        if (cleanId.isEmpty() || version < 1 || cleanThread.isEmpty() || cleanPath.isEmpty()) {
            return HostCallResult.Failure(
                HostCallError(code = "invalid_request", message = "Artifact id, version, threadId, and path are required."),
            )
        }
        val params = JSONObject()
            .put("artifactId", cleanId)
            .put("version", version)
            .put("threadId", cleanThread)
            .put("path", cleanPath)
            .put("overwrite", overwrite)
        return when (val res = directArtifactRpc(environmentId, "artifact_save_to_workspace", params)) {
            is HostCallResult.Failure -> res
            is HostCallResult.Success -> {
                val container = res.value.optJSONObject("artifactSaved")
                    ?: res.value.optJSONObject("value")?.optJSONObject("artifactSaved")
                    ?: res.value
                val writtenBytes = when {
                    container.has("bytes") && !container.isNull("bytes") -> container.optLong("bytes", 0L)
                    else -> container.optLong("bytesWritten", 0L)
                }.coerceAtLeast(0L)
                HostCallResult.Success(
                    ArtifactSavedToWorkspace(
                        artifactId = container.optNonNullString("artifactId").ifBlank { cleanId },
                        version = container.optInt("version", version).coerceAtLeast(1),
                        path = container.optNonNullString("path").ifBlank { cleanPath },
                        bytesWritten = writtenBytes,
                    ),
                )
            }
        }
    }

    /**
     * Strictly 1-hop artifact RPC (`phone_policy.rs:94-142`): never injects `machine: Some(...)`
     * on phone connections, returning `not_available` if the environment is not directly attached.
     */
    private suspend fun directArtifactRpc(
        environmentId: String,
        method: String,
        params: JSONObject,
    ): HostCallResult<JSONObject> {
        val envId = environmentId.trim()
        if (envId.isEmpty() || runtime.resolveAttachedSocket(envId) == null) {
            return HostCallResult.Failure(
                HostCallError(
                    code = "not_available",
                    message = "Artifacts write requires a direct connection to this computer.",
                ),
            )
        }
        return directRpc(envId, method, params)
    }

    private fun parseArtifactWriteResult(
        environmentId: String,
        res: HostCallResult<JSONObject>,
    ): HostCallResult<ArtifactWrite> = when (res) {
        is HostCallResult.Failure -> res
        is HostCallResult.Success -> {
            val container = res.value.optJSONObject("artifactWrite")
                ?: res.value.optJSONObject("value")?.optJSONObject("artifactWrite")
                ?: res.value
            val artifact = container.optJSONObject("artifact")?.let(::parseArtifactRecord)
            val ver = container.optJSONObject("version")?.let(::parseArtifactVersion)
            if (artifact == null || ver == null) {
                HostCallResult.Failure(HostCallError(code = HostCallError.BAD_ANSWER))
            } else {
                ArtifactInvalidationEpochStore.recordChange(
                    environmentId = environmentId,
                    artifact = artifact,
                    deleted = false,
                    localWrite = true,
                )
                HostCallResult.Success(
                    ArtifactWrite(
                        artifact = artifact,
                        version = ver,
                        replayed = container.optBoolean("replayed", false),
                    ),
                )
            }
        }
    }

    override suspend fun loadTurnArtifacts(
        environmentId: String,
        threadId: String,
    ): HostCallResult<Map<String, List<TurnArtifactTarget>>> {
        val parsed = HostScopedThreadId.parse(threadId, environmentId)
        val decoded = decodeRemoteMachineThreadId(parsed.threadId)
        val env = decoded?.nodeId ?: parsed.environmentId.ifBlank { environmentId }
        val rawTid = decoded?.threadId ?: parsed.threadId
        val scopedKey = HostScopedThreadId.format(env, rawTid)
        val items = threadFlows[scopedKey]?.value?.items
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
        val cleanAttachmentId = attachmentId.trim()
        if (cleanAttachmentId.isEmpty()) {
            return HostCallResult.Failure(HostCallError(code = "not_found", message = "Missing attachment id."))
        }
        val optimistic = getOptimisticAttachment(environmentId, cleanAttachmentId)
        val effectiveThreadId = threadId?.takeIf { it.isNotBlank() }
            ?: attachmentThreadByKey["${environmentId.trim()}::$cleanAttachmentId"]
        val route = resolveMediaRoute(environmentId, effectiveThreadId)
        if (route == null || route.rawThreadId.isBlank()) {
            return optimistic?.let { HostCallResult.Success(it) }
                ?: HostCallResult.Failure(
                    HostCallError(
                        code = if (route == null) HostCallError.NOT_CONNECTED else "not_found",
                        message = "Missing thread context for attachment.",
                    ),
                )
        }
        val params = JSONObject().apply {
            put("threadId", route.rawThreadId)
            put("attachmentId", cleanAttachmentId)
            route.remoteMachine?.let { (nodeId, name) ->
                put("machine", JSONObject().put("nodeId", nodeId).put("name", name))
            }
        }
        val minted = directRpc(route.transportEnvironmentId, "create_asset_url", params)
        if (minted is HostCallResult.Failure) {
            return optimistic?.let { HostCallResult.Success(it) } ?: minted
        }
        val relativeUrl = extractRelativeAssetUrl((minted as HostCallResult.Success).value)
            ?.takeIf(::isAllowedRichAssetPath)
            ?: return optimistic?.let { HostCallResult.Success(it) }
                ?: HostCallResult.Failure(HostCallError(code = HostCallError.BAD_ANSWER))
        val requestPath = appendMachineQueryIfNeeded(relativeUrl, route.remoteMachine?.first)
        val fetched = downloadAssetPayload(
            transportEnv = route.transportEnvironmentId,
            relativeUrl = requestPath,
            fallbackName = cleanAttachmentId,
            fallbackMime = inferMimeFromName(relativeUrl),
        )
        return if (fetched is HostCallResult.Failure && optimistic != null) {
            HostCallResult.Success(optimistic)
        } else {
            fetched
        }
    }

    override suspend fun fetchThreadAttachmentToFile(
        environmentId: String,
        threadId: String?,
        attachmentId: String,
        sinkFile: File,
    ): HostCallResult<Pair<String, String>> {
        val cleanAttachmentId = attachmentId.trim()
        if (cleanAttachmentId.isEmpty()) {
            return HostCallResult.Failure(HostCallError(code = "not_found", message = "Missing attachment id."))
        }
        val optimistic = getOptimisticAttachment(environmentId, cleanAttachmentId)
        val effectiveThreadId = threadId?.takeIf { it.isNotBlank() }
            ?: attachmentThreadByKey["${environmentId.trim()}::$cleanAttachmentId"]
        val route = resolveMediaRoute(environmentId, effectiveThreadId)
        if (route == null || route.rawThreadId.isBlank()) {
            return if (optimistic != null) {
                sinkFile.writeBytes(optimistic.bytes)
                HostCallResult.Success(optimistic.name to optimistic.mimeType)
            } else {
                HostCallResult.Failure(
                    HostCallError(
                        code = if (route == null) HostCallError.NOT_CONNECTED else "not_found",
                        message = "Missing thread context for attachment.",
                    ),
                )
            }
        }
        val params = JSONObject().apply {
            put("threadId", route.rawThreadId)
            put("attachmentId", cleanAttachmentId)
            route.remoteMachine?.let { (nodeId, name) ->
                put("machine", JSONObject().put("nodeId", nodeId).put("name", name))
            }
        }
        val minted = directRpc(route.transportEnvironmentId, "create_asset_url", params)
        if (minted is HostCallResult.Failure) {
            if (optimistic != null) {
                sinkFile.writeBytes(optimistic.bytes)
                return HostCallResult.Success(optimistic.name to optimistic.mimeType)
            }
            return minted
        }
        val relativeUrl = extractRelativeAssetUrl((minted as HostCallResult.Success).value)
            ?.takeIf(::isAllowedRichAssetPath)
        if (relativeUrl == null) {
            if (optimistic != null) {
                sinkFile.writeBytes(optimistic.bytes)
                return HostCallResult.Success(optimistic.name to optimistic.mimeType)
            }
            return HostCallResult.Failure(HostCallError(code = HostCallError.BAD_ANSWER))
        }
        val requestPath = appendMachineQueryIfNeeded(relativeUrl, route.remoteMachine?.first)
        val fetched = downloadAssetToFile(
            transportEnv = route.transportEnvironmentId,
            relativeUrl = requestPath,
            sinkFile = sinkFile,
            fallbackName = cleanAttachmentId,
            fallbackMime = inferMimeFromName(relativeUrl),
        )
        return if (fetched is HostCallResult.Failure && optimistic != null) {
            sinkFile.writeBytes(optimistic.bytes)
            HostCallResult.Success(optimistic.name to optimistic.mimeType)
        } else {
            fetched
        }
    }

    override suspend fun loadThreadImage(
        environmentId: String,
        threadId: String?,
        source: String,
    ): HostCallResult<HostMediaPayload> {
        val trimmed = source.trim()
        if (trimmed.isEmpty()) {
            return HostCallResult.Failure(HostCallError(code = "not_found", message = "Empty image source."))
        }
        decodeDataUriImage(trimmed)?.let { return HostCallResult.Success(it) }

        val route = resolveMediaRoute(environmentId, threadId)
            ?: return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED))

        val resolvedPath = resolveThreadImageAssetPath(environmentId, route, trimmed)
        if (resolvedPath is HostCallResult.Failure) return resolvedPath
        val assetPath = (resolvedPath as HostCallResult.Success).value
        val fileName = trimmed.substringAfterLast('/').substringBefore('?').ifBlank { "image.png" }
        return downloadAssetPayload(
            transportEnv = route.transportEnvironmentId,
            relativeUrl = assetPath,
            fallbackName = fileName,
            fallbackMime = inferMimeFromName(fileName),
        )
    }

    override suspend fun fetchThreadImageToFile(
        environmentId: String,
        threadId: String?,
        source: String,
        sinkFile: File,
    ): HostCallResult<Pair<String, String>> {
        val trimmed = source.trim()
        if (trimmed.isEmpty()) {
            return HostCallResult.Failure(HostCallError(code = "not_found", message = "Empty image source."))
        }
        decodeDataUriImage(trimmed)?.let { dataImg ->
            sinkFile.writeBytes(dataImg.bytes)
            return HostCallResult.Success(dataImg.name to dataImg.mimeType)
        }

        val route = resolveMediaRoute(environmentId, threadId)
            ?: return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED))

        val resolvedPath = resolveThreadImageAssetPath(environmentId, route, trimmed)
        if (resolvedPath is HostCallResult.Failure) return resolvedPath
        val assetPath = (resolvedPath as HostCallResult.Success).value
        val fileName = trimmed.substringAfterLast('/').substringBefore('?').ifBlank { "image.png" }
        return downloadAssetToFile(
            transportEnv = route.transportEnvironmentId,
            relativeUrl = assetPath,
            sinkFile = sinkFile,
            fallbackName = fileName,
            fallbackMime = inferMimeFromName(fileName),
        )
    }

    private suspend fun resolveThreadImageAssetPath(
        environmentId: String,
        route: MediaRoute,
        trimmed: String,
    ): HostCallResult<String> {
        if (isAllowedRichAssetPath(trimmed)) {
            return HostCallResult.Success(appendMachineQueryIfNeeded(trimmed, route.remoteMachine?.first))
        }
        val normalizedSource = trimmed.removePrefix("file://")
        val targetEnv = route.remoteMachine?.first ?: environmentId.trim()
        val threadCwd = resolveAbsoluteWorkspaceCwd(targetEnv, route.rawThreadId)
            ?: return HostCallResult.Failure(
                HostCallError(
                    code = "invalid_request",
                    message = "Workspace path is unavailable for this thread.",
                ),
            )
        val relativePath = computeWorkspaceAssetPath(normalizedSource, threadCwd)
        val params = JSONObject().apply {
            put("cwd", threadCwd)
            put("relativePath", relativePath)
            if (route.rawThreadId.isNotBlank()) put("threadId", route.rawThreadId)
            route.remoteMachine?.let { (nodeId, name) ->
                put("machine", JSONObject().put("nodeId", nodeId).put("name", name))
            }
        }
        val minted = directRpc(route.transportEnvironmentId, "workspace_asset_url", params)
        if (minted is HostCallResult.Failure) return minted
        val relativeUrl = extractRelativeAssetUrl((minted as HostCallResult.Success).value)
            ?.takeIf(::isAllowedRichAssetPath)
            ?: return HostCallResult.Failure(HostCallError(code = HostCallError.BAD_ANSWER))
        return HostCallResult.Success(appendMachineQueryIfNeeded(relativeUrl, route.remoteMachine?.first))
    }

    /**
     * Resolves an MCP App by reading item metadata (`get_turn_item`), minting its HTML via
     * `create_asset_url` (with `machine` forwarded for `goat2-remote:` threads), downloading the
     * HTML over Pen HTTP, and serving it via [McpAppLoopbackServer] (`P0-18`, `S5-01`).
     */
    override suspend fun resolveMcpApp(
        environmentId: String,
        threadId: String,
        itemId: String,
        revision: String?,
    ): HostCallResult<McpAppDocument> {
        val cleanItemId = itemId.trim()
        if (cleanItemId.isEmpty()) {
            return HostCallResult.Failure(HostCallError(code = "invalid_request", message = "Missing MCP app item id."))
        }
        val route = resolveMediaRoute(environmentId, threadId)
            ?: return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED))
        if (route.rawThreadId.isBlank()) {
            return HostCallResult.Failure(HostCallError(code = "invalid_request", message = "Missing thread id for MCP app."))
        }

        var serverName = "MCP App"
        var allowAttr = ""
        var frameDomains: List<String> = emptyList()
        var attachmentId = cleanItemId
        var toolCallPayload: McpAppToolCallPayload? = null

        val itemParams = JSONObject().apply {
            put("threadId", route.rawThreadId)
            put("itemId", cleanItemId)
            route.remoteMachine?.let { (nodeId, name) ->
                put("machine", JSONObject().put("nodeId", nodeId).put("name", name))
            }
        }
        val itemRes = directRpc(route.transportEnvironmentId, "get_turn_item", itemParams)
        if (itemRes is HostCallResult.Success) {
            val itemMeta = parseMcpAppItemMeta(itemRes.value)
            if (itemMeta != null) {
                itemMeta.server?.takeIf { it.isNotBlank() }?.let { serverName = it }
                itemMeta.allow?.let { allowAttr = it }
                if (itemMeta.frameDomains.isNotEmpty()) frameDomains = itemMeta.frameDomains
                itemMeta.attachmentId?.takeIf { it.isNotBlank() }?.let { attachmentId = it }
                toolCallPayload = McpAppToolCallPayload(
                    arguments = itemMeta.toolArguments,
                    result = itemMeta.toolResult,
                )
            }
        }
        val itemCacheKey = "${route.transportEnvironmentId}:${route.rawThreadId}:$cleanItemId"
        mcpServerNameByItem[itemCacheKey] = serverName
        if (toolCallPayload != null) {
            mcpToolCallByItem[itemCacheKey] = toolCallPayload
        } else {
            mcpToolCallByItem.remove(itemCacheKey)
        }

        val assetParams = JSONObject().apply {
            put("threadId", route.rawThreadId)
            put("attachmentId", attachmentId)
            route.remoteMachine?.let { (nodeId, name) ->
                put("machine", JSONObject().put("nodeId", nodeId).put("name", name))
            }
        }
        val minted = directRpc(route.transportEnvironmentId, "create_asset_url", assetParams)
        if (minted is HostCallResult.Failure) return minted
        val mintedJson = (minted as HostCallResult.Success).value
        val assetObj = mintedJson.optJSONObject("assetUrl")
            ?: mintedJson.optJSONObject("value")?.optJSONObject("assetUrl")
            ?: mintedJson
        val relativeUrl = extractRelativeAssetUrl(mintedJson)
            ?: return HostCallResult.Failure(HostCallError(code = HostCallError.BAD_ANSWER))
        val expiresAtMs = assetObj.optLong("expiresAt", 0L)
            .takeIf { it > System.currentTimeMillis() }
            ?: (System.currentTimeMillis() + DEFAULT_MCP_LOOPBACK_TTL_MS)

        if (isAllowedMcpAppExternalUrl(relativeUrl)) {
            return HostCallResult.Success(
                McpAppDocument(
                    server = serverName,
                    frameUrl = relativeUrl,
                    allow = allowAttr,
                    frameDomains = frameDomains,
                ),
            )
        }
        if (!isAllowedRichAssetPath(relativeUrl)) {
            return HostCallResult.Failure(HostCallError(code = HostCallError.BAD_ANSWER))
        }
        val fetchPath = appendMachineQueryIfNeeded(relativeUrl, route.remoteMachine?.first)
        val downloaded = downloadAssetPayload(
            transportEnv = route.transportEnvironmentId,
            relativeUrl = fetchPath,
            fallbackName = "app.html",
            fallbackMime = "text/html; charset=utf-8",
        )
        if (downloaded is HostCallResult.Failure) return downloaded
        val payload = (downloaded as HostCallResult.Success).value
        val loopbackUrl = try {
            McpAppLoopbackServer.shared.register(
                bytes = payload.bytes,
                contentType = payload.mimeType.ifBlank { "text/html; charset=utf-8" },
                filename = payload.name.ifBlank { "$attachmentId.html" },
                frameDomains = frameDomains,
                expiresAtMs = expiresAtMs,
            )
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Throwable) {
            return HostCallResult.Failure(
                HostCallError(code = HostCallError.NOT_CONNECTED, message = error.message),
            )
        }
        return HostCallResult.Success(
            McpAppDocument(
                server = serverName,
                frameUrl = loopbackUrl,
                allow = allowAttr,
                frameDomains = frameDomains,
            ),
        )
    }

    /**
     * Opens a JSON-RPC 2.0 MCP App session with:
     * - `ui/initialize` handshake (`protocolVersion`, `hostInfo`, `hostCapabilities`, `hostContext`)
     * - `tools/call` gated by `tool_info` (`callable` + `readOnly` / `bridge.confirm`) (`S5-02` Security P0)
     * - `resources/read`, `ui/update-model-context`, `ui/open-link`, `ui/message`, `ui/download-file`
     * - Full `goat2-remote:` decoding and `machine` forwarding.
     */
    override suspend fun openMcpAppSession(
        environmentId: String,
        threadId: String,
        conversationThreadId: String,
        itemId: String,
        bridge: McpAppBridge,
    ): HostCallResult<McpAppSession> {
        val route = resolveMediaRoute(environmentId, threadId)
            ?: return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED))
        if (route.rawThreadId.isBlank()) {
            return HostCallResult.Failure(HostCallError(code = "invalid_request", message = "Missing thread id."))
        }
        val convRoute = resolveMediaRoute(environmentId, conversationThreadId) ?: route
        val rawConvTid = convRoute.rawThreadId.ifBlank { route.rawThreadId }
        val itemCacheKey = "${route.transportEnvironmentId}:${route.rawThreadId}:${itemId.trim()}"
        val serverName = mcpServerNameByItem[itemCacheKey] ?: "MCP App"
        val initialToolCall = mcpToolCallByItem[itemCacheKey]

        val session = object : McpAppSession {
            @Volatile private var closed = false
            @Volatile private var toolCallSent = false

            private fun notify(method: String, params: JSONObject) {
                if (closed) return
                bridge.postToApp(
                    JSONObject()
                        .put("jsonrpc", "2.0")
                        .put("method", method)
                        .put("params", params)
                        .toString(),
                )
            }

            private fun replyResult(id: Any?, result: Any) {
                if (closed || id == null) return
                bridge.postToApp(
                    JSONObject()
                        .put("jsonrpc", "2.0")
                        .put("id", id)
                        .put("result", result)
                        .toString(),
                )
            }

            private fun replyError(id: Any?, code: Int, message: String) {
                if (closed || id == null) return
                bridge.postToApp(
                    JSONObject()
                        .put("jsonrpc", "2.0")
                        .put("id", id)
                        .put("error", JSONObject().put("code", code).put("message", message))
                        .toString(),
                )
            }

            override fun receive(message: String, userActivated: Boolean) {
                if (closed) return
                val reqObj = runCatching { JSONObject(message) }.getOrNull() ?: return
                val id = reqObj.opt("id")?.takeUnless { it === JSONObject.NULL }
                val method = reqObj.optString("method").trim()
                val params = reqObj.optJSONObject("params") ?: JSONObject()

                if (method.isEmpty()) {
                    // Legacy op-based request fallback
                    val op = reqObj.optString("op").trim()
                    if (op.isEmpty()) return
                    runtime.scope.launch {
                        handleLegacyOp(op, reqObj, id)
                    }
                    return
                }

                when (method) {
                    "ui/initialize" -> {
                        val requestedVersion = params.optString("protocolVersion").trim().ifEmpty { "2026-01-26" }
                        val hostCtx = serializeHostContext(bridge.hostContext())
                        val result = JSONObject()
                            .put("protocolVersion", requestedVersion)
                            .put("hostInfo", JSONObject().put("name", "goat").put("version", "2.0.0"))
                            .put(
                                "hostCapabilities",
                                JSONObject()
                                    .put("openLinks", JSONObject())
                                    .put("serverTools", JSONObject())
                                    .put("serverResources", JSONObject())
                                    .put("updateModelContext", JSONObject().put("text", JSONObject()))
                                    .put("message", JSONObject().put("text", JSONObject()))
                                    .put("downloadFile", JSONObject()),
                            )
                            .put("hostContext", hostCtx)
                        replyResult(id, result)
                    }
                    "ping" -> replyResult(id, JSONObject())
                    "ui/notifications/initialized" -> {
                        if (!toolCallSent) {
                            toolCallSent = true
                            val toolCall = initialToolCall ?: mcpToolCallByItem[itemCacheKey]
                            if (toolCall != null) {
                                notify(
                                    "ui/notifications/tool-input",
                                    JSONObject().put("arguments", toolCall.arguments),
                                )
                                toolCall.result?.let { resultObj ->
                                    notify("ui/notifications/tool-result", resultObj)
                                }
                            }
                        }
                    }
                    "ui/notifications/size-changed",
                    -> Unit
                    "tools/call" -> runtime.scope.launch {
                        handleToolsCall(id, params)
                    }
                    "resources/read" -> runtime.scope.launch {
                        handleResourcesRead(id, params)
                    }
                    "ui/update-model-context" -> runtime.scope.launch {
                        handleUpdateModelContext(id, params)
                    }
                    "ui/open-link" -> runtime.scope.launch {
                        handleOpenLink(id, params)
                    }
                    "ui/message" -> runtime.scope.launch {
                        handleSendMessage(id, params)
                    }
                    "ui/download-file" -> runtime.scope.launch {
                        handleDownloadFile(id, params)
                    }
                    else -> {
                        if (id != null) replyError(id, -32601, "Method not supported: $method")
                    }
                }
            }

            private suspend fun handleLegacyOp(op: String, raw: JSONObject, id: Any?) {
                when (op) {
                    "call_tool" -> handleToolsCall(id, raw)
                    "read_resource" -> handleResourcesRead(id, raw)
                    "update_model_context" -> handleUpdateModelContext(id, raw)
                    "tool_info" -> {
                        val name = raw.optString("name").trim()
                        if (name.isEmpty()) {
                            replyError(id, -32602, "Missing tool name.")
                            return
                        }
                        when (val infoRes = sendMcpAppRpc(JSONObject().put("op", "tool_info").put("name", name))) {
                            is HostCallResult.Failure -> replyError(id, -32000, infoRes.error.message ?: "tool_info failed")
                            is HostCallResult.Success -> {
                                val payload = infoRes.value.optJSONObject("mcpToolInfo")
                                    ?: infoRes.value.optJSONObject("value")?.optJSONObject("mcpToolInfo")
                                    ?: infoRes.value
                                replyResult(id, payload)
                            }
                        }
                    }
                    else -> replyError(id, -32601, "Unsupported op: $op")
                }
            }

            private suspend fun handleToolsCall(id: Any?, params: JSONObject) {
                val toolName = params.optString("name").trim()
                if (toolName.isEmpty()) {
                    replyError(id, -32602, "Tool name is required.")
                    return
                }
                val args = params.optJSONObject("arguments") ?: JSONObject()

                // Mandatory security gate: inspect tool_info before executing call_tool.
                val infoRes = sendMcpAppRpc(JSONObject().put("op", "tool_info").put("name", toolName))
                if (infoRes is HostCallResult.Failure) {
                    replyError(id, -32000, infoRes.error.message ?: "Could not verify tool permissions.")
                    return
                }
                val infoRoot = (infoRes as HostCallResult.Success).value
                val infoObj = infoRoot.optJSONObject("mcpToolInfo")
                    ?: infoRoot.optJSONObject("value")?.optJSONObject("mcpToolInfo")
                    ?: infoRoot
                val callable = infoObj.optBoolean("callable", false)
                val readOnly = infoObj.optBoolean("readOnly", false)
                val toolTitle = infoObj.optNonNullString("title").takeIf { it.isNotBlank() } ?: toolName

                if (!callable) {
                    replyError(id, -32601, "Tool '$toolName' is not callable from this app.")
                    return
                }
                if (!readOnly) {
                    val formattedArgs = if (args.length() == 0) "{}" else runCatching { args.toString(2) }.getOrDefault(args.toString())
                    val approved = bridge.confirm(
                        title = "Allow $serverName to run $toolTitle?",
                        message = formattedArgs,
                        action = "Allow",
                    )
                    if (!approved || closed) {
                        replyError(id, -32000, "User declined tool call.")
                        return
                    }
                }

                val callBody = JSONObject()
                    .put("op", "call_tool")
                    .put("name", toolName)
                    .put("arguments", args)
                when (val callRes = sendMcpAppRpc(callBody)) {
                    is HostCallResult.Failure -> replyError(id, -32000, callRes.error.message ?: "Tool call failed.")
                    is HostCallResult.Success -> {
                        val payload = callRes.value.optJSONObject("mcpCallTool")
                            ?: callRes.value.optJSONObject("value")?.optJSONObject("mcpCallTool")
                            ?: callRes.value
                        replyResult(id, payload)
                    }
                }
            }

            private suspend fun handleResourcesRead(id: Any?, params: JSONObject) {
                val uri = params.optString("uri").trim()
                if (uri.isEmpty()) {
                    replyError(id, -32602, "Resource URI is required.")
                    return
                }
                when (val res = sendMcpAppRpc(JSONObject().put("op", "read_resource").put("uri", uri))) {
                    is HostCallResult.Failure -> replyError(id, -32000, res.error.message ?: "Resource read failed.")
                    is HostCallResult.Success -> {
                        val payload = res.value.optJSONObject("mcpReadResource")
                            ?: res.value.optJSONObject("value")?.optJSONObject("mcpReadResource")
                            ?: res.value
                        replyResult(id, payload)
                    }
                }
            }

            private suspend fun handleUpdateModelContext(id: Any?, params: JSONObject) {
                // Security: unconditionally pin conversationThreadId to the host-validated thread (never trust iframe params).
                val body = JSONObject().apply {
                    put("op", "update_model_context")
                    put("conversationThreadId", rawConvTid)
                    params.optJSONArray("content")?.let { put("content", it) }
                    params.optJSONObject("structuredContent")?.let { put("structuredContent", it) }
                }
                when (val res = sendMcpAppRpc(body)) {
                    is HostCallResult.Failure -> replyError(id, -32000, res.error.message ?: "Could not update context.")
                    is HostCallResult.Success -> replyResult(id, JSONObject())
                }
            }

            private suspend fun handleOpenLink(id: Any?, params: JSONObject) {
                val url = params.optString("url").trim()
                if (!isAllowedMcpAppExternalUrl(url)) {
                    replyError(id, -32602, "Invalid link URL.")
                    return
                }
                val approved = bridge.confirm(
                    title = "Open link from $serverName?",
                    message = url,
                    action = "Open",
                )
                if (!approved || closed) {
                    replyError(id, -32000, "User declined opening link.")
                    return
                }
                if (bridge.openLink(url)) {
                    replyResult(id, JSONObject())
                } else {
                    replyError(id, -32000, "Could not open link.")
                }
            }

            private suspend fun handleSendMessage(id: Any?, params: JSONObject) {
                val text = extractMcpMessageText(params)
                if (text.isBlank()) {
                    replyError(id, -32602, "Message content is empty.")
                    return
                }
                val approved = bridge.confirm(
                    title = "Send message from $serverName?",
                    message = text,
                    action = "Send",
                )
                if (!approved || closed) {
                    replyError(id, -32000, "User declined sending message.")
                    return
                }
                val sendParams = JSONObject()
                    .put("threadId", rawConvTid)
                    .put("text", text)
                    .put("mode", "followup")
                    .apply {
                        convRoute.remoteMachine?.let { (nodeId, name) ->
                            put("machine", JSONObject().put("nodeId", nodeId).put("name", name))
                        }
                    }
                when (val res = directRpc(convRoute.transportEnvironmentId, LiveGoatCoreClient.METHOD_SEND_INPUT, sendParams)) {
                    is HostCallResult.Failure -> replyError(id, -32000, res.error.message ?: "Could not send message.")
                    is HostCallResult.Success -> replyResult(id, JSONObject())
                }
            }

            private suspend fun handleDownloadFile(id: Any?, params: JSONObject) {
                val contents = params.optJSONArray("contents")
                if (contents == null || contents.length() == 0) {
                    replyError(id, -32602, "No file contents provided.")
                    return
                }
                val decodedFiles = mutableListOf<Triple<String, String, ByteArray>>()
                var totalBytes = 0L

                fun appendContentObject(obj: JSONObject, fallbackIndex: Int, fallbackName: String? = null): Boolean {
                    val rawName = obj.optNonNullString("uri").substringAfterLast('/')
                        .ifBlank { obj.optNonNullString("name").ifBlank { fallbackName ?: "download-$fallbackIndex" } }
                    val mime = obj.optNonNullString("mimeType").ifBlank { "application/octet-stream" }
                    val blob = obj.optNonNullString("blob")
                    val text = obj.optNonNullString("text")
                    val bytes = when {
                        blob.isNotEmpty() -> runCatching { Base64.decode(blob, Base64.DEFAULT) }.getOrNull()
                        text.isNotEmpty() -> text.toByteArray(Charsets.UTF_8)
                        else -> null
                    } ?: return true
                    totalBytes += bytes.size.toLong()
                    if (totalBytes > MCP_APP_MAX_DOWNLOAD_BYTES) return false
                    decodedFiles.add(Triple(rawName, mime, bytes))
                    return true
                }

                for (i in 0 until contents.length()) {
                    val item = contents.optJSONObject(i) ?: continue
                    val itemType = item.optNonNullString("type").lowercase(Locale.US)
                    val embeddedResource = item.optJSONObject("resource")
                    if (embeddedResource != null) {
                        if (!appendContentObject(embeddedResource, i + 1, item.optNonNullString("name").ifBlank { null })) {
                            replyError(id, -32602, "Download exceeds 25 MB limit.")
                            return
                        }
                        continue
                    }
                    if (itemType == "resource_link") {
                        val uri = item.optNonNullString("uri").trim()
                        if (uri.isEmpty()) continue
                        val readRes = sendMcpAppRpc(JSONObject().put("op", "read_resource").put("uri", uri))
                        if (readRes is HostCallResult.Failure) {
                            replyError(id, -32000, readRes.error.message ?: "Could not read linked resource.")
                            return
                        }
                        val payload = (readRes as HostCallResult.Success).value.let { root ->
                            root.optJSONObject("mcpReadResource")
                                ?: root.optJSONObject("value")?.optJSONObject("mcpReadResource")
                                ?: root
                        }
                        val resolvedContents = payload.optJSONArray("contents") ?: continue
                        for (j in 0 until resolvedContents.length()) {
                            val resolvedObj = resolvedContents.optJSONObject(j) ?: continue
                            if (!appendContentObject(resolvedObj, i + 1, item.optNonNullString("name").ifBlank { null })) {
                                replyError(id, -32602, "Download exceeds 25 MB limit.")
                                return
                            }
                        }
                        continue
                    }
                    if (!appendContentObject(item, i + 1)) {
                        replyError(id, -32602, "Download exceeds 25 MB limit.")
                        return
                    }
                }
                if (decodedFiles.isEmpty()) {
                    replyError(id, -32602, "No valid file content to save.")
                    return
                }
                val approved = bridge.confirm(
                    title = "Save file from $serverName?",
                    message = decodedFiles.joinToString(", ") { it.first },
                    action = "Save",
                )
                if (!approved || closed) {
                    replyError(id, -32000, "User declined file save.")
                    return
                }
                var allOk = true
                for ((name, mime, bytes) in decodedFiles) {
                    if (!bridge.shareFile(name, mime, bytes)) allOk = false
                }
                if (allOk) replyResult(id, JSONObject()) else replyError(id, -32000, "Could not save file.")
            }

            private suspend fun sendMcpAppRpc(requestBody: JSONObject): HostCallResult<JSONObject> {
                val rpcParams = JSONObject()
                    .put("threadId", route.rawThreadId)
                    .put("itemId", itemId)
                    .put("request", requestBody)
                    .apply {
                        route.remoteMachine?.let { (nodeId, name) ->
                            put("machine", JSONObject().put("nodeId", nodeId).put("name", name))
                        }
                    }
                return directRpc(route.transportEnvironmentId, "mcp_app_request", rpcParams)
            }

            override fun close() {
                closed = true
            }
        }
        return HostCallResult.Success(session)
    }

    override fun heldThreadRefs(): List<HeldThreadRef> {
        val seen = LinkedHashSet<HeldThreadRef>()
        for (summary in workspaceFlow.value.threads) {
            val parsed = HostScopedThreadId.parse(summary.id, summary.environmentId)
            val decoded = decodeRemoteMachineThreadId(parsed.threadId)
            val env = decoded?.nodeId ?: summary.environmentId.ifBlank { parsed.environmentId }
            val tid = decoded?.threadId ?: parsed.threadId
            if (env.isNotBlank() && tid.isNotBlank()) {
                seen.add(HeldThreadRef(environmentId = env, threadId = tid))
            }
        }
        for (scopedKey in threadFlows.keys) {
            val parsed = HostScopedThreadId.parse(scopedKey)
            val decoded = decodeRemoteMachineThreadId(parsed.threadId)
            val env = decoded?.nodeId ?: parsed.environmentId
            val tid = decoded?.threadId ?: parsed.threadId
            if (env.isNotBlank() && tid.isNotBlank()) {
                seen.add(HeldThreadRef(environmentId = env, threadId = tid))
            }
        }
        return seen.toList()
    }

    override fun observeAwaitingUser(environmentId: String, threadId: String): StateFlow<Boolean> {
        val parsed = HostScopedThreadId.parse(threadId, environmentId)
        val decoded = decodeRemoteMachineThreadId(parsed.threadId)
        val effectiveEnv = decoded?.nodeId ?: parsed.environmentId.ifBlank { environmentId }
        val rawTid = decoded?.threadId ?: parsed.threadId
        val scopedKey = HostScopedThreadId.format(effectiveEnv, rawTid)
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

    private data class MediaRoute(
        val transportEnvironmentId: String,
        val rawThreadId: String,
        val remoteMachine: Pair<String, String>?,
    )

    private data class McpAppToolCallPayload(
        val arguments: JSONObject,
        val result: JSONObject?,
    )

    private data class McpAppItemMeta(
        val server: String?,
        val attachmentId: String?,
        val allow: String?,
        val frameDomains: List<String>,
        val toolArguments: JSONObject = JSONObject(),
        val toolResult: JSONObject? = null,
    )

    private fun resolveMediaRoute(environmentId: String, threadId: String?): MediaRoute? {
        val explicitEnv = environmentId.trim()
        val parsedThread = threadId?.takeIf { it.isNotBlank() }?.let { HostScopedThreadId.parse(it, explicitEnv) }
        val decodedRemote = parsedThread?.threadId?.let(::decodeRemoteMachineThreadId)
        val rawThreadId = decodedRemote?.threadId ?: parsedThread?.threadId.orEmpty()
        val targetEnv = decodedRemote?.nodeId
            ?: parsedThread?.environmentId?.takeIf { it.isNotBlank() }
            ?: explicitEnv
        val route = runtime.resolveRouteTarget(targetEnv)
        if (route != null && runtime.resolveAttachedSocket(route.transportEnvironmentId) != null) {
            val remoteMachine = route.remoteMachine ?: decodedRemote?.let { it.nodeId to it.nodeId }
            return MediaRoute(route.transportEnvironmentId, rawThreadId, remoteMachine)
        }
        // If `threadId` carried `goat2-remote:<peerNode>:<rawTid>` over a directly attached hub `explicitEnv`,
        // route via `explicitEnv` with `machine = peerNode` even before fleet metadata registers the peer.
        if (decodedRemote != null && explicitEnv.isNotEmpty() && runtime.resolveAttachedSocket(explicitEnv) != null) {
            return MediaRoute(explicitEnv, rawThreadId, decodedRemote.nodeId to decodedRemote.nodeId)
        }
        return null
    }

    private fun resolveAbsoluteWorkspaceCwd(targetEnv: String, rawThreadId: String): String? {
        val scopedKey = if (rawThreadId.isNotBlank()) HostScopedThreadId.format(targetEnv, rawThreadId) else ""
        val summary = workspaceFlow.value.threads.firstOrNull {
            it.id == scopedKey ||
                (rawThreadId.isNotBlank() && HostScopedThreadId.parse(it.id, it.environmentId).threadId == rawThreadId)
        }
        val fromSummary = summary?.threadCwd?.takeIf(::isAbsoluteWorkspacePath)
            ?: summary?.workspaceRoot?.takeIf(::isAbsoluteWorkspacePath)
        if (fromSummary != null) return fromSummary
        val projectRoot = runtime.frames.allProjects()
            .firstOrNull { (envId, proj) ->
                envId == targetEnv && !proj.archived && isAbsoluteWorkspacePath(proj.workspaceRoot)
            }?.second?.workspaceRoot
        return projectRoot?.takeIf(::isAbsoluteWorkspacePath)
    }

    private fun isAbsoluteWorkspacePath(path: String?): Boolean {
        val trimmed = path?.trim().orEmpty()
        if (trimmed.isEmpty() || trimmed == "." || trimmed == "/") return false
        if (trimmed.startsWith("/")) return true
        return trimmed.length >= 3 && trimmed[0].isLetter() && trimmed[1] == ':' && (trimmed[2] == '\\' || trimmed[2] == '/')
    }

    private fun appendMachineQueryIfNeeded(path: String, machineNodeId: String?): String {
        val node = machineNodeId?.trim().orEmpty()
        if (node.isEmpty()) return path
        if (path.contains("?machine=") || path.contains("&machine=")) return path
        val sep = if ('?' in path) '&' else '?'
        return "$path${sep}machine=${URLEncoder.encode(node, "UTF-8")}"
    }

    private suspend fun downloadAssetPayload(
        transportEnv: String,
        relativeUrl: String,
        fallbackName: String,
        fallbackMime: String,
    ): HostCallResult<HostMediaPayload> = try {
        val (bytes, headerMime) = penHttp.fetchBytes(transportEnv, relativeUrl)
        val mime = headerMime.substringBefore(';').trim().takeIf { it.isNotEmpty() } ?: fallbackMime
        HostCallResult.Success(HostMediaPayload(name = fallbackName, mimeType = mime, bytes = bytes, sourceUrl = relativeUrl))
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
        val mime = headerMime.substringBefore(';').trim().takeIf { it.isNotEmpty() } ?: fallbackMime
        HostCallResult.Success(fallbackName to mime)
    } catch (cancelled: CancellationException) {
        throw cancelled
    } catch (error: Throwable) {
        HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED, message = error.message))
    }

    private suspend fun artifactRpc(
        environmentId: String,
        method: String,
        params: JSONObject,
    ): HostCallResult<JSONObject> {
        val envId = environmentId.trim()
        if (envId.isEmpty()) {
            return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED))
        }
        val route = runtime.resolveRouteTarget(envId)
            ?: return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED))
        val transportEnv = route.transportEnvironmentId
        if (runtime.resolveAttachedSocket(transportEnv) == null) {
            return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED))
        }
        val wiredParams = JSONObject(params.toString()).apply {
            if (!has("machine")) {
                route.remoteMachine?.let { (nodeId, name) ->
                    put("machine", JSONObject().put("nodeId", nodeId).put("name", name))
                }
            }
        }
        return directRpc(transportEnv, method, wiredParams)
    }

    private suspend fun directRpc(
        transportEnv: String,
        method: String,
        params: JSONObject,
    ): HostCallResult<JSONObject> {
        if (transportEnv.isBlank() || runtime.resolveAttachedSocket(transportEnv) == null) {
            return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED))
        }
        return when (val res = runtime.performCanonicalRpc(transportEnv, method, params, freshCid())) {
            is CoreValueResult.Failure -> HostCallResult.Failure(
                HostCallError(
                    code = translateRpcErrorCode(res.errorCode) ?: if (res.isUnavailable) HostCallError.NOT_CONNECTED else null,
                    message = res.message,
                ),
            )
            is CoreValueResult.Success -> {
                val json = runCatching { JSONObject(res.value) }.getOrNull()
                    ?: return HostCallResult.Failure(HostCallError(code = HostCallError.BAD_ANSWER))
                HostCallResult.Success(json)
            }
        }
    }

    /** Translates `goat2-client-core` numeric JSON-RPC error codes into canonical string codes for `HostCallError`. */
    private fun translateRpcErrorCode(code: String?): String? = when (code?.trim()) {
        null, "" -> null
        "-32001" -> "permission_denied"
        "-32003" -> "not_available"
        "-32004" -> "not_found"
        "-32009" -> "version_conflict"
        "-32602" -> "invalid_request"
        else -> code.trim()
    }

    private fun extractRelativeAssetUrl(root: JSONObject): String? {
        val asset = root.optJSONObject("assetUrl") ?: root.optJSONObject("value")?.optJSONObject("assetUrl") ?: root
        val relative = asset.optNonNullString("relativeUrl").trim()
        if (relative.isNotEmpty()) return relative
        return asset.optNonNullString("url").trim().takeIf { it.isNotEmpty() }
    }

    private fun parseMcpAppItemMeta(root: JSONObject): McpAppItemMeta? {
        val item = root.optJSONObject("turnItem")
            ?: root.optJSONObject("value")?.optJSONObject("turnItem")
            ?: root.optJSONObject("item")
            ?: root
        val body = item.optJSONObject("body") ?: item
        val outputMeta = body.optJSONObject("outputMeta") ?: item.optJSONObject("outputMeta")
        val output = body.optJSONObject("output") ?: item.optJSONObject("output")
        val appObj = outputMeta?.optJSONObject("goatMcpApp")
            ?: outputMeta?.optJSONObject("t3McpApp")
            ?: output?.optJSONObject("goatMcpApp")
            ?: output?.optJSONObject("t3McpApp")
            ?: body.optJSONObject("goatMcpApp")
            ?: body.optJSONObject("t3McpApp")
            ?: item.optJSONObject("goatMcpApp")
            ?: item.optJSONObject("t3McpApp")
            ?: outputMeta?.optJSONObject("inlineApp")
            ?: outputMeta?.optJSONObject("app")
            ?: body.optJSONObject("inlineApp")
            ?: body.optJSONObject("mcpApp")
            ?: item.optJSONObject("inlineApp")
            ?: item.optJSONObject("mcpApp")
            ?: return null
        val server = appObj.optNonNullString("server")
            .ifBlank { appObj.optNonNullString("serverName") }
            .ifBlank { appObj.optNonNullString("title") }
            .takeIf { it.isNotBlank() }
        val attachmentId = appObj.optNonNullString("attachmentId")
            .ifBlank { appObj.optNonNullString("htmlAttachmentId") }
            .ifBlank { body.optNonNullString("attachmentId") }
            .takeIf { it.isNotBlank() }
        val allow = buildMcpAppAllowAttribute(appObj.optJSONObject("permissions"))
            .ifBlank { appObj.optNonNullString("allow") }
            .takeIf { it.isNotBlank() }
        val csp = appObj.optJSONObject("csp")
        val domainsArr = csp?.optJSONArray("frameDomains") ?: appObj.optJSONArray("frameDomains") ?: JSONArray()
        val domains = buildList(domainsArr.length()) {
            for (i in 0 until domainsArr.length()) {
                domainsArr.optString(i).trim().takeIf { it.isNotEmpty() }?.let(::add)
            }
        }
        val toolArguments = body.optJSONObject("input")
            ?: item.optJSONObject("input")
            ?: JSONObject()
        val rawResult = output?.optJSONObject("result")
            ?: output?.takeIf { it.has("content") || it.has("structuredContent") || it.has("isError") }
        val toolResult = rawResult?.let(::normalizeMcpAppToolResult)
        return McpAppItemMeta(
            server = server,
            attachmentId = attachmentId,
            allow = allow,
            frameDomains = domains,
            toolArguments = toolArguments,
            toolResult = toolResult,
        )
    }

    private fun buildMcpAppAllowAttribute(permissions: JSONObject?): String {
        if (permissions == null) return ""
        fun granted(key: String): Boolean =
            permissions.optJSONObject(key) != null || permissions.optBoolean(key, false)
        val features = ArrayList<String>(4)
        if (granted("camera")) features.add("camera")
        if (granted("microphone")) features.add("microphone")
        if (granted("geolocation")) features.add("geolocation")
        if (granted("clipboardWrite")) features.add("clipboard-write")
        return features.joinToString("; ")
    }

    private fun normalizeMcpAppToolResult(raw: JSONObject): JSONObject {
        val out = JSONObject()
        out.put("content", raw.optJSONArray("content") ?: JSONArray())
        raw.optJSONObject("structuredContent")?.let { out.put("structuredContent", it) }
        if (raw.has("isError") && !raw.isNull("isError")) {
            out.put("isError", raw.optBoolean("isError", false))
        }
        return out
    }

    private fun serializeHostContext(ctx: McpAppHostContext): JSONObject {
        val dims = JSONObject().put("width", ctx.containerWidth).apply {
            ctx.containerHeight?.let { put("height", it) }
            ctx.containerMaxHeight?.let { put("maxHeight", it) }
        }
        val vars = JSONObject().apply {
            ctx.styleVariables.forEach { (k, v) -> put(k, v) }
        }
        return JSONObject()
            .put("displayMode", ctx.displayMode.wire)
            .put("availableDisplayModes", JSONArray(ctx.availableDisplayModes.map { it.wire }))
            .put("containerDimensions", dims)
            .put("theme", ctx.theme)
            .put("styles", JSONObject().put("variables", vars))
            .put("locale", ctx.locale)
            .put("timeZone", ctx.timeZone)
            .put("userAgent", ctx.userAgent)
            .put("platform", ctx.platform)
            .put("deviceCapabilities", JSONObject().put("touch", ctx.touch).put("hover", ctx.hover))
    }

    private fun extractMcpMessageText(params: JSONObject): String {
        val direct = params.optNonNullString("text").trim()
        if (direct.isNotEmpty()) return direct
        val content = params.optJSONArray("content") ?: return ""
        return buildList(content.length()) {
            for (i in 0 until content.length()) {
                val block = content.optJSONObject(i) ?: continue
                if (block.optString("type") == "text") {
                    block.optNonNullString("text").trim().takeIf { it.isNotEmpty() }?.let(::add)
                }
            }
        }.joinToString("\n")
    }

    private fun computeWorkspaceAssetPath(source: String, cwd: String): String {
        val cleanCwd = cwd.trimEnd('/')
        if (cleanCwd.isNotEmpty() && source.startsWith("$cleanCwd/")) {
            return source.removePrefix("$cleanCwd/")
        }
        return source
    }

    private fun decodeDataUriImage(source: String): HostMediaPayload? {
        if (!source.startsWith("data:image/", ignoreCase = true)) return null
        val comma = source.indexOf(',')
        if (comma <= 0) return null
        val meta = source.substring(5, comma)
        if (!meta.contains(";base64", ignoreCase = true)) return null
        val mime = meta.substringBefore(';').trim().ifEmpty { "image/png" }
        val payload = source.substring(comma + 1)
        val bytes = runCatching { Base64.decode(payload, Base64.DEFAULT) }.getOrNull() ?: return null
        if (bytes.isEmpty()) return null
        return HostMediaPayload(name = "image.${mime.substringAfter('/').substringBefore('+')}", mimeType = mime, bytes = bytes)
    }

    private fun inferMimeFromName(name: String): String =
        when (name.substringBefore('?').substringAfterLast('.', "").lowercase(Locale.US)) {
            "jpg", "jpeg" -> "image/jpeg"
            "gif" -> "image/gif"
            "webp" -> "image/webp"
            "svg" -> "image/svg+xml"
            "heic" -> "image/heic"
            "heif" -> "image/heif"
            "pdf" -> "application/pdf"
            "html", "htm" -> "text/html; charset=utf-8"
            else -> "image/png"
        }

    private fun parseArtifactRecord(obj: JSONObject): ArtifactRecord? {
        val id = obj.optNonNullString("artifactId").trim()
        if (id.isEmpty()) return null
        val created = obj.optLong("createdAtMs", 0L)
        val updated = obj.optLong("updatedAtMs", created)
        return ArtifactRecord(
            artifactId = id,
            title = obj.optNonNullString("title").ifBlank { id },
            kind = obj.optNonNullString("kind").ifBlank { "markdown" },
            latestVersion = obj.optInt("latestVersion", 1).coerceAtLeast(1),
            latestVersionId = obj.optNonNullString("latestVersionId").ifBlank { "v1" },
            updatedAtMs = updated,
            createdAtMs = created,
            starred = obj.optBoolean("starred", false),
            versionCount = if (obj.has("versionCount") && !obj.isNull("versionCount")) obj.optInt("versionCount") else null,
            pinnedCount = if (obj.has("pinnedCount") && !obj.isNull("pinnedCount")) obj.optInt("pinnedCount") else null,
        )
    }

    private fun parseArtifactVersion(obj: JSONObject): ArtifactVersionRecord? {
        val id = obj.optNonNullString("artifactId").trim()
        if (id.isEmpty()) return null
        return ArtifactVersionRecord(
            artifactId = id,
            version = obj.optInt("version", 1).coerceAtLeast(1),
            versionId = obj.optNonNullString("versionId").ifBlank { "v${obj.optInt("version", 1)}" },
            contentSha256 = obj.optNonNullString("contentSha256"),
            rawBytes = obj.optLong("rawBytes", 0L).coerceAtLeast(0L),
            pinned = obj.optBoolean("pinned", false),
            change = obj.optNonNullString("change").ifBlank { "created" },
            createdAtMs = obj.optLong("createdAtMs", 0L),
        )
    }

    private fun parseArtifactDetail(root: JSONObject): ArtifactDetail? {
        val container = root.optJSONObject("artifactDetail")
            ?: root.optJSONObject("value")?.optJSONObject("artifactDetail")
            ?: root
        val artifact = container.optJSONObject("artifact")?.let(::parseArtifactRecord) ?: return null
        val verArr = container.optJSONArray("versions") ?: JSONArray()
        val versions = buildList(verArr.length()) {
            for (i in 0 until verArr.length()) {
                verArr.optJSONObject(i)?.let(::parseArtifactVersion)?.let(::add)
            }
        }
        return ArtifactDetail(artifact = artifact, versions = versions)
    }

    private fun JSONObject.optNonNullString(key: String): String =
        if (isNull(key)) "" else optString(key, "")

    companion object {
        private const val MAX_OPTIMISTIC_ENTRIES: Int = 24
        private const val MAX_OPTIMISTIC_ENTRY_BYTES: Long = 10L * 1024L * 1024L
        private const val MAX_OPTIMISTIC_TOTAL_BYTES: Long = 24L * 1024L * 1024L
        private const val DEFAULT_MCP_LOOPBACK_TTL_MS: Long = 5L * 60L * 1000L

        private val registryLock = Any()
        private val registry = WeakHashMap<LiveGoatCoreClientRuntime, LiveGoatRichContentHost>()

        private val MEDIA_GEN_FILE_PATH = Regex("^/api/media-gen/file/[A-Za-z0-9._-]{1,256}$")

        internal fun forRuntime(
            runtime: LiveGoatCoreClientRuntime,
            penHttp: LivePenHttp,
        ): LiveGoatRichContentHost = synchronized(registryLock) {
            registry[runtime] ?: LiveGoatRichContentHost(
                runtime = runtime,
                workspaceFlow = runtime.workspaceFlow,
                threadFlows = runtime.threadFlows,
                penHttp = penHttp,
                secretStore = null,
            ).also { registry[runtime] = it }
        }

        internal fun isAllowedRichAssetPath(path: String): Boolean {
            val trimmed = path.trim()
            if (!LivePenHttp.isValidMediaPath(trimmed)) return false
            if ('#' in trimmed || '\\' in trimmed) return false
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

private class PrefixedArtifactKeyValueStore(
    environmentId: String,
    private val secretStore: SecureSecretStore?,
) : ArtifactKeyValueStore {
    private val prefix = "goat.artifacts.cache.v1.$environmentId."
    private val indexKey = "${prefix}__keys__"
    private val memory = ConcurrentHashMap<String, String>()

    override fun read(key: String): String? =
        memory[key] ?: secretStore?.getString(prefix + key)?.also { memory[key] = it }

    override fun write(key: String, value: String) {
        memory[key] = value
        secretStore?.putString(prefix + key, value)
        updateKeyIndex { it + key }
    }

    override fun remove(key: String) {
        memory.remove(key)
        secretStore?.remove(prefix + key)
        updateKeyIndex { it - key }
    }

    @Synchronized
    override fun keys(prefix: String): List<String> {
        val known = readKeyIndex() + memory.keys
        return known.filter { it.startsWith(prefix) }.sorted()
    }

    @Synchronized
    private fun readKeyIndex(): Set<String> {
        val raw = secretStore?.getString(indexKey) ?: return emptySet()
        return runCatching {
            val arr = JSONArray(raw)
            buildSet(arr.length()) {
                for (i in 0 until arr.length()) arr.optString(i).takeIf { it.isNotBlank() }?.let(::add)
            }
        }.getOrDefault(emptySet())
    }

    @Synchronized
    private fun updateKeyIndex(transform: (Set<String>) -> Set<String>) {
        val store = secretStore ?: return
        val next = transform(readKeyIndex())
        store.putString(indexKey, JSONArray(next.toList()).toString())
    }
}
