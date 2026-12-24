package si.goat.mobile.core.media

import java.util.concurrent.ConcurrentHashMap
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectFleetBoardUsageUniFfi
import si.goat.mobile.core.ffi.RustShellKvStore
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.artifacts.ARTIFACT_CACHE_TTL_MS
import si.goat.mobile.features.artifacts.ARTIFACT_LIST_MAX_PAGES
import si.goat.mobile.features.artifacts.ARTIFACT_LIST_PAGE
import si.goat.mobile.features.artifacts.ArtifactExportFormat
import si.goat.mobile.features.artifacts.ArtifactInvalidationEpochStore
import si.goat.mobile.features.artifacts.ArtifactInvalidationEvent
import si.goat.mobile.features.artifacts.ArtifactSavedToWorkspace
import si.goat.mobile.features.richcontent.markdown.KnownArtifacts

/**
 * Artifacts RPC, PAR-10 live subscription/invalidation, JSON decoding, and prefixed KV cache
 * delegate extracted from [LiveGoatRichContentHost].
 */
internal class LiveGoatRichContentArtifacts(
    private val host: LiveGoatRichContentHost,
) {
    private val cachesByEnv = ConcurrentHashMap<String, ArtifactKeyValueStore>()
    private val artifactSubRoutesById = ConcurrentHashMap<String, Pair<String, String>>()

    suspend fun openArtifactCache(environmentId: String): HostCallResult<ArtifactKeyValueStore> {
        val trimmed = environmentId.trim()
        if (trimmed.isEmpty()) return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED))
        val store = cachesByEnv.computeIfAbsent(trimmed) { env ->
            PrefixedArtifactKeyValueStore(
                environmentId = env,
                shellKvProvider = { DirectFleetBoardUsageUniFfi.createShellKvStore(host.runtime.bridge) },
                clockMs = host.runtime.clockMs,
                ttlMs = ARTIFACT_CACHE_TTL_MS,
            )
        }
        return HostCallResult.Success(store)
    }

    suspend fun listArtifacts(environmentId: String): HostCallResult<ArtifactListRead> {
        val envId = environmentId.trim()
        if (envId.isEmpty() || !host.runtime.isConnected(envId)) {
            return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED))
        }
        val listed = LinkedHashMap<String, ArtifactRecord>()
        var cursor: String? = null
        var complete = false
        for (page in 0 until ARTIFACT_LIST_MAX_PAGES) {
            val params = JSONObject().put("limit", ARTIFACT_LIST_PAGE).apply {
                if (!cursor.isNullOrBlank()) put("cursor", cursor)
            }
            val res = host.artifactRpc(envId, "artifact_list", params)
            if (res is HostCallResult.Failure) return res
            val container = (res as HostCallResult.Success).value.unwrapPayload("artifactList")
            val arr = container.optJSONArray("artifacts") ?: JSONArray()
            for (i in 0 until arr.length()) {
                arr.optJSONObject(i)?.let(::parseArtifactRecord)?.let { listed[it.artifactId] = it; KnownArtifacts.remember(it) }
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

    suspend fun getArtifact(environmentId: String, artifactId: String): HostCallResult<ArtifactDetail> =
        parseDetailResult(host.artifactRpc(environmentId, "artifact_get", JSONObject().put("artifactId", artifactId)))

    suspend fun readArtifactText(environmentId: String, artifactId: String, version: Int): HostCallResult<ArtifactText> {
        val params = JSONObject().put("artifactId", artifactId).apply { if (version > 0) put("version", version) }
        return when (val res = host.artifactRpc(environmentId, "artifact_read_text", params)) {
            is HostCallResult.Failure -> res
            is HostCallResult.Success -> {
                val container = res.value.unwrapPayload("artifactText")
                val artifact = container.optJSONObject("artifact")?.let(::parseArtifactRecord)
                val ver = container.optJSONObject("version")?.let(::parseArtifactVersion)
                val text = if (container.has("text") && !container.isNull("text")) container.optString("text", "") else null
                if (artifact == null || ver == null || text == null) HostCallResult.Failure(HostCallError(code = HostCallError.BAD_ANSWER))
                else HostCallResult.Success(ArtifactText(artifact, ver, text))
            }
        }
    }

    suspend fun setArtifactPinned(environmentId: String, artifactId: String, version: Int, pinned: Boolean): HostCallResult<ArtifactDetail> =
        parseDetailResult(
            host.artifactRpc(
                environmentId,
                "artifact_set_pinned",
                JSONObject().put("artifactId", artifactId).put("version", version).put("pinned", pinned),
            ),
        )

    suspend fun renameArtifact(environmentId: String, artifactId: String, title: String): HostCallResult<ArtifactDetail> =
        parseDetailResult(host.artifactRpc(environmentId, "artifact_rename", JSONObject().put("artifactId", artifactId).put("title", title)))

    suspend fun setArtifactStarred(environmentId: String, artifactId: String, starred: Boolean): HostCallResult<ArtifactDetail> =
        parseDetailResult(host.artifactRpc(environmentId, "artifact_set_starred", JSONObject().put("artifactId", artifactId).put("starred", starred)))

    suspend fun deleteArtifact(environmentId: String, artifactId: String, expectedVersion: Int): HostCallResult<ArtifactDeleted> =
        when (val res = host.artifactRpc(environmentId, "artifact_delete", JSONObject().put("artifactId", artifactId).put("expectedVersion", expectedVersion))) {
            is HostCallResult.Failure -> res
            is HostCallResult.Success -> {
                val container = res.value.unwrapPayload("artifactDeleted")
                val artifact = container.optJSONObject("artifact")?.let(::parseArtifactRecord)
                    ?: return HostCallResult.Failure(HostCallError(code = HostCallError.BAD_ANSWER))
                KnownArtifacts.forget(artifactId)
                HostCallResult.Success(ArtifactDeleted(artifact, container.optBoolean("replayed", false)))
            }
        }

    suspend fun restoreArtifactVersion(
        environmentId: String,
        artifactId: String,
        version: Int,
        expectedVersion: Int,
    ): HostCallResult<ArtifactWrite> {
        val params = JSONObject().put("artifactId", artifactId).put("version", version).put("expectedVersion", expectedVersion)
        return when (val res = host.artifactRpc(environmentId, "artifact_restore", params)) {
            is HostCallResult.Failure -> res
            is HostCallResult.Success -> parseWritePayload(res.value, recordEnvId = null)
        }
    }

    /** Subscribes to `subscribe_artifacts` directly on an attached host or via Hub + `machine` for relayed peers. */
    fun subscribeArtifacts(environmentId: String): String? {
        val envId = environmentId.trim().ifEmpty { return null }
        val (transportEnv, machineRef) = host.runtime.resolveTransportAndMachine(envId)
        if (transportEnv.isNullOrBlank() || host.runtime.resolveAttachedSocket(transportEnv) == null) return null
        val params = machineRef?.let { JSONObject().put("machine", it) }
        val subId = host.runtime.subscribeOnHostWithId("artifacts:$envId", transportEnv, "subscribe_artifacts", params)
            ?: return null
        artifactSubRoutesById[subId] = transportEnv to envId
        return subId
    }

    fun unsubscribeArtifacts(environmentId: String, subId: String) {
        val trimmedSub = subId.trim()
        if (trimmedSub.isEmpty()) return
        val transportEnv = artifactSubRoutesById.remove(trimmedSub)?.first
            ?: host.runtime.resolveTransportAndMachine(environmentId.trim()).first
            ?: environmentId.trim()
        host.runtime.unsubscribeOnHost(transportEnv, trimmedSub)
    }

    fun handleArtifactUpdatedFrame(environmentId: String, frame: JSONObject): ArtifactInvalidationEvent? {
        val subId = frame.optNonNullString("subId").trim()
        val logicalEnv = if (subId.isNotEmpty()) artifactSubRoutesById[subId]?.second ?: environmentId else environmentId
        return ArtifactInvalidationEpochStore.handleArtifactUpdatedFrame(logicalEnv, frame)
    }

    suspend fun createArtifact(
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
            return HostCallResult.Failure(HostCallError(code = "invalid_request", message = "Artifact title and valid kind are required."))
        }
        val params = JSONObject().put("title", cleanTitle).put("kind", cleanKind).put("text", text).apply {
            threadId?.trim()?.takeIf { it.isNotEmpty() }
                ?.let { HostScopedThreadId.parse(it).threadId.trim() }
                ?.takeIf { it.isNotEmpty() }
                ?.let { put("threadId", it) }
            projectId?.trim()?.takeIf { it.isNotEmpty() }?.let { put("projectId", it) }
        }
        return parseArtifactWriteResult(environmentId, directArtifactRpc(environmentId, "artifact_create", params))
    }

    suspend fun updateArtifact(
        environmentId: String,
        artifactId: String,
        expectedVersion: Int,
        text: String,
    ): HostCallResult<ArtifactWrite> {
        val cleanId = artifactId.trim()
        if (cleanId.isEmpty() || expectedVersion < 1) {
            return HostCallResult.Failure(HostCallError(code = "invalid_request", message = "Artifact id and expectedVersion >= 1 are required."))
        }
        val params = JSONObject().put("artifactId", cleanId).put("expectedVersion", expectedVersion).put("text", text)
        return parseArtifactWriteResult(environmentId, directArtifactRpc(environmentId, "artifact_update", params))
    }

    suspend fun promoteArtifact(
        environmentId: String,
        threadId: String,
        path: String,
        title: String?,
        kind: String?,
    ): HostCallResult<ArtifactWrite> {
        val cleanThread = HostScopedThreadId.parse(threadId.trim()).threadId.trim()
        val cleanPath = path.trim()
        val cleanKind = kind?.trim()?.takeIf { it.isNotEmpty() }
        if (cleanThread.isEmpty() || cleanPath.isEmpty()) {
            return HostCallResult.Failure(HostCallError(code = "invalid_request", message = "Thread id and path are required to promote an artifact."))
        }
        if (cleanKind != null && !ArtifactExportFormat.isCanonicalWireKind(cleanKind)) {
            return HostCallResult.Failure(HostCallError(code = "invalid_request", message = "Unsupported artifact kind '$cleanKind'."))
        }
        val params = JSONObject().put("threadId", cleanThread).put("path", cleanPath).apply {
            title?.trim()?.takeIf { it.isNotEmpty() }?.let { put("title", it) }
            cleanKind?.let { put("kind", it) }
        }
        return parseArtifactWriteResult(environmentId, directArtifactRpc(environmentId, "artifact_promote", params))
    }

    suspend fun saveArtifactToWorkspace(
        environmentId: String,
        artifactId: String,
        version: Int,
        threadId: String,
        path: String,
        overwrite: Boolean,
    ): HostCallResult<ArtifactSavedToWorkspace> {
        val cleanId = artifactId.trim()
        val cleanThread = HostScopedThreadId.parse(threadId.trim()).threadId.trim()
        val cleanPath = path.trim()
        if (cleanId.isEmpty() || version < 1 || cleanThread.isEmpty() || cleanPath.isEmpty()) {
            return HostCallResult.Failure(HostCallError(code = "invalid_request", message = "Artifact id, version, threadId, and path are required."))
        }
        val params = JSONObject()
            .put("artifactId", cleanId).put("version", version)
            .put("threadId", cleanThread).put("path", cleanPath).put("overwrite", overwrite)
        return when (val res = directArtifactRpc(environmentId, "artifact_save_to_workspace", params)) {
            is HostCallResult.Failure -> res
            is HostCallResult.Success -> {
                val c = res.value.unwrapPayload("artifactSaved")
                val bytes = (if (c.has("bytes") && !c.isNull("bytes")) c.optLong("bytes", 0L) else c.optLong("bytesWritten", 0L)).coerceAtLeast(0L)
                HostCallResult.Success(
                    ArtifactSavedToWorkspace(
                        artifactId = c.optNonNullString("artifactId").ifBlank { cleanId },
                        version = c.optInt("version", version).coerceAtLeast(1),
                        path = c.optNonNullString("path").ifBlank { cleanPath },
                        bytesWritten = bytes,
                    ),
                )
            }
        }
    }

    /** Routes artifact writes directly when attached, or via Hub transport + `machine` for relayed peers. */
    private suspend fun directArtifactRpc(environmentId: String, method: String, params: JSONObject): HostCallResult<JSONObject> =
        host.artifactRpc(environmentId, method, params)

    private fun parseDetailResult(res: HostCallResult<JSONObject>): HostCallResult<ArtifactDetail> = when (res) {
        is HostCallResult.Failure -> res
        is HostCallResult.Success -> parseArtifactDetail(res.value)?.let { KnownArtifacts.remember(it.artifact); HostCallResult.Success(it) }
            ?: HostCallResult.Failure(HostCallError(code = HostCallError.BAD_ANSWER))
    }

    private fun parseArtifactWriteResult(environmentId: String, res: HostCallResult<JSONObject>): HostCallResult<ArtifactWrite> =
        when (res) {
            is HostCallResult.Failure -> res
            is HostCallResult.Success -> parseWritePayload(res.value, recordEnvId = environmentId)
        }

    private fun parseWritePayload(root: JSONObject, recordEnvId: String?): HostCallResult<ArtifactWrite> {
        val container = root.unwrapPayload("artifactWrite")
        val artifact = container.optJSONObject("artifact")?.let(::parseArtifactRecord)
        val ver = container.optJSONObject("version")?.let(::parseArtifactVersion)
        if (artifact == null || ver == null) return HostCallResult.Failure(HostCallError(code = HostCallError.BAD_ANSWER))
        if (recordEnvId != null) {
            ArtifactInvalidationEpochStore.recordChange(recordEnvId, artifact, deleted = false, localWrite = true)
        }
        return HostCallResult.Success(ArtifactWrite(artifact, ver, container.optBoolean("replayed", false)))
    }

    private fun parseArtifactRecord(obj: JSONObject): ArtifactRecord? {
        val id = obj.optNonNullString("artifactId").trim()
        if (id.isEmpty()) return null
        val created = obj.optLong("createdAtMs", 0L)
        return ArtifactRecord(
            artifactId = id,
            title = obj.optNonNullString("title").ifBlank { id },
            kind = obj.optNonNullString("kind").ifBlank { "markdown" },
            latestVersion = obj.optInt("latestVersion", 1).coerceAtLeast(1),
            latestVersionId = obj.optNonNullString("latestVersionId").ifBlank { "v1" },
            updatedAtMs = obj.optLong("updatedAtMs", created),
            createdAtMs = created,
            starred = obj.optBoolean("starred", false),
            versionCount = if (obj.has("versionCount") && !obj.isNull("versionCount")) obj.optInt("versionCount") else null,
            pinnedCount = if (obj.has("pinnedCount") && !obj.isNull("pinnedCount")) obj.optInt("pinnedCount") else null,
        )
    }

    private fun parseArtifactVersion(obj: JSONObject): ArtifactVersionRecord? {
        val id = obj.optNonNullString("artifactId").trim()
        if (id.isEmpty()) return null
        val ver = obj.optInt("version", 1).coerceAtLeast(1)
        return ArtifactVersionRecord(
            artifactId = id,
            version = ver,
            versionId = obj.optNonNullString("versionId").ifBlank { "v$ver" },
            contentSha256 = obj.optNonNullString("contentSha256"),
            rawBytes = obj.optLong("rawBytes", 0L).coerceAtLeast(0L),
            pinned = obj.optBoolean("pinned", false),
            change = obj.optNonNullString("change").ifBlank { "created" },
            createdAtMs = obj.optLong("createdAtMs", 0L),
        )
    }

    private fun parseArtifactDetail(root: JSONObject): ArtifactDetail? {
        val container = root.unwrapPayload("artifactDetail")
        val artifact = container.optJSONObject("artifact")?.let(::parseArtifactRecord) ?: return null
        val verArr = container.optJSONArray("versions") ?: JSONArray()
        val versions = buildList(verArr.length()) {
            for (i in 0 until verArr.length()) verArr.optJSONObject(i)?.let(::parseArtifactVersion)?.let(::add)
        }
        return ArtifactDetail(artifact, versions)
    }
}

