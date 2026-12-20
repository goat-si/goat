package si.goat.mobile.core

import android.util.Base64
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.cutover.SecureSecretStore
import si.goat.mobile.features.artifacts.ARTIFACT_LIST_MAX_PAGES
import si.goat.mobile.features.artifacts.ARTIFACT_LIST_PAGE
import si.goat.mobile.features.threadboard.decodeRemoteMachineThreadId
import java.util.Locale
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/**
 * Live `GoatRichContentHost` implementation for [LiveGoatCoreClient]:
 * - Live Artifacts RPCs (`artifact_list`, `artifact_get`, `artifact_read_text`,
 *   `artifact_set_pinned`, `artifact_rename`, `artifact_set_starred`, `artifact_delete`, `artifact_restore`)
 * - Sent attachment binary fetch (`create_asset_url` + Pen HTTP binary download)
 * - Inline Markdown workspace media fetch (`workspace_asset_url` / `create_asset_url` + Pen HTTP binary download)
 * - Cross-machine `heldThreadRefs()` across all paired and fleet machines.
 */
internal class LiveGoatRichContentHost(
    private val runtime: LiveGoatCoreClientRuntime,
    private val workspaceFlow: StateFlow<WorkspaceSnapshot>,
    private val threadFlows: ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>,
    private val penHttp: LivePenHttp,
    private val secretStore: SecureSecretStore?,
) : GoatRichContentHost {

    private val linkFlows = ConcurrentHashMap<String, StateFlow<EnvironmentLinkPhase>>()
    private val awaitingFlows = ConcurrentHashMap<String, StateFlow<Boolean>>()
    private val cachesByEnv = ConcurrentHashMap<String, ArtifactKeyValueStore>()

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
            val container = root.optJSONObject("artifactList") ?: root.optJSONObject("value")?.optJSONObject("artifactList") ?: root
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

    override suspend fun loadTurnArtifacts(
        environmentId: String,
        threadId: String,
    ): HostCallResult<Map<String, List<TurnArtifactTarget>>> {
        val scopedKey = HostScopedThreadId.format(environmentId, HostScopedThreadId.parse(threadId).threadId)
        val items = threadFlows[scopedKey]?.value?.items.orEmpty()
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
        val (transportEnv, rawThreadId, remoteMachine) = resolveMediaRoute(environmentId, threadId)
            ?: return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED))
        if (rawThreadId.isBlank()) {
            return HostCallResult.Failure(HostCallError(code = "not_found", message = "Missing thread context for attachment."))
        }
        val params = JSONObject().apply {
            put("threadId", rawThreadId)
            put("attachmentId", cleanAttachmentId)
            remoteMachine?.let { (nodeId, name) ->
                put("machine", JSONObject().put("nodeId", nodeId).put("name", name))
            }
        }
        val minted = artifactRpc(transportEnv, "create_asset_url", params)
        if (minted is HostCallResult.Failure) return minted
        val relativeUrl = extractRelativeAssetUrl((minted as HostCallResult.Success).value)
            ?: return HostCallResult.Failure(HostCallError(code = HostCallError.BAD_ANSWER))
        return downloadAssetPayload(
            transportEnv = transportEnv,
            relativeUrl = relativeUrl,
            fallbackName = cleanAttachmentId,
            fallbackMime = inferMimeFromName(relativeUrl),
        )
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

        val (transportEnv, rawThreadId, remoteMachine) = resolveMediaRoute(environmentId, threadId)
            ?: return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED))

        // Direct host-minted asset path (e.g. `/api/assets/...` or `/api/bots/avatars/...`).
        if (LivePenHttp.isAllowedAssetPath(trimmed)) {
            return downloadAssetPayload(
                transportEnv = transportEnv,
                relativeUrl = trimmed,
                fallbackName = trimmed.substringAfterLast('/').ifBlank { "image.png" },
                fallbackMime = inferMimeFromName(trimmed),
            )
        }

        val normalizedSource = trimmed.removePrefix("file://")
        val scopedKey = if (rawThreadId.isNotBlank()) HostScopedThreadId.format(environmentId, rawThreadId) else ""
        val summary = workspaceFlow.value.threads.firstOrNull {
            it.id == scopedKey || (rawThreadId.isNotBlank() && HostScopedThreadId.parse(it.id, it.environmentId).threadId == rawThreadId)
        }
        val threadCwd = summary?.threadCwd?.takeIf { it.isNotBlank() }
            ?: summary?.workspaceRoot?.takeIf { it.isNotBlank() }
            ?: "/"
        val relativePath = computeWorkspaceAssetPath(normalizedSource, threadCwd)
        val params = JSONObject().apply {
            put("cwd", threadCwd)
            put("relativePath", relativePath)
            if (rawThreadId.isNotBlank()) put("threadId", rawThreadId)
            remoteMachine?.let { (nodeId, name) ->
                put("machine", JSONObject().put("nodeId", nodeId).put("name", name))
            }
        }
        val minted = artifactRpc(transportEnv, "workspace_asset_url", params)
        if (minted is HostCallResult.Failure) return minted
        val relativeUrl = extractRelativeAssetUrl((minted as HostCallResult.Success).value)
            ?: return HostCallResult.Failure(HostCallError(code = HostCallError.BAD_ANSWER))
        val fileName = normalizedSource.substringAfterLast('/').substringBefore('?').ifBlank { "image.png" }
        return downloadAssetPayload(
            transportEnv = transportEnv,
            relativeUrl = relativeUrl,
            fallbackName = fileName,
            fallbackMime = inferMimeFromName(fileName),
        )
    }

    override fun heldThreadRefs(): List<HeldThreadRef> {
        val seen = LinkedHashSet<HeldThreadRef>()
        for (summary in workspaceFlow.value.threads) {
            val parsed = HostScopedThreadId.parse(summary.id, summary.environmentId)
            val env = summary.environmentId.ifBlank { parsed.environmentId }
            val tid = parsed.threadId
            if (env.isNotBlank() && tid.isNotBlank()) {
                seen.add(HeldThreadRef(environmentId = env, threadId = tid))
            }
        }
        for (scopedKey in threadFlows.keys) {
            val parsed = HostScopedThreadId.parse(scopedKey)
            if (parsed.environmentId.isNotBlank() && parsed.threadId.isNotBlank()) {
                seen.add(HeldThreadRef(environmentId = parsed.environmentId, threadId = parsed.threadId))
            }
        }
        return seen.toList()
    }

    override fun observeAwaitingUser(environmentId: String, threadId: String): StateFlow<Boolean> {
        val scopedKey = HostScopedThreadId.format(environmentId, HostScopedThreadId.parse(threadId).threadId)
        return awaitingFlows.computeIfAbsent(scopedKey) { key ->
            val flow = threadFlows[key] ?: return@computeIfAbsent MutableStateFlow(false)
            flow.map { snap -> snap != null && (snap.openApprovals().isNotEmpty() || snap.openQuestions().isNotEmpty()) }
                .stateIn(runtime.scope, SharingStarted.Eagerly, false)
        }
    }

    private data class MediaRoute(
        val transportEnvironmentId: String,
        val rawThreadId: String,
        val remoteMachine: Pair<String, String>?,
    )

    private fun resolveMediaRoute(environmentId: String, threadId: String?): MediaRoute? {
        val parsedThread = threadId?.takeIf { it.isNotBlank() }?.let { HostScopedThreadId.parse(it, environmentId) }
        val decodedRemote = parsedThread?.threadId?.let(::decodeRemoteMachineThreadId)
        val rawThreadId = decodedRemote?.threadId ?: parsedThread?.threadId.orEmpty()
        val targetEnv = decodedRemote?.nodeId
            ?: parsedThread?.environmentId?.takeIf { it.isNotBlank() }
            ?: environmentId.trim()
        val route = runtime.resolveRouteTarget(targetEnv) ?: return null
        val transportEnv = route.transportEnvironmentId
        if (runtime.resolveAttachedSocket(transportEnv) == null) return null
        val remoteMachine = route.remoteMachine ?: decodedRemote?.let { it.nodeId to it.nodeId }
        return MediaRoute(transportEnv, rawThreadId, remoteMachine)
    }

    private suspend fun downloadAssetPayload(
        transportEnv: String,
        relativeUrl: String,
        fallbackName: String,
        fallbackMime: String,
    ): HostCallResult<HostMediaPayload> = try {
        val (bytes, headerMime) = penHttp.fetchAsset(transportEnv, relativeUrl)
        val mime = headerMime?.substringBefore(';')?.trim()?.takeIf { it.isNotEmpty() } ?: fallbackMime
        HostCallResult.Success(HostMediaPayload(name = fallbackName, mimeType = mime, bytes = bytes, sourceUrl = relativeUrl))
    } catch (cancelled: kotlinx.coroutines.CancellationException) {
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
        if (envId.isEmpty() || runtime.resolveAttachedSocket(envId) == null) {
            return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED))
        }
        return when (val res = runtime.performCanonicalRpc(envId, method, params, UUID.randomUUID().toString())) {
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
        return asset.optNonNullString("relativeUrl").trim().takeIf { it.isNotEmpty() }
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

    private fun inferMimeFromName(name: String): String = when (name.substringBefore('?').substringAfterLast('.', "").lowercase(Locale.US)) {
        "jpg", "jpeg" -> "image/jpeg"
        "gif" -> "image/gif"
        "webp" -> "image/webp"
        "svg" -> "image/svg+xml"
        "heic" -> "image/heic"
        "heif" -> "image/heif"
        "pdf" -> "application/pdf"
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
