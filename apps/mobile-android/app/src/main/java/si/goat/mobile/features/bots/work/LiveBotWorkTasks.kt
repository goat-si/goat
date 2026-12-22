package si.goat.mobile.features.bots.work

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.bots.LiveGoatBotFullSupport
import si.goat.mobile.features.bots.chat.GoatBotWorkTask
import java.util.Locale

/**
 * The work list of one bot for Home and the background work count. Pushed bot_work_changed rows replace the
 * list_bot_work answer, which can be older. The last known list stays while the host is away.
 */
internal class LiveBotWorkTasks {
    private data class Source(val rows: JSONArray, val localThreadIds: Set<String>, val hostName: String?, val locale: Locale)

    @Volatile
    var tasks: List<GoatBotWorkTask> = emptyList()
        private set
    private var listedRows: JSONArray? = null
    private var parsed: Source? = null

    @Synchronized
    fun clear() {
        tasks = emptyList()
        listedRows = null
        parsed = null
    }

    /** Takes a list_bot_work answer. The host sends a botWork array (CommandValue.bot_work). */
    @Synchronized
    fun listed(rawJson: String, hostEnvironmentId: String?) {
        val root = runCatching { JSONObject(rawJson) }.getOrNull()
        listedRows = root?.optJSONArray("botWork") ?: root?.optJSONObject("value")?.optJSONArray("botWork")
        if (listedRows == null) {
            tasks = LiveGoatBotFullSupport.parseWorkTasks(rawJson, hostEnvironmentId)
            parsed = null
        }
    }

    /**
     * Refreshes the list and publishes the bot's live work to the chat screen. Runs for every snapshot, so it parses
     * only when the rows or the threads they name changed.
     */
    @Synchronized
    fun update(
        runtime: LiveGoatCoreClientRuntime,
        environmentId: String?,
        hostEnvironmentId: String?,
        botId: String,
        scopedThreadKey: String?,
    ) {
        LiveBotWorkBridge.publish(runtime, environmentId, hostEnvironmentId, botId, scopedThreadKey)
        if (hostEnvironmentId == null) return
        val pushed = runtime.frames.botWorkByBotKey.value["$hostEnvironmentId::$botId"]
        if (pushed != null) listedRows = null
        val rows = pushed ?: listedRows ?: return
        val named = (0 until rows.length()).mapNotNullTo(HashSet()) { rows.optJSONObject(it)?.optString("threadId")?.takeIf(String::isNotBlank) }
        val workspace = runtime.workspaceFlow.value
        val local = if (named.isEmpty()) {
            emptySet()
        } else {
            workspace.threads.filter { it.environmentId == hostEnvironmentId }
                .mapNotNullTo(HashSet()) { LiveGoatBotFullSupport.stripRawThreadId(it.id).takeIf(named::contains) }
        }
        val source = Source(rows, local, workspace.hosts.firstOrNull { it.id == hostEnvironmentId }?.name, Locale.getDefault())
        if (source == parsed) return
        val normalized = JSONArray()
        for (i in 0 until rows.length()) rows.optJSONObject(i)?.let { normalized.put(normalize(it, source)) }
        tasks = LiveGoatBotFullSupport.parseWorkTasks(JSONObject().put("rows", normalized).toString(), hostEnvironmentId)
        parsed = source
    }

    private fun normalize(row: JSONObject, source: Source): JSONObject {
        val copy = JSONObject(row.toString())
        // The list parser knows this state (BotWorkState::WaitingForYou) under another name.
        if (copy.optString("state") == "waiting_for_you") copy.put("state", "waiting_user")
        copy.optString("since").takeIf { it.isNotBlank() }?.let { copy.put("lastActivityLabel", stallTimeLabel(it, source.locale)) }
        val threadId = copy.optString("threadId")
        val isLocal = threadId in source.localThreadIds
        // The host names its own machine on local rows. Only another machine is worth showing.
        if (isLocal || copy.optString("machine") == source.hostName) copy.remove("machine")
        // A worker on another machine cannot be opened through the bot's host.
        if (threadId.isNotEmpty() && !isLocal) copy.remove("threadId")
        return copy
    }
}