/**
 * Artifact offline KV cache backed by Rust `CacheShellHandle` (`shell-store.sqlite`, 7-day TTL)
 * with a clean TTL-bounded in-memory fallback when running in headless stub tests.
 *
 * Intentionally NEVER touches `SecureSecretStore` (`EncryptedSharedPreferences` / Android Keystore)
 * so multi-MB artifact blobs do not hammer Keystore crypto or SharedPreferences XML I/O.
 */
private class PrefixedArtifactKeyValueStore(
    environmentId: String,
    private val shellKvProvider: () -> RustShellKvStore?,
    private val clockMs: () -> Long,
    private val ttlMs: Long,
) : ArtifactKeyValueStore {
    private data class TimedEntry(val value: String, val expiresAtMs: Long)

    private val namespace = "artifacts.cache.v1.$environmentId"
    private val memory = ConcurrentHashMap<String, TimedEntry>()
    @Volatile private var cachedShellKv: RustShellKvStore? = null

    private fun resolveShellKv(): RustShellKvStore? {
        DirectFleetBoardUsageUniFfi.shellKvStoreFactoryOverride?.let { return shellKvProvider() }
        return cachedShellKv ?: shellKvProvider()?.also { cachedShellKv = it }
    }

    override fun read(key: String): String? {
        val now = clockMs()
        memory[key]?.let { entry ->
            if (ttlMs <= 0L || now < entry.expiresAtMs) return entry.value
            memory.remove(key, entry)
        }
        val (persisted, updatedAtMs) = resolveShellKv()?.getEntry(namespace, key, now) ?: return null
        val expiresAt = if (ttlMs > 0L) updatedAtMs + ttlMs else Long.MAX_VALUE
        if (ttlMs > 0L && now >= expiresAt) return null
        memory[key] = TimedEntry(persisted, expiresAt)
        return persisted
    }

    override fun write(key: String, value: String) {
        val now = clockMs()
        memory[key] = TimedEntry(value, now + ttlMs)
        resolveShellKv()?.set(namespace, key, value, ttlMs, now)
    }

    override fun remove(key: String) {
        memory.remove(key)
        resolveShellKv()?.delete(namespace, key)
    }

    @Synchronized
    override fun keys(prefix: String): List<String> {
        val now = clockMs()
        val liveMemoryKeys = memory.entries.mapNotNull { (k, entry) ->
            if (ttlMs > 0L && now >= entry.expiresAtMs) {
                memory.remove(k, entry)
                null
            } else if (k.startsWith(prefix)) {
                k
            } else {
                null
            }
        }
        val persistedKeys = resolveShellKv()?.prefixKeys(namespace, prefix, now).orEmpty()
        return (persistedKeys + liveMemoryKeys).distinct().sorted()
    }
}
