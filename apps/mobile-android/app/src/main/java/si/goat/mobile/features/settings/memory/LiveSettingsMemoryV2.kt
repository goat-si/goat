package si.goat.mobile.features.settings.memory

import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import org.json.JSONObject
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.settings.LiveSettingsSuiteService
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.SettingsMemoryItem
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.buildSnapshotImpl
import si.goat.mobile.features.settings.mapObjects

/**
 * Live strictly-1-hop RPC handlers for Settings > Memory V2 (`S4-02`, `phone_policy.rs:155-172,604-651`):
 * `memory_list_files`, `memory_read_file`, `memory_write_file` (with optimistic `baseRevision`),
 * `memory_search`, `memory_list_history_runs`, `memory_revert_run`, and flat top-level `update_settings`.
 *
 * Phone policy strictly rejects relayed `Memory* { machine: Some(_) }` and `UpdateSettings { machine: Some(_) }`
 * as `LocalUiOnly`, so every call checks for a direct attached socket on [environmentId] and never attaches `machine`.
 */
private suspend fun <T> LiveSettingsSuiteService.performDirectMemoryRpc(
    environmentId: String,
    method: String,
    params: JSONObject,
    onSuccess: suspend (String) -> M4CResult<T>,
): M4CResult<T> {
    val envId = environmentId.trim()
    val isRemotePeer = envId.isNotEmpty() && runtime.resolveRouteTarget(envId)?.remoteMachine != null
    if (envId.isEmpty() || isRemotePeer || runtime.resolveAttachedSocket(envId) == null) {
        return M4CResult.Failure(
            M4CServiceError.Offline("Memory management requires a direct connection to this computer."),
        )
    }
    return when (val res = runtime.performCanonicalRpc(envId, method, params, freshCid())) {
        is CoreValueResult.Failure -> res.toM4c()
        is CoreValueResult.Success -> onSuccess(res.value)
    }
}

internal suspend fun LiveSettingsSuiteService.loadMemoryFilesV2Impl(
    environmentId: String,
): M4CResult<SettingsSuiteSnapshot> = performDirectMemoryRpc(
    environmentId = environmentId,
    method = "memory_list_files",
    params = JSONObject().put("includeConflicts", true),
) { raw ->
    val root = runCatching { JSONObject(raw) }.getOrNull()
    val arr = root?.optJSONArray("memoryFiles") ?: root?.optJSONArray("files")
    if (arr != null) {
        cachedMemoryByEnv[environmentId] = arr.mapObjects { f ->
            val path = f.optString("path").ifBlank { return@mapObjects null }
            SettingsMemoryItem(
                id = path,
                text = f.optString("title").ifBlank { path },
                scope = f.optString("kind").ifBlank { "machine" },
                forgetPending = false,
                environmentId = environmentId,
                path = path,
                imported = f.optString("provenance").contains("import", ignoreCase = true),
                deviceId = environmentId,
            )
        }
    }
    memoryCache.putFacts(environmentId, loadMemoryFacts(environmentId))
    M4CResult.Success(buildSnapshotImpl())
}

/** The prompt, the external folders and the status. Each is optional, so a computer that lacks one still lists its files. */
private suspend fun LiveSettingsSuiteService.loadMemoryFacts(environmentId: String): SettingsMemoryFacts = coroutineScope {
    suspend fun ask(method: String): String? =
        (runtime.performCanonicalRpc(environmentId, method, JSONObject(), freshCid()) as? CoreValueResult.Success)?.value
    val prompt = async { ask("memory_effective_prompt")?.let(SettingsMemoryFactsParsers::promptSlots) }
    val sources = async { ask("memory_external_sources")?.let(SettingsMemoryFactsParsers::sources) }
    val statusSubId = runtime.resolveAttachedSocket(environmentId)?.let { socket ->
        memoryCache.ensureSubscribed(environmentId, socket.socketId) {
            runtime.subscribeOnHostWithId("ws:settings-memory:$environmentId", environmentId, "subscribe_memory", null)
        }
    }
    SettingsMemoryFacts(promptSlots = prompt.await(), sources = sources.await(), statusSubId = statusSubId)
}

