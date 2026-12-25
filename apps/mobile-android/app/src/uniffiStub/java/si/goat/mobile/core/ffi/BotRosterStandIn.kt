package si.goat.mobile.core.ffi

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.bots.string

/** The phone roster of one computer, as goat2-client-core bot_session/{store,roster_view,roster_layout}.rs project it. */
internal class BotRosterStandIn {
    private var bots = emptyList<JSONObject>()
    private var cards = emptyMap<String, JSONObject>()

    fun ingest(type: String, frame: JSONObject) {
        when (type) {
            "bot_roster" -> bots = frame.optJSONArray("bots").objects()
            "cards_changed" -> cards = cards + frame.optJSONArray("cards").objects().associateBy { it.optString("threadId").substringAfterLast("::") }
        }
    }

    private fun JSONArray?.objects() = if (this == null) emptyList() else (0 until length()).mapNotNull(::optJSONObject)
    private fun JSONObject.strings(key: String) = optJSONArray(key)?.let { all -> (0 until all.length()).map(all::getString) }
    private val JSONObject.isMain get() = optString("role") == "main"
    private val JSONObject.key get() = getString("botId")

    private fun sorted() = bots.filter { it.string("name") != null }.sortedWith(compareByDescending<JSONObject> { it.isMain }.thenBy { it.getString("name").lowercase() }.thenBy { it.key })

    private fun openChats(bot: JSONObject) =
        (listOf(bot.optString("sessionThreadId")) + bot.optJSONArray("chatTabs").objects().filter { it.string("closedAt") == null }.map { it.getString("threadId") })
            .distinct().mapNotNull(cards::get).filterNot { it.optBoolean("isArchived") }

    /** Else when the bot was made. An empty tab does not count. */
    private fun lastActivity(bot: JSONObject): Long? {
        val session = cards[bot.optString("sessionThreadId")]?.takeUnless { it.optBoolean("isArchived") }
        return openChats(bot).filter { it.has("lastActivityAtMs") }.maxOfOrNull { it.getLong("lastActivityAtMs") }
            ?: session?.takeIf { it.has("createdAtMs") }?.getLong("createdAtMs")
    }

    private fun entry(bot: JSONObject, onScreen: JSONObject?): JSONObject {
        val session = bot.optString("sessionThreadId")
        val open = openChats(bot)
        fun asks(card: JSONObject) = card.optBoolean("needsAttention") || card.has("needsYou")
        fun works(card: JSONObject) = card.optBoolean("isRunning") || card.optString("status") == "queued"
        val owned = cards.count { (id, card) ->
            id != session && card.string("botId") == bot.key && !card.optBoolean("isArchived") && asks(card) && card.optJSONObject("needsYou")?.string("kind") != "usage_limit"
        }
        val waiting = owned > 0 || open.any(::asks)
        val card = cards[session]
        fun started(card: JSONObject) = if (card.has("activeRunStartedAtMs")) card.getLong("activeRunStartedAtMs") else null
        return JSONObject().put("key", bot.key).put("botId", bot.key).put("waiting", waiting).put("working", !waiting && open.any(::works)).put("ownedAsks", owned)
            .put("unreadCount", open.filter { it.optString("threadId") != onScreen?.string("threadId") }.sumOf { it.optInt("openAsks") })
            .put("sessionArchived", card?.optBoolean("isArchived") == true)
            .put("startedAtMs", card?.let(::started) ?: open.filter(::works).mapNotNull(::started).minOrNull())
            .put("latestAnswer", card?.string("lastMessagePreview"))
            .put("lastActivityAtMs", lastActivity(bot))
    }

    fun view(request: JSONObject): JSONObject = JSONObject()
        .put("roster", JSONObject().put("entries", JSONArray(sorted().map { entry(it, request.optJSONObject("onScreen")) }))).put("sections", sections(request))

    private fun sections(request: JSONObject): JSONObject {
        val rows = sorted()
        val main = rows.firstOrNull { it.isMain }?.key
        val (hidden, shown) = rows.map { it.key }.partition { it != main && it in request.strings("hiddenKeys").orEmpty() }
        val defaults = shown.take(3)
        val chosen = request.strings("pinnedKeys") ?: defaults
        val pinned = (shown.filter { it == main } + shown.filter { it != main && it in chosen }).take(6)
        val times = rows.associate { it.key to lastActivity(it) }
        val unpinned = (shown - pinned.toSet()).sortedByDescending { times[it] ?: Long.MIN_VALUE }
        val visible = if (request.optBoolean("showAll")) unpinned else unpinned.take(6)
        return JSONObject().put("defaultPinnedKeys", JSONArray(defaults)).put("pinnedKeys", JSONArray(pinned)).put("unpinnedKeys", JSONArray(unpinned))
            .put("visibleUnpinnedKeys", JSONArray(visible)).put("foldedUnpinnedCount", unpinned.size - visible.size).put("hiddenKeys", JSONArray(hidden))
            .put("canPinMore", pinned.size < 6).put("collapsible", unpinned.size > 6)
    }

    fun changePin(request: JSONObject, key: String, pinned: Boolean): JSONObject {
        val sections = sections(request)
        val rows = sorted()
        val saved = (request.strings("pinnedKeys") ?: sections.strings("defaultPinnedKeys").orEmpty()).filter { id -> rows.any { it.key == id } }.toMutableList()
        val isMember = rows.any { it.key == key } && rows.firstOrNull { it.isMain }?.key != key
        val changed = isMember && if (pinned) key !in saved && sections.getBoolean("canPinMore") else key in saved
        if (changed && pinned) {
            saved += key
            while (saved.size > 6) saved.removeAt(saved.indexOfFirst { it in sections.strings("hiddenKeys").orEmpty() }.coerceAtLeast(0))
        } else if (changed) {
            saved -= key
        }
        return JSONObject().put("changed", changed).put("pinnedKeys", JSONArray(if (changed) saved else request.strings("pinnedKeys").orEmpty()))
    }
}
