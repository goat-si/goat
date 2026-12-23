package si.goat.mobile.features.settings

import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.settings.scheduledtasks.describeScheduledTaskSchedule

/**
 * Asks for every section of Settings at the same time. One RPC waits up to 15 seconds, so asking in turn kept a silent
 * computer's Settings on "Loading" for over a minute. Decisions are not asked for: they arrive with the inbox feed.
 */
internal suspend fun LiveSettingsSuiteService.loadSectionsImpl(envId: String?) = coroutineScope {
    val settled = MutableStateFlow(emptySet<SettingsHostSection>())
    fun settle(sections: Set<SettingsHostSection>) {
        settled.update { it + sections }
        if (partialSnapshots.subscriptionCount.value > 0) partialSnapshots.tryEmit(SettingsPartialSnapshot(buildSnapshotImpl(), settled.value))
    }
    fun section(section: SettingsHostSection, load: suspend () -> Unit): Job = launch {
        load()
        settle(setOf(section))
    }
    section(SettingsHostSection.STORAGE) { cacheSizes = measureCachesImpl() }
    if (envId == null || !runtime.isConnected(envId)) {
        settle(SettingsHostSection.entries.toSet() - SettingsHostSection.STORAGE)
        return@coroutineScope
    }
    val hostSettings = section(SettingsHostSection.HOST_SETTINGS) {
        if (runtime.frames.hostSettingsFor(envId) == null) ensureLiveHostSettings(envId, timeoutMs = 250L)
    }
    section(SettingsHostSection.SCHEDULED_TASKS) { refreshScheduledTasksImpl(envId) }
    section(SettingsHostSection.MEMORY) { if (runtime.isDirectlyConnected(envId)) refreshMemoryFilesImpl(envId) }
    section(SettingsHostSection.CHANNELS) { refreshChannelsImpl() }
    section(SettingsHostSection.BOTS) { hydrateBotsFromHostImpl(envId) }
    section(SettingsHostSection.ACCOUNT) { refreshAccountAndWebSessions(envId) }
    launch {
        // Only the setup checklist shows this, so a slow answer holds up neither a page nor the switch that was just
        // flipped. It is kept when it comes later. A computer answers for itself alone.
        val now = runtime.clockMs()
        val asked = computerUseAskedAtByEnv[envId]
        if (!runtime.isDirectlyConnected(envId) || (asked != null && now - asked < COMPUTER_USE_FRESH_MS)) return@launch
        computerUseAskedAtByEnv[envId] = now
        val answer = runtime.scope.async { refreshComputerUseImpl(envId) }
        if (withTimeoutOrNull(COMPUTER_USE_WAIT_MS) { answer.await() } == true) settle(emptySet())
    }
    section(SettingsHostSection.CONNECTORS) {
        // Without a connector list the computer's settings name its MCP servers.
        hostSettings.join()
        refreshConnectorsImpl(envId)
    }
}

private suspend fun LiveSettingsSuiteService.refreshScheduledTasksImpl(envId: String) {
    val answer = performScopedRpc(envId, "list_scheduled_tasks", JSONObject()) as? CoreValueResult.Success ?: return
    val root = runCatching { JSONObject(answer.value) }.getOrNull()
    cachedTasksByEnv[envId] = (root?.optJSONArray("scheduledTasks") ?: root?.optJSONArray("tasks")).mapObjects { t ->
        if (LiveSettingsSuiteParsers.isAppEventSchedule(t)) return@mapObjects null
        val parsed = LiveSettingsSuiteParsers.parseScheduledTaskRecord(envId, t)
        SettingsScheduledTask(
            parsed.id, parsed.title.ifBlank { parsed.prompt.take(40) },
            t.optString("scheduleLabel").ifBlank { describeScheduledTaskSchedule(parsed.schedule) }, parsed.enabled,
        )
    }
}

private suspend fun LiveSettingsSuiteService.refreshMemoryFilesImpl(envId: String) {
    val answer = runtime.performCanonicalRpc(envId, "memory_list_files", JSONObject(), freshCid()) as? CoreValueResult.Success ?: return
    val root = runCatching { JSONObject(answer.value) }.getOrNull()
    val files = root?.optJSONArray("memoryFiles") ?: root?.optJSONArray("files") ?: return
    cachedMemoryByEnv[envId] = files.mapObjects { f ->
        val path = f.optString("path").ifBlank { return@mapObjects null }
        SettingsMemoryItem(path, f.optString("title").ifBlank { path }, f.optString("kind").ifBlank { "machine" }, false, envId, path, f.optString("provenance").contains("import", ignoreCase = true), envId)
    }
}

/** What the setup checklist needs to know about Computer Use on one computer. */
internal data class ComputerUseSignal(val platform: String?, val ready: Boolean)

private const val COMPUTER_USE_WAIT_MS = 1_500L
private const val COMPUTER_USE_FRESH_MS = 30_000L

private suspend fun LiveSettingsSuiteService.refreshComputerUseImpl(envId: String): Boolean {
    val answer = performScopedRpc(envId, "computer_use_permissions", JSONObject()) as? CoreValueResult.Success ?: return false
    val root = runCatching { JSONObject(answer.value) }.getOrNull() ?: return false
    val status = (root.optJSONObject("value") ?: root).optJSONObject("computerUsePermissions") ?: return false
    computerUseByEnv[envId] = ComputerUseSignal(
        platform = status.optNullableString("platform"),
        ready = status.optBoolean("enabled", true) && status.optString("state") == "ready",
    )
    return true
}