internal suspend fun LiveSettingsSuiteService.readMemoryFileV2Impl(
    environmentId: String,
    path: String,
): M4CResult<SettingsMemoryV2FileDraft> {
    val cleanPath = path.trim()
    if (cleanPath.isEmpty()) return desktopOnlyFailure("Memory file path is required.")
    return performDirectMemoryRpc(environmentId, "memory_read_file", JSONObject().put("path", cleanPath).put("includeHistory", true)) { raw ->
        M4CResult.Success(SettingsMemoryV2Parsers.parseReadFile(environmentId, cleanPath, raw))
    }
}

internal suspend fun LiveSettingsSuiteService.writeMemoryFileV2Impl(
    environmentId: String,
    path: String,
    content: String,
    baseRevision: String?,
): M4CResult<Pair<SettingsSuiteSnapshot, SettingsMemoryV2FileDraft>> {
    val cleanPath = path.trim()
    if (cleanPath.isEmpty()) return desktopOnlyFailure("Memory file path is required.")
    val params = JSONObject().put("path", cleanPath).put("content", content).apply {
        baseRevision?.trim()?.takeIf { it.isNotEmpty() }?.let { put("baseRevision", it) }
    }
    return performDirectMemoryRpc(environmentId, "memory_write_file", params) { raw ->
        val root = runCatching { JSONObject(raw) }.getOrNull() ?: JSONObject()
        val newRev = root.optJSONObject("memoryEdit")?.optString("revision").orEmpty()
            .ifBlank { root.optJSONObject("value")?.optJSONObject("memoryEdit")?.optString("revision").orEmpty() }
            .ifBlank { root.optString("revision") }
            .ifBlank { baseRevision.orEmpty() }
            .ifBlank { null }
        val draft = SettingsMemoryV2FileDraft(
            environmentId = environmentId,
            path = cleanPath,
            content = content,
            originalContent = content,
            baseRevision = newRev,
        )
        val snap = when (val loaded = loadMemoryFilesV2Impl(environmentId)) {
            is M4CResult.Success -> loaded.value
            is M4CResult.Failure -> buildSnapshotImpl()
        }
        M4CResult.Success(snap to draft)
    }
}

internal suspend fun LiveSettingsSuiteService.searchMemoryV2Impl(
    environmentId: String,
    query: String,
): M4CResult<List<SettingsMemoryV2SearchHit>> {
    val clean = query.trim()
    if (clean.isEmpty()) return M4CResult.Success(emptyList())
    val params = JSONObject().put("query", clean).put("limit", 30)
    return performDirectMemoryRpc(environmentId, "memory_search", params) { raw ->
        M4CResult.Success(SettingsMemoryV2SearchResults(SettingsMemoryV2Parsers.parseSearchHits(raw), SettingsMemoryFactsParsers.searchIncomplete(raw)))
    }
}

internal suspend fun LiveSettingsSuiteService.loadMemoryHistoryRunsV2Impl(
    environmentId: String,
    filter: SettingsMemoryV2HistoryFilter,
): M4CResult<List<SettingsMemoryV2HistoryRun>> {
    val params = JSONObject().put("limit", 40).apply {
        filter.wireKind?.let { put("kind", it) }
    }
    return performDirectMemoryRpc(environmentId, "memory_list_history_runs", params) { raw ->
        M4CResult.Success(SettingsMemoryV2Parsers.parseHistoryRuns(raw))
    }
}

internal suspend fun LiveSettingsSuiteService.revertMemoryHistoryRunV2Impl(
    environmentId: String,
    runId: String,
): M4CResult<SettingsSuiteSnapshot> {
    val cleanRunId = runId.trim()
    if (cleanRunId.isEmpty()) return desktopOnlyFailure("History run ID is required.")
    return performDirectMemoryRpc(environmentId, "memory_revert_run", JSONObject().put("runId", cleanRunId)) {
        loadMemoryFilesV2Impl(environmentId)
    }
}

internal suspend fun LiveSettingsSuiteService.updateMemoryConfigV2Impl(
    environmentId: String,
    patch: SettingsMemoryV2ConfigPatch,
): M4CResult<SettingsSuiteSnapshot> {
    if (patch.isEmpty()) return M4CResult.Success(buildSnapshotImpl())
    val flatParams = patch.toFlatUpdateSettingsJson()
    return performDirectMemoryRpc(environmentId, "update_settings", flatParams) {
        memoryCache.recordConfirmedPatch(environmentId, runtime.frames.hostSettingsFor(environmentId), patch)
        M4CResult.Success(buildSnapshotImpl())
    }
}

