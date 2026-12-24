package si.goat.mobile.features.bots.work

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.bots.LiveGoatBotFullSupport
import si.goat.mobile.features.bots.chat.GoatBotWorkTask
import java.util.Locale

/**
 * The work list of one bot for Home and the background work count: the threads its chats started, with the state the
 * host's ledger has for them on top. Pushed bot_work_changed rows replace the list_bot_work answer, which can be older.
 * The last known list stays while the host is away. A computer behind a Hub has no ledger here, only the threads.
 */
internal class LiveBotWorkTasks {
    private data class Source(
        val rows: JSONArray?,
        val cards: List<BotWorkCard>,
        val environmentId: String,
        val hostName: String?,
        val locale: Locale,
    )

    @Volatile
    var tasks: List<GoatBotWorkTask> = emptyList()
        private set
    private var listedRows: JSONArray? = null
    private var parsed: Source? = null

    /** Forgets the ledger, for a bot whose computer this phone reaches only through another one. */
    @Synchronized
    fun forgetLedger() {
        listedRows = null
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
     * only when the rows or the threads they name changed. [chats] are the threads of the bot's own chats.
     */
    @Synchronized
    fun update(
        runtime: LiveGoatCoreClientRuntime,
        environmentId: String?,
        hostEnvironmentId: String?,
        botId: String,
        scopedThreadKey: String?,
        chats: Set<String>,
    ) {
        LiveBotWorkBridge.publish(runtime, environmentId, hostEnvironmentId, botId, scopedThreadKey)
        val botEnvironmentId = hostEnvironmentId ?: environmentId ?: return
        val pushed = hostEnvironmentId?.let { runtime.frames.botWorkByBotKey.value["$it::$botId"] }
        if (pushed != null) listedRows = null
        val rows = pushed ?: listedRows
        val named = rows.objects().mapNotNullTo(HashSet()) { it.optString("threadId").takeIf(String::isNotBlank) }
        val workspace = runtime.workspaceFlow.value
        val cards = botWorkCards(workspace.threads, runtime.frames.threadsListMetadata.value, botEnvironmentId, chats, named)
        // Nothing has been read yet, or the computer is away: the last known list stays.
        if (rows == null && cards.isEmpty() && (hostEnvironmentId == null || parsed == null)) {
            if (hostEnvironmentId == null && runtime.isConnected(botEnvironmentId)) tasks = emptyList()
            return
        }
        val source = Source(rows, cards, botEnvironmentId, workspace.hosts.firstOrNull { it.id == botEnvironmentId }?.name, Locale.getDefault())
        if (source == parsed) return
        val used = HashSet<BotWorkCard>()
        val list = JSONArray()
        rows.objects().forEach { row -> list.put(ledgerRow(row, source, used)) }
        cards.filter { it.startedByBot && it !in used }.sortedByDescending { it.updatedAtMs }.forEach { list.put(cardRow(it, source)) }
        tasks = LiveGoatBotFullSupport.parseWorkTasks(JSONObject().put("rows", list).toString(), botEnvironmentId)
        parsed = source
    }

    private fun ledgerRow(row: JSONObject, source: Source, used: MutableSet<BotWorkCard>): JSONObject {
        val copy = JSONObject(row.toString())
        // The list parser knows this state (BotWorkState::WaitingForYou) under another name.
        if (copy.optString("state") == "waiting_for_you") copy.put("state", "waiting_user")
        copy.optString("since").takeIf { it.isNotBlank() }?.let { copy.put("lastActivityLabel", stallTimeLabel(it, source.locale)) }
        val machine = copy.optString("machine").takeIf { it.isNotBlank() && it != source.hostName }
        // The ledger names the machine, not its id, so the thread is the one with this id on a machine of that name.
        val card = source.cards.filter { it.threadId == copy.optString("threadId") }.let { same ->
            if (machine == null) same.firstOrNull { it.environmentId == source.environmentId } ?: same.singleOrNull()
            else same.firstOrNull { it.machineName == machine } ?: same.singleOrNull { it.environmentId != source.environmentId }
        }
        // The host names its own machine on local rows. Only another machine is worth showing.
        if (machine == null || card?.environmentId == source.environmentId) copy.remove("machine")
        // Without a card the phone does not know which computer has the thread, so there is nothing to open.
        copy.remove("threadId")
        if (card == null) return copy
        used += card
        // The ledger says only that work ended. The thread knows that it failed.
        if (copy.optString("state") == "done" && card.state == "failed") copy.put("state", "failed")
        return copy.withThread(card)
    }

    private fun cardRow(card: BotWorkCard, source: Source): JSONObject = JSONObject()
        .put("workKey", "thread:${card.environmentId}:${card.threadId}")
        .put("title", card.title)
        .put("state", card.state)
        .put("lastActivityLabel", stallTimeLabel(LiveGoatCoreClientProjections.formatRfc3339Utc(card.updatedAtMs), source.locale))
        .apply { if (card.environmentId != source.environmentId && card.machineName.isNotBlank()) put("machine", card.machineName) }
        .withThread(card)

    private fun JSONObject.withThread(card: BotWorkCard): JSONObject {
        card.kind?.let { put("workKind", it) }
        val thread = JSONObject().put("environmentId", card.environmentId).put("threadId", card.threadId).put("title", card.title)
        return put("threads", JSONArray().put(thread))
    }

    private fun JSONArray?.objects(): List<JSONObject> =
        if (this == null) emptyList() else (0 until length()).mapNotNull(::optJSONObject)
}
