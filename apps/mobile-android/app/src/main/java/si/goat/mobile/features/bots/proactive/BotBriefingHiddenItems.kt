package si.goat.mobile.features.bots.proactive

import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.transport.FleetKeyValueStore

/**
 * Items the person snoozed or muted, by briefing. The computer sends a briefing unchanged after either one
 * (ProactiveBriefingCard.tsx hiddenCauses), so this phone remembers which items not to draw again.
 */
internal object BotBriefingHiddenItems {
    private const val KEY = "goat2.bot.briefing.hidden"
    private const val MAX_BRIEFINGS = 20
    private val items = LinkedHashMap<String, Set<String>>()
    private var store: FleetKeyValueStore? = null

    @Synchronized
    fun attachStore(next: FleetKeyValueStore) {
        store = next
        val saved = next.get(KEY)?.let { runCatching { JSONArray(it) }.getOrNull() } ?: return
        for (i in 0 until saved.length()) {
            val row = saved.optJSONObject(i) ?: continue
            val causes = row.optJSONArray("causes") ?: continue
            items.merge(row.optString("id"), (0 until causes.length()).mapTo(HashSet(), causes::optString)) { a, b -> a + b }
        }
    }

    @Synchronized
    fun all(): Map<String, Set<String>> = items.toMap()

    @Synchronized
    fun hide(briefingId: String, causeKeys: Collection<String>): Map<String, Set<String>> {
        items[briefingId] = items.remove(briefingId).orEmpty() + causeKeys
        while (items.size > MAX_BRIEFINGS) items.remove(items.keys.first())
        val rows = JSONArray()
        items.forEach { (id, causes) -> rows.put(JSONObject().put("id", id).put("causes", JSONArray(causes))) }
        store?.put(KEY, rows.toString())
        return items.toMap()
    }

    @Synchronized
    fun resetForTests() {
        items.clear()
        store = null
    }
}
