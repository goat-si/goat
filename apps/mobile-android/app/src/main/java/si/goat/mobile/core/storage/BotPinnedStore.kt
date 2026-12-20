package si.goat.mobile.core.storage

import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import si.goat.mobile.core.transport.FleetKeyValueStore

/** RN features/goat-bot/mobileBotPinned.ts:6-68. */
class BotPinnedStore(private val storage: FleetKeyValueStore) {
    private val choices = read()

    fun get(computer: String): List<String>? = choices[computer]?.toList()

    fun set(computer: String, ids: List<String>) {
        choices.remove(computer)
        choices[computer] = ids.toList()
        while (choices.size > 64) choices.remove(choices.keys.first())
        val json = JSONObject()
        choices.forEach { (key, value) -> json.put(key, JSONArray(value)) }
        storage.put(KEY, json.toString())
    }

    private fun read(): LinkedHashMap<String, List<String>> {
        val out = linkedMapOf<String, List<String>>()
        val raw = storage.get(KEY) ?: return out
        try {
            val json = JSONObject(raw)
            json.keys().forEach { key ->
                val array = json.optJSONArray(key)
                if (array != null) out[key] = (0 until array.length()).mapNotNull { array.opt(it) as? String }
            }
        } catch (_: JSONException) { return linkedMapOf() }
        return out
    }

    companion object { const val KEY = "goat.bots-pinned.v1" }
}
