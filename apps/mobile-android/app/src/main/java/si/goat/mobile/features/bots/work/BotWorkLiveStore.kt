package si.goat.mobile.features.bots.work

import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.bots.LiveGoatBotFullSupport

/** The run a host watchdog notice names (Rust WorkStall, crates/goat2-contracts/src/log/run_events.rs). */
internal data class BotStallNotice(val threadId: String, val runId: String, val lastActivityAt: String)

/** Live work of one bot. Absent when its host is not directly connected, so no RPC goes to a remote hub. */
internal data class BotWorkLiveEntry(
    val hostEnvironmentId: String,
    /** The latest bot_work_changed rows; null until the first frame. */
    val rows: JSONArray?,
    val notices: Map<String, BotStallNotice>,
)

/**
 * Bot work published by [si.goat.mobile.features.bots.LiveGoatBotFullService] for the chat screen. The screen holds
 * the cutover wrapper of that service, so live rows travel through this store, as Git and PR frames do.
 */
internal object BotWorkLiveStore {
    private val _entries = MutableStateFlow<Map<String, BotWorkLiveEntry>>(emptyMap())
    val entries: StateFlow<Map<String, BotWorkLiveEntry>> = _entries.asStateFlow()

    private fun key(environmentId: String?, botId: String?): String = "${environmentId.orEmpty()}::${botId.orEmpty()}"

    fun current(environmentId: String?, botId: String?): BotWorkLiveEntry? = _entries.value[key(environmentId, botId)]

    fun observe(environmentId: String?, botId: String?): Flow<BotWorkLiveEntry?> {
        val key = key(environmentId, botId)
        return _entries.map { it[key] }.distinctUntilChanged()
    }

    fun publish(environmentId: String?, botId: String, entry: BotWorkLiveEntry?) {
        val key = key(environmentId, botId)
        _entries.update { current ->
            when {
                entry == null -> if (key in current) current - key else current
                current[key] == entry -> current
                else -> current + (key to entry)
            }
        }
    }
}

internal object LiveBotWorkBridge {
    /** The host answers list_bot_work with a botWork array (CommandValue.bot_work); the Home work list reads rows. */
    fun withRows(rawJson: String): String {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return rawJson
        val rows = root.optJSONArray("botWork") ?: root.optJSONObject("value")?.optJSONArray("botWork") ?: return rawJson
        return JSONObject().put("rows", rows).toString()
    }

    /** Publishes the bot's live rows and the stall notices of its open chat. Runs whenever the service builds a snapshot. */
    fun publish(
        runtime: LiveGoatCoreClientRuntime,
        environmentId: String?,
        hostEnvironmentId: String?,
        botId: String,
        scopedThreadKey: String?,
    ) {
        if (hostEnvironmentId == null) {
            BotWorkLiveStore.publish(environmentId, botId, null)
            return
        }
        val previous = BotWorkLiveStore.current(environmentId, botId)?.takeIf { it.hostEnvironmentId == hostEnvironmentId }
        val notices = LinkedHashMap(previous?.notices.orEmpty())
        // The feed is newest first. Read it oldest first, so the latest notice of a worker wins.
        for (item in scopedThreadKey?.let { runtime.threadFlows[it]?.value?.items }.orEmpty().asReversed()) {
            val stall = item.stallNotice ?: continue
            val runId = stall.runId?.takeIf { it.isNotBlank() } ?: continue
            val lastActivityAt = stall.lastActivityAt?.takeIf { it.isNotBlank() } ?: continue
            // Loading older history must not bring back a stretch that a newer notice replaced.
            val known = notices[stall.threadId]?.let { LiveGoatCoreClientProjections.parseRfc3339Ms(it.lastActivityAt) }
            val at = LiveGoatCoreClientProjections.parseRfc3339Ms(lastActivityAt)
            if (known != null && (at == null || at < known)) continue
            notices[stall.threadId] = BotStallNotice(stall.threadId, runId, lastActivityAt)
        }
        if (notices.isNotEmpty()) {
            // An archived worker's stall no longer needs a person (BotStallDock.tsx currentStalls).
            runtime.workspaceFlow.value.threads.forEach { thread ->
                if (thread.isArchived && thread.environmentId == hostEnvironmentId) {
                    notices.remove(LiveGoatBotFullSupport.stripRawThreadId(thread.id))
                }
            }
        }
        BotWorkLiveStore.publish(
            environmentId,
            botId,
            BotWorkLiveEntry(hostEnvironmentId, runtime.frames.botWorkByBotKey.value["$hostEnvironmentId::$botId"], notices),
        )
    }
}
