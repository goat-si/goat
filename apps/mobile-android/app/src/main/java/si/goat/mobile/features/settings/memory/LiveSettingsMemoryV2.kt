package si.goat.mobile.features.settings.memory

import org.json.JSONObject
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.settings.LiveSettingsSuiteService
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.buildSnapshotImpl

/**
 * Live RPC handlers for Settings > Memory V2 (`S4-02`):
 * `memory_read_file`, `memory_write_file` (with optimistic `baseRevision`),
 * `memory_search`, `memory_list_history_runs`, and `update_settings` (memory config).
 */
internal suspend fun LiveSettingsSuiteService.readMemoryFileV2Impl(
    environmentId: String,
    path: String,
): M4CResult<SettingsMemoryV2FileDraft> {
    val cleanPath = path.trim()
    if (cleanPath.isEmpty()) return desktopOnlyFailure("Memory file path is required.")
    return rpcOrFail(environmentId, "memory_read_file", JSONObject().put("path", cleanPath)) { raw ->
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
    return rpcOrFail(environmentId, "memory_write_file", params) { raw ->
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
        val snap = when (val loaded = loadSnapshot()) {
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
    return rpcOrFail(environmentId, "memory_search", params) { raw ->
        M4CResult.Success(SettingsMemoryV2Parsers.parseSearchHits(raw))
    }
}

internal suspend fun LiveSettingsSuiteService.loadMemoryHistoryRunsV2Impl(
    environmentId: String,
    filter: SettingsMemoryV2HistoryFilter,
): M4CResult<List<SettingsMemoryV2HistoryRun>> {
    val params = JSONObject().put("limit", 40).apply {
        filter.wireKind?.let { put("kind", it) }
    }
    return rpcOrFail(environmentId, "memory_list_history_runs", params) { raw ->
        M4CResult.Success(SettingsMemoryV2Parsers.parseHistoryRuns(raw))
    }
}

internal suspend fun LiveSettingsSuiteService.updateMemoryConfigV2Impl(
    environmentId: String,
    config: SettingsMemoryV2Config,
): M4CResult<SettingsSuiteSnapshot> {
    val memoryPatch = JSONObject()
        .put("enabled", config.memoryEnabled)
        .put("episodicRetention", config.retention.wire)
        .put("dreamEnabled", config.dreamEnabled)
        .put("dreamRequireL1Approval", config.dreamRequireL1Approval)
    return when (val res = performScopedRpc(environmentId, "update_settings", JSONObject().put("memory", memoryPatch))) {
        is CoreValueResult.Failure -> res.toM4c()
        is CoreValueResult.Success -> loadSnapshot()
    }
}
