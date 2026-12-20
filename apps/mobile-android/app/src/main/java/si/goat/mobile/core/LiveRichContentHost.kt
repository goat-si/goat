package si.goat.mobile.core

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/** Optional fast-path implemented by live hosts to stream Pen HTTP media directly into a disk cache sink file. */
internal interface DirectDiskRichMediaHost {
    suspend fun fetchThreadImageToFile(
        environmentId: String,
        threadId: String?,
        source: String,
        sinkFile: File,
    ): HostCallResult<Pair<String, String>>

    suspend fun fetchThreadAttachmentToFile(
        environmentId: String,
        threadId: String?,
        attachmentId: String,
        sinkFile: File,
    ): HostCallResult<Pair<String, String>>
}

/**
 * Live [GoatRichContentHost] implementation over canonical GOAT 2 `artifact_*`, `mcp_app_request`,
 * `create_asset_url`, `workspace_asset_url` RPCs and [LivePenHttp] asset downloads.
 */
internal class LiveRichContentHost(
    private val runtime: LiveGoatCoreClientRuntime,
    private val penHttp: LivePenHttp,
) : GoatRichContentHost, DirectDiskRichMediaHost {

    private val caches = ConcurrentHashMap<String, ArtifactKeyValueStore>()
    private val linkFlows = ConcurrentHashMap<String, StateFlow<EnvironmentLinkPhase>>()
    private val awaitingFlows = ConcurrentHashMap<String, StateFlow<Boolean>>()
    private val attachmentThreadByKey = ConcurrentHashMap<String, String>()
    private val optimisticLock = Any()
    private val optimisticAttachments = LinkedHashMap<String, HostMediaPayload>(16, 0.75f, true)
    private var optimisticTotalBytes: Long = 0L

    fun recordAttachmentThread(environmentId: String, threadId: String, attachmentId: String) {
        val env = environmentId.trim()
        val tid = HostScopedThreadId.parse(threadId, env).threadId.trim()
        val aid = attachmentId.trim()
        if (env.isNotEmpty() && tid.isNotEmpty() && aid.isNotEmpty()) {
            attachmentThreadByKey["$env::$aid"] = tid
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

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    override fun observeEnvironmentLink(environmentId: String): StateFlow<EnvironmentLinkPhase> =
        linkFlows.computeIfAbsent(environmentId) { envId ->
            runtime.workspaceFlow.map { snap ->
                val host = snap.hosts.firstOrNull { it.id == envId }
                when {
                    runtime.isConnected(envId) || host?.isOnline == true -> EnvironmentLinkPhase.CONNECTED
                    snap.connectionState is CoreConnectionState.Connecting -> EnvironmentLinkPhase.CONNECTING
                    else -> EnvironmentLinkPhase.DISCONNECTED
                }
            }.stateIn(runtime.scope, SharingStarted.WhileSubscribed(5_000L), EnvironmentLinkPhase.DISCONNECTED)
        }

    override suspend fun openArtifactCache(environmentId: String): HostCallResult<ArtifactKeyValueStore> {
        val store = caches.computeIfAbsent(environmentId) {
            object : ArtifactKeyValueStore {
                private val map = ConcurrentHashMap<String, String>()
                override fun read(key: String): String? = map[key]
                override fun write(key: String, value: String) { map[key] = value }
                override fun remove(key: String) { map.remove(key) }
                override fun keys(prefix: String): List<String> = map.keys.filter { it.startsWith(prefix) }
            }
        }
        return HostCallResult.Success(store)
    }

    override suspend fun listArtifacts(environmentId: String): HostCallResult<ArtifactListRead> =
        rpcHost(environmentId, "artifact_list", JSONObject()) { root ->
            val payload = root.optJSONObject("artifactList") ?: root
            val arr = payload.optJSONArray("artifacts") ?: payload.optJSONArray("records") ?: JSONArray()
            val records = buildList(arr.length()) {
                for (i in 0 until arr.length()) arr.optJSONObject(i)?.let { add(parseArtifactRecord(it)) }
            }
            val hasNextCursor = payload.has("nextCursor") && !payload.isNull("nextCursor") &&
                payload.optString("nextCursor").isNotBlank()
            val complete = if (payload.has("complete")) payload.optBoolean("complete", !hasNextCursor) else !hasNextCursor
            ArtifactListRead(records = records, complete = complete)
        }

    override suspend fun getArtifact(environmentId: String, artifactId: String): HostCallResult<ArtifactDetail> =
        rpcHost(environmentId, "artifact_get", JSONObject().put("artifactId", artifactId)) { parseArtifactDetail(it, artifactId) }

    override suspend fun readArtifactText(
        environmentId: String,
        artifactId: String,
        version: Int,
    ): HostCallResult<ArtifactText> {
        val params = JSONObject().put("artifactId", artifactId).put("version", version)
        return rpcHost(environmentId, "artifact_read_text", params) { root ->
            val payload = root.optJSONObject("artifactText") ?: root
            val record = parseArtifactRecord(payload.optJSONObject("artifact") ?: payload, fallbackId = artifactId)
            val ver = parseArtifactVersion(payload.optJSONObject("version") ?: payload, artifactId, version)
            ArtifactText(artifact = record, version = ver, text = payload.optString("text"))
        }
    }

    override suspend fun setArtifactPinned(
        environmentId: String,
        artifactId: String,
        version: Int,
        pinned: Boolean,
    ): HostCallResult<ArtifactDetail> {
        val params = JSONObject().put("artifactId", artifactId).put("version", version).put("pinned", pinned)
        return rpcHost(environmentId, "artifact_set_pinned", params) { parseArtifactDetail(it, artifactId) }
    }

    override suspend fun renameArtifact(
        environmentId: String,
        artifactId: String,
        title: String,
    ): HostCallResult<ArtifactDetail> {
        val params = JSONObject().put("artifactId", artifactId).put("title", title)
        return rpcHost(environmentId, "artifact_rename", params) { parseArtifactDetail(it, artifactId) }
    }

    override suspend fun setArtifactStarred(
        environmentId: String,
        artifactId: String,
        starred: Boolean,
    ): HostCallResult<ArtifactDetail> {
        val params = JSONObject().put("artifactId", artifactId).put("starred", starred)
        return rpcHost(environmentId, "artifact_set_starred", params) { parseArtifactDetail(it, artifactId) }
    }

    override suspend fun deleteArtifact(
        environmentId: String,
        artifactId: String,
        expectedVersion: Int,
    ): HostCallResult<ArtifactDeleted> {
        val params = JSONObject().put("artifactId", artifactId).put("expectedVersion", expectedVersion)
        return rpcHost(environmentId, "artifact_delete", params) { root ->
            val payload = root.optJSONObject("artifactDeleted") ?: root
            ArtifactDeleted(
                artifact = parseArtifactRecord(payload.optJSONObject("artifact") ?: payload, fallbackId = artifactId),
                replayed = payload.optBoolean("replayed", false),
            )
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
        return rpcHost(environmentId, "artifact_restore", params) { root ->
            val payload = root.optJSONObject("artifactWrite") ?: root
            ArtifactWrite(
                artifact = parseArtifactRecord(payload.optJSONObject("artifact") ?: payload, fallbackId = artifactId),
                version = parseArtifactVersion(payload.optJSONObject("version") ?: payload, artifactId, version),
                replayed = payload.optBoolean("replayed", false),
            )
        }
    }

    override suspend fun loadTurnArtifacts(
        environmentId: String,
        threadId: String,
    ): HostCallResult<Map<String, List<TurnArtifactTarget>>> {
        val rawTid = HostScopedThreadId.parse(threadId, environmentId).threadId
        val params = JSONObject().put("threadId", rawTid)
        return rpcHost(environmentId, "artifact_list", params) { root ->
            val payload = root.optJSONObject("artifactList") ?: root
            val arr = payload.optJSONArray("artifacts") ?: payload.optJSONArray("records") ?: JSONArray()
            val byMsg = LinkedHashMap<String, MutableList<TurnArtifactTarget>>()
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val id = obj.optString("artifactId").ifBlank { obj.optString("id") }
                if (id.isBlank()) continue
                val msgId = obj.optString("messageId").ifBlank { obj.optString("itemId").ifBlank { rawTid } }
                byMsg.getOrPut(msgId) { mutableListOf() }.add(
                    TurnArtifactTarget(
                        key = "$msgId:$id",
                        artifactId = id,
                        title = obj.optString("title").ifBlank { null },
                        version = if (obj.has("latestVersion")) obj.optInt("latestVersion") else null,
                    ),
                )
            }
            byMsg
        }
    }

    override suspend fun loadThreadImage(
        environmentId: String,
        threadId: String?,
        source: String,
    ): HostCallResult<HostMediaPayload> {
        val path = resolveAssetUrl(environmentId, threadId, source)
            ?: return HostCallResult.Failure(
                HostCallError(code = HostCallError.NOT_CONNECTED, message = "Could not resolve host image asset URL."),
            )
        return fetchMedia(environmentId, path)
    }

    override suspend fun loadThreadAttachment(
        environmentId: String,
        threadId: String?,
        attachmentId: String,
    ): HostCallResult<HostMediaPayload> {
        val cleanAttachmentId = attachmentId.trim()
        val optimistic = getOptimisticAttachment(environmentId, cleanAttachmentId)
        val rawTid = threadId?.takeIf { it.isNotBlank() }?.let { HostScopedThreadId.parse(it, environmentId).threadId }
            ?: attachmentThreadByKey["${environmentId.trim()}::$cleanAttachmentId"]
            ?: runtime.workspaceFlow.value.threads.firstOrNull { it.environmentId == environmentId }
                ?.let { HostScopedThreadId.parse(it.id, environmentId).threadId }
        if (cleanAttachmentId.isEmpty() || rawTid.isNullOrBlank()) {
            return optimistic?.let { HostCallResult.Success(it) }
                ?: HostCallResult.Failure(
                    HostCallError(code = HostCallError.NOT_CONNECTED, message = "Thread context is unavailable for attachment."),
                )
        }
        val params = JSONObject()
            .put("threadId", rawTid)
            .put("attachmentId", cleanAttachmentId)
        val minted = runtime.performCanonicalRpc(environmentId, "create_asset_url", params, freshCid())
        val relativeUrl = (minted as? CoreValueResult.Success)?.let { ok ->
            extractValidatedAssetPath(ok.value)
        }
        if (relativeUrl == null) {
            if (optimistic != null) return HostCallResult.Success(optimistic)
            val errMsg = (minted as? CoreValueResult.Failure)?.message ?: "Host returned an invalid attachment asset URL."
            return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED, message = errMsg))
        }
        val fetched = fetchMedia(environmentId, relativeUrl)
        return if (fetched is HostCallResult.Failure && optimistic != null) {
            HostCallResult.Success(optimistic)
        } else {
            fetched
        }
    }

    override suspend fun fetchThreadImageToFile(
        environmentId: String,
        threadId: String?,
        source: String,
        sinkFile: File,
    ): HostCallResult<Pair<String, String>> {
        val path = resolveAssetUrl(environmentId, threadId, source)
            ?: return HostCallResult.Failure(
                HostCallError(code = HostCallError.NOT_CONNECTED, message = "Could not resolve host image asset URL."),
            )
        return fetchMediaToFile(environmentId, path, sinkFile)
    }

    override suspend fun fetchThreadAttachmentToFile(
        environmentId: String,
        threadId: String?,
        attachmentId: String,
        sinkFile: File,
    ): HostCallResult<Pair<String, String>> {
        val cleanAttachmentId = attachmentId.trim()
        val optimistic = getOptimisticAttachment(environmentId, cleanAttachmentId)
        val rawTid = threadId?.takeIf { it.isNotBlank() }?.let { HostScopedThreadId.parse(it, environmentId).threadId }
            ?: attachmentThreadByKey["${environmentId.trim()}::$cleanAttachmentId"]
            ?: runtime.workspaceFlow.value.threads.firstOrNull { it.environmentId == environmentId }
                ?.let { HostScopedThreadId.parse(it.id, environmentId).threadId }
        if (cleanAttachmentId.isEmpty() || rawTid.isNullOrBlank()) {
            return if (optimistic != null) {
                sinkFile.writeBytes(optimistic.bytes)
                HostCallResult.Success(optimistic.name to optimistic.mimeType)
            } else {
                HostCallResult.Failure(
                    HostCallError(code = HostCallError.NOT_CONNECTED, message = "Thread context is unavailable for attachment."),
                )
            }
        }
        val params = JSONObject()
            .put("threadId", rawTid)
            .put("attachmentId", cleanAttachmentId)
        val minted = runtime.performCanonicalRpc(environmentId, "create_asset_url", params, freshCid())
        val relativeUrl = (minted as? CoreValueResult.Success)?.let { ok ->
            extractValidatedAssetPath(ok.value)
        }
        if (relativeUrl == null) {
            if (optimistic != null) {
                sinkFile.writeBytes(optimistic.bytes)
                return HostCallResult.Success(optimistic.name to optimistic.mimeType)
            }
            val errMsg = (minted as? CoreValueResult.Failure)?.message ?: "Host returned an invalid attachment asset URL."
            return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED, message = errMsg))
        }
        val fetched = fetchMediaToFile(environmentId, relativeUrl, sinkFile)
        return if (fetched is HostCallResult.Failure && optimistic != null) {
            sinkFile.writeBytes(optimistic.bytes)
            HostCallResult.Success(optimistic.name to optimistic.mimeType)
        } else {
            fetched
        }
    }

    override suspend fun resolveMcpApp(
        environmentId: String,
        threadId: String,
        itemId: String,
        revision: String?,
    ): HostCallResult<McpAppDocument> {
        val uri = revision?.trim()?.takeIf { it.isNotEmpty() }
            ?: return HostCallResult.Failure(
                HostCallError(code = null, message = "MCP app resource URI is unavailable for item '$itemId'."),
            )
        val rawTid = HostScopedThreadId.parse(threadId, environmentId).threadId
        val params = JSONObject()
            .put("threadId", rawTid)
            .put("itemId", itemId)
            .put("request", JSONObject().put("op", "read_resource").put("uri", uri))
        return rpcHost(environmentId, "mcp_app_request", params) { root ->
            val payload = root.optJSONObject("mcpReadResource") ?: root
            val domainsArr = payload.optJSONArray("frameDomains") ?: JSONArray()
            val domains = buildList(domainsArr.length()) {
                for (i in 0 until domainsArr.length()) {
                    domainsArr.optString(i).takeIf { it.isNotBlank() }?.let(::add)
                }
            }
            McpAppDocument(
                server = payload.optString("server").ifBlank { payload.optString("title", "MCP App") },
                frameUrl = payload.optString("frameUrl").ifBlank { payload.optString("url") },
                allow = payload.optString("allow"),
                frameDomains = domains,
            )
        }
    }

    override suspend fun openMcpAppSession(
        environmentId: String,
        threadId: String,
        conversationThreadId: String,
        itemId: String,
        bridge: McpAppBridge,
    ): HostCallResult<McpAppSession> {
        val rawTid = HostScopedThreadId.parse(threadId, environmentId).threadId
        val rawConvTid = HostScopedThreadId.parse(conversationThreadId, environmentId).threadId.ifBlank { rawTid }
        val session = object : McpAppSession {
            @Volatile private var closed = false
            override fun receive(message: String, userActivated: Boolean) {
                if (closed) return
                val reqObj = runCatching { JSONObject(message) }.getOrNull() ?: return
                val requestBody = normalizeMcpAppRequestBody(reqObj, rawConvTid) ?: return
                val params = JSONObject()
                    .put("threadId", rawTid)
                    .put("itemId", itemId)
                    .put("request", requestBody)
                runtime.scope.launch {
                    val res = runtime.performCanonicalRpc(environmentId, "mcp_app_request", params, freshCid())
                    if (!closed && res is CoreValueResult.Success) {
                        bridge.postToApp(res.value)
                    }
                }
            }

            override fun close() {
                closed = true
            }
        }
        return HostCallResult.Success(session)
    }

    private fun normalizeMcpAppRequestBody(raw: JSONObject, conversationThreadId: String): JSONObject? {
        val op = raw.optString("op").trim()
        if (op.isNotEmpty()) {
            return when (op) {
                "call_tool" -> {
                    val name = raw.optString("name").trim()
                    if (name.isEmpty()) null
                    else JSONObject().put("op", "call_tool").put("name", name).put("arguments", raw.optJSONObject("arguments") ?: JSONObject())
                }
                "tool_info" -> {
                    val name = raw.optString("name").trim()
                    if (name.isEmpty()) null else JSONObject().put("op", "tool_info").put("name", name)
                }
                "read_resource" -> {
                    val uri = raw.optString("uri").trim()
                    if (uri.isEmpty()) null else JSONObject().put("op", "read_resource").put("uri", uri)
                }
                "update_model_context" -> JSONObject().apply {
                    put("op", "update_model_context")
                    put("conversationThreadId", raw.optString("conversationThreadId").ifBlank { conversationThreadId })
                    raw.optJSONArray("content")?.let { put("content", it) }
                    raw.optJSONObject("structuredContent")?.let { put("structuredContent", it) }
                }
                else -> null
            }
        }
        val params = raw.optJSONObject("params") ?: JSONObject()
        return when (raw.optString("method").trim()) {
            "tools/call" -> {
                val name = params.optString("name").trim()
                if (name.isEmpty()) null
                else JSONObject().put("op", "call_tool").put("name", name).put("arguments", params.optJSONObject("arguments") ?: JSONObject())
            }
            "resources/read" -> {
                val uri = params.optString("uri").trim()
                if (uri.isEmpty()) null else JSONObject().put("op", "read_resource").put("uri", uri)
            }
            "ui/update-model-context" -> JSONObject().apply {
                put("op", "update_model_context")
                put("conversationThreadId", conversationThreadId)
                params.optJSONArray("content")?.let { put("content", it) }
                params.optJSONObject("structuredContent")?.let { put("structuredContent", it) }
            }
            else -> null
        }
    }

    override fun observeAwaitingUser(environmentId: String, threadId: String): StateFlow<Boolean> {
        val scoped = HostScopedThreadId.format(environmentId, HostScopedThreadId.parse(threadId, environmentId).threadId)
        return awaitingFlows.computeIfAbsent(scoped) { key ->
            runtime.workspaceFlow.map { snap ->
                snap.inboxItems.any { it.requiresAction && (it.threadId == key || it.threadId == threadId) }
            }.stateIn(runtime.scope, SharingStarted.WhileSubscribed(5_000L), false)
        }
    }

    override fun heldThreadRefs(): List<HeldThreadRef> =
        runtime.workspaceFlow.value.threads.map {
            val parsed = HostScopedThreadId.parse(it.id, it.environmentId)
            HeldThreadRef(parsed.environmentId.ifBlank { it.environmentId }, parsed.threadId)
        }

    private suspend fun resolveAssetUrl(environmentId: String, threadId: String?, relativePath: String): String? {
        val trimmed = relativePath.trim()
        if (isValidHostAssetPath(trimmed) || (trimmed.startsWith("/api/media-gen/") && LivePenHttp.isValidMediaPath(trimmed))) {
            return trimmed
        }
        val rawTid = threadId?.takeIf { it.isNotBlank() }?.let { HostScopedThreadId.parse(it, environmentId).threadId }
        val scopedId = rawTid?.let { HostScopedThreadId.format(environmentId, it) }
        val cwd = runtime.workspaceFlow.value.threads
            .firstOrNull { it.id == scopedId || it.id == threadId }
            ?.let { it.threadCwd?.takeIf(String::isNotBlank) ?: it.workspaceRoot?.takeIf(String::isNotBlank) }
            ?: "."
        val params = JSONObject().apply {
            put("cwd", cwd)
            put("relativePath", trimmed)
            rawTid?.takeIf { it.isNotBlank() }?.let { put("threadId", it) }
        }
        val res = runtime.performCanonicalRpc(environmentId, "workspace_asset_url", params, freshCid())
        return (res as? CoreValueResult.Success)?.let { ok -> extractValidatedAssetPath(ok.value) }
    }

    private fun extractValidatedAssetPath(rawJson: String): String? {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return null
        val payload = root.optJSONObject("assetUrl") ?: root
        val relativeUrl = if (payload.isNull("relativeUrl")) "" else payload.optString("relativeUrl", "").trim()
        val fallbackUrl = if (payload.isNull("url")) "" else payload.optString("url", "").trim()
        val candidate = relativeUrl.ifEmpty { fallbackUrl }
        return candidate.takeIf { isValidHostAssetPath(it) }
    }

    private fun isValidHostAssetPath(path: String): Boolean {
        if (!path.startsWith("/api/assets/")) return false
        if ('?' in path || '#' in path || '\\' in path) return false
        if (!LivePenHttp.isValidMediaPath(path)) return false
        val segments = path.removePrefix("/api/assets/").split('/')
        return segments.size == 2 && segments.all(String::isNotBlank)
    }

    companion object {
        private const val MAX_OPTIMISTIC_ENTRIES: Int = 24
        private const val MAX_OPTIMISTIC_ENTRY_BYTES: Long = 10L * 1024L * 1024L
        private const val MAX_OPTIMISTIC_TOTAL_BYTES: Long = 24L * 1024L * 1024L
    }

    private suspend fun fetchMediaToFile(
        environmentId: String,
        path: String,
        sinkFile: File,
    ): HostCallResult<Pair<String, String>> = try {
        val mime = penHttp.fetchToFile(environmentId, path, sinkFile)
        val name = path.substringAfterLast('/').ifBlank { "asset" }
        HostCallResult.Success(name to mime)
    } catch (cancelled: kotlinx.coroutines.CancellationException) {
        throw cancelled
    } catch (error: Throwable) {
        HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED, message = error.message))
    }

    private suspend fun fetchMedia(environmentId: String, path: String): HostCallResult<HostMediaPayload> = try {
        val (bytes, mime) = penHttp.fetchBytes(environmentId, path)
        val name = path.substringAfterLast('/').ifBlank { "asset" }
        HostCallResult.Success(HostMediaPayload(name = name, mimeType = mime, bytes = bytes, sourceUrl = path))
    } catch (cancelled: kotlinx.coroutines.CancellationException) {
        throw cancelled
    } catch (error: Throwable) {
        HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED, message = error.message))
    }

    private suspend inline fun <T> rpcHost(
        environmentId: String,
        method: String,
        params: JSONObject,
        parse: (JSONObject) -> T,
    ): HostCallResult<T> = when (val res = runtime.performCanonicalRpc(environmentId, method, params, freshCid())) {
        is CoreValueResult.Failure -> HostCallResult.Failure(
            HostCallError(
                code = if (res.isUnavailable) HostCallError.NOT_CONNECTED else null,
                message = res.message,
            ),
        )
        is CoreValueResult.Success -> HostCallResult.Success(
            parse(runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()),
        )
    }

    private fun parseArtifactRecord(obj: JSONObject, fallbackId: String = ""): ArtifactRecord = ArtifactRecord(
        artifactId = obj.optString("artifactId").ifBlank { obj.optString("id").ifBlank { fallbackId } },
        title = obj.optString("title"),
        kind = obj.optString("kind", "markdown"),
        latestVersion = obj.optInt("latestVersion", 1),
        latestVersionId = obj.optString("latestVersionId"),
        updatedAtMs = obj.optLong("updatedAtMs", 0L),
        createdAtMs = obj.optLong("createdAtMs", 0L),
        starred = obj.optBoolean("starred", false),
        versionCount = if (obj.has("versionCount")) obj.optInt("versionCount") else null,
        pinnedCount = if (obj.has("pinnedCount")) obj.optInt("pinnedCount") else null,
    )

    private fun parseArtifactVersion(obj: JSONObject, artifactId: String, fallbackVersion: Int = 1): ArtifactVersionRecord =
        ArtifactVersionRecord(
            artifactId = obj.optString("artifactId").ifBlank { artifactId },
            version = obj.optInt("version", fallbackVersion),
            versionId = obj.optString("versionId"),
            contentSha256 = obj.optString("contentSha256"),
            rawBytes = obj.optLong("rawBytes", 0L),
            pinned = obj.optBoolean("pinned", false),
            change = obj.optString("change"),
            createdAtMs = obj.optLong("createdAtMs", 0L),
        )

    private fun parseArtifactDetail(root: JSONObject, artifactId: String): ArtifactDetail {
        val payload = root.optJSONObject("artifactDetail") ?: root
        val record = parseArtifactRecord(payload.optJSONObject("artifact") ?: payload, fallbackId = artifactId)
        val arr = payload.optJSONArray("versions") ?: JSONArray()
        val versions = buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                arr.optJSONObject(i)?.let { add(parseArtifactVersion(it, record.artifactId)) }
            }
        }
        return ArtifactDetail(artifact = record, versions = versions)
    }
}