/**
 * Direct-only `memory_read_file` + `memory_remove_file` (`S1-P1-15`): never attaches `machine`
 * and fails closed on relayed remote peers (`phone_policy.rs:155-177`).
 */
internal suspend fun LiveSettingsSuiteService.removeMemoryWithUndoV2Impl(
    environmentId: String,
    memoryId: String,
): M4CResult<Pair<SettingsSuiteSnapshot, MemoryRemovedBackup>> {
    val cleanId = memoryId.trim()
    if (cleanId.isEmpty()) return desktopOnlyFailure("Memory file path is required.")
    val envId = environmentId.trim()
    val isRemotePeer = envId.isNotEmpty() && runtime.resolveRouteTarget(envId)?.remoteMachine != null
    if (envId.isEmpty() || isRemotePeer || runtime.resolveAttachedSocket(envId) == null) {
        return M4CResult.Failure(
            M4CServiceError.Offline("Memory management requires a direct connection to this computer."),
        )
    }
    // Undo writes this text back, so a file that cannot be read is not removed.
    val removed = when (val read = readMemoryFileV2Impl(envId, cleanId)) {
        is M4CResult.Failure -> return read
        is M4CResult.Success -> read.value
    }
    val content = removed.content
    val params = JSONObject().put("path", cleanId).apply { removed.baseRevision?.let { put("baseRevision", it) } }
    return performDirectMemoryRpc(envId, "memory_remove_file", params) {
        cachedMemoryByEnv[envId] = cachedMemoryByEnv[envId].orEmpty().filterNot { it.id == cleanId || it.path == cleanId }
        val hostLabel = runtime.workspaceFlow.value.hosts.firstOrNull { it.id == envId }?.name ?: envId
        M4CResult.Success(buildSnapshotImpl() to MemoryRemovedBackup(cleanId, envId, cleanId, content, envId, hostLabel))
    }
}

/** Direct-only `memory_write_file` undo restore (`S1-P1-15`), refreshing the cached file list on success. */
internal suspend fun LiveSettingsSuiteService.undoRemoveMemoryV2Impl(
    environmentId: String,
    path: String,
    content: String,
): M4CResult<Pair<SettingsSuiteSnapshot, MemoryUndoResult>> {
    val cleanPath = path.trim()
    if (cleanPath.isEmpty()) return desktopOnlyFailure("Memory file path is required.")
    // An empty base revision tells the computer that the file must not exist yet. Without it, undo overwrote a newer file.
    val params = JSONObject().put("path", cleanPath).put("content", content).put("baseRevision", "")
    val envId = environmentId.trim()
    if (envId.isEmpty() || runtime.resolveRouteTarget(envId)?.remoteMachine != null || runtime.resolveAttachedSocket(envId) == null) {
        return M4CResult.Failure(M4CServiceError.Offline("Memory management requires a direct connection to this computer."))
    }
    val outcome = when (val result = runtime.performCanonicalRpc(envId, "memory_write_file", params, freshCid())) {
        is CoreValueResult.Success -> MemoryUndoResult.RESTORED
        is CoreValueResult.Failure ->
            if (result.errorCode == "conflict" || result.errorCode == "memory_conflict") MemoryUndoResult.CONFLICT else return result.toM4c()
    }
    val snapshot = (loadMemoryFilesV2Impl(envId) as? M4CResult.Success)?.value ?: buildSnapshotImpl()
    return M4CResult.Success(snapshot to outcome)
}

/** Direct-only `memory_forget` confirmation handler (`S1-P1-15`). */
internal suspend fun LiveSettingsSuiteService.forgetMemoryV2Impl(
    environmentId: String?,
    memoryId: String,
): M4CResult<SettingsSuiteSnapshot> = performDirectMemoryRpc(
    environmentId = environmentId.orEmpty(),
    method = "memory_forget",
    params = JSONObject().put("path", memoryId),
) {
    loadMemoryFilesV2Impl(environmentId.orEmpty())
}
