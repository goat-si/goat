package si.goat.mobile.features.bots

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.threads.ThreadListStatus
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.features.bots.chat.GoatBotOnScreenRoute
import si.goat.mobile.features.bots.face.ThreadFaceFacts

/**
 * The rows, sections and pins of the Bots tab from the shared core (goat2-client-core bot_session). The bots and cards go in as this phone
 * holds them, because a live event reaches them before the computer's next card does.
 */
internal object BotRosterCore {
    /** What a bot is doing, from its session and its open chats. */
    data class Row(
        val botId: String, val waiting: Boolean, val working: Boolean, val ownedAsks: Int, val unreadCount: Int, val sessionArchived: Boolean,
        val startedAtMs: Long?, val latestAnswer: String?,
    )

    /** One row for each bot, in the order every client shows them: the main bot, then by name. */
    fun rows(environmentId: String, profiles: Collection<LiveBotProfile>, cards: List<ThreadSummary>, onScreen: GoatBotOnScreenRoute?): List<Row> {
        val request = JSONObject().put("scopeKey", environmentId)
        onScreen?.let { request.put("onScreen", JSONObject().put("environmentId", it.environmentId).put("threadId", it.threadId)) }
        val view = withStore(environmentId, profiles.map(::botJson), cards.map(::cardJson)) { JSONObject(it.projectRosterView(request.toString(), 0L).payloadJson) }
        val entries = view.getJSONObject("roster").getJSONArray("entries")
        return List(entries.length()) { index ->
            val entry = entries.getJSONObject(index)
            Row(
                botId = entry.getString("botId"), waiting = entry.getBoolean("waiting"), working = entry.getBoolean("working"), ownedAsks = entry.getInt("ownedAsks"),
                unreadCount = entry.getInt("unreadCount"), sessionArchived = entry.getBoolean("sessionArchived"),
                startedAtMs = if (entry.isNull("startedAtMs")) null else entry.getLong("startedAtMs"), latestAnswer = entry.string("latestAnswer"),
            )
        }
    }

    fun sections(entries: List<BotRosterEntry>, pinnedIds: List<String>?, showAll: Boolean): RosterSections {
        val request = layoutRequest(entries, pinnedIds).put("showAll", showAll)
        val sections = withStore(LAYOUT, entries.map(::botJson)) { JSONObject(it.projectRosterView(request.toString(), 0L).payloadJson) }.getJSONObject("sections")
        val byId = entries.associateBy { it.id }
        fun bots(key: String) = sections.strings(key).mapNotNull(byId::get)
        return RosterSections(
            defaultPinnedIds = sections.strings("defaultPinnedKeys"), pinned = bots("pinnedKeys"), unpinned = bots("unpinnedKeys"),
            visibleUnpinned = bots("visibleUnpinnedKeys"), hiddenCount = sections.getInt("foldedUnpinnedCount"), canPinMore = sections.getBoolean("canPinMore"),
            collapsible = sections.getBoolean("collapsible"), hidden = bots("hiddenKeys"),
        )
    }

    /** The pins to save after [botId] is pinned or unpinned, or null when nothing changes. */
    fun changePin(entries: List<BotRosterEntry>, pinnedIds: List<String>?, botId: String, pinned: Boolean): List<String>? {
        val request = layoutRequest(entries, pinnedIds).toString()
        val change = withStore(LAYOUT, entries.map(::botJson)) { JSONObject(it.changeRosterPin(request, botId, pinned, 0L).payloadJson) }
        return if (change.getBoolean("changed")) change.strings("pinnedKeys") else null
    }

    private fun layoutRequest(entries: List<BotRosterEntry>, pinnedIds: List<String>?) = JSONObject().put("scopeKey", LAYOUT)
        .put("pinnedKeys", pinnedIds?.let { JSONArray(it) }).put("hiddenKeys", JSONArray(entries.filter { it.hidden }.map { it.id }))

    private fun <T> withStore(environmentId: String, bots: List<JSONObject>, cards: List<JSONObject> = emptyList(), read: (RustWave2BotSessionAdapter) -> T): T =
        RustWave2BotSessionAdapter.create().use { store ->
            store.setHostStateJson(JSONObject().put("environmentId", environmentId).put("isOnline", true).toString())
            store.ingestHostFrameJson(environmentId, JSONObject().put("type", "bot_roster").put("bots", JSONArray(bots)).toString(), 0L)
            if (cards.isNotEmpty()) store.ingestHostFrameJson(environmentId, JSONObject().put("type", "cards_changed").put("cards", JSONArray(cards)).toString(), 0L)
            read(store)
        }

    private fun botJson(bot: BotRosterEntry) = JSONObject().put("botId", bot.id).put("name", bot.name.ifBlank { bot.id }).put("role", if (bot.isMain) "main" else "member")

    private fun botJson(profile: LiveBotProfile) = botJson(profile.entry).put("sessionThreadId", profile.session)
        .put("chatTabs", JSONArray(profile.chatTabs.map { JSONObject().put("threadId", it.threadId).put("closedAt", it.closedAt) }))

    private fun cardJson(card: ThreadSummary): JSONObject {
        // A chat whose workspace could not be made waits in the queue and does no work.
        val failed = card.face?.status == ThreadFaceFacts.FAILED && card.activeRunStartedAtMs == null
        return JSONObject().put("threadId", card.id.substringAfterLast("::")).put("botId", card.botId.orEmpty()).put("isArchived", card.isArchived)
            .put("isRunning", card.isRunning && !failed).put("needsAttention", card.needsAttention).put("openAsks", card.unreadCount)
            .put("activeRunStartedAtMs", card.activeRunStartedAtMs).put("lastMessagePreview", card.lastMessagePreview)
            .apply { if (card.needsAttention && card.threadStatus == ThreadListStatus.LIMITED) put("needsYou", JSONObject().put("kind", "usage_limit")) }
    }

    private fun JSONObject.strings(key: String): List<String> = getJSONArray(key).let { all -> List(all.length(), all::getString) }

    /** The layout reads one roster at a time, so its computer needs no name. */
    private const val LAYOUT = "roster"
}
