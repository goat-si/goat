package si.goat.mobile.core.rpc

import java.util.concurrent.ConcurrentHashMap
import org.json.JSONArray
import org.json.JSONObject

/** The item and the turn that the computer knows a row by. */
internal data class ThreadItemSource(val itemId: String, val runId: String)

/**
 * An engine can count its items anew after a restart, so a later turn can use an item id again (crates/goat2-client-core/src/scope.rs keys an
 * item by both). Here the first turn that uses an id keeps it, and an item of any other turn gets "item@turn". It is put into a line before
 * anything reads it, so the rows, their details and their list keys all have the same id, whatever page or frame they came with.
 */
internal object ThreadItemIds {
    private class Entry {
        /** Item id to the turn that keeps it. */
        val owners = HashMap<String, String>()
        val sources = HashMap<String, ThreadItemSource>()

        @Synchronized
        fun rowId(itemId: String, runId: String?): String {
            // Without its turn an item can only mean the one that keeps the id.
            if (itemId.isEmpty() || runId.isNullOrEmpty()) return itemId
            if (owners.getOrPut(itemId) { runId } == runId) return itemId
            return "$itemId@$runId".also { sources[it] = ThreadItemSource(itemId, runId) }
        }

        @Synchronized
        fun source(rowId: String): ThreadItemSource? = sources[rowId]

        @Synchronized
        fun rowOf(wanted: String): String {
            val itemId = wanted.substringBeforeLast('@', "")
            if (itemId.isEmpty() || wanted in owners || wanted in sources) return wanted
            // An id that no turn has is the one of a message, and that has no turn in its row.
            val owner = owners[itemId]
            return if (owner == null || owner == wanted.substringAfterLast('@')) itemId else wanted
        }
    }

    /** By thread id without its machine, as in ThreadLogFactsStore, which also drops them. */
    private val entries = ConcurrentHashMap<String, Entry>()

    private fun entry(threadId: String): Entry = entries.computeIfAbsent(threadId) { Entry() }

    fun rowId(threadId: String, itemId: String, runId: String?): String = if (threadId.isEmpty()) itemId else entry(threadId).rowId(itemId, runId)

    /** The id of a message is the one of its input, and no turn repeats that. */
    fun rowId(threadId: String, item: JSONObject, runId: String?): String =
        item.optNonNullString("id").trim().let { if (isMessage(item)) it else rowId(threadId, it, runId) }

    private fun isMessage(item: JSONObject): Boolean = item.optNonNullString("type").equals("user_message", ignoreCase = true)

    /** What the computer calls [rowId], or null when that is its item id already. */
    fun source(threadId: String, rowId: String): ThreadItemSource? = entries[threadId]?.source(rowId)

    /** What a search hit names: the item as the computer calls it, with the turn when the computer says one. [rowOf] finds its row. */
    fun wanted(itemId: String, runId: String?): String = if (itemId.isEmpty() || runId.isNullOrEmpty()) itemId else "$itemId@$runId"

    /** The row that [wanted] means now. It can change while older pages come, so ask again for every page. */
    fun rowOf(threadId: String, wanted: String): String = entries[threadId]?.rowOf(wanted) ?: wanted

    fun forget(threadId: String) { entries.remove(threadId) }
    fun clearAllForTests() = entries.clear()

    fun withRowId(threadId: String, line: JSONObject): JSONObject = entry(threadId).withRowId(line)

    /** A page that does not say its thread still tells its own turns apart. */
    fun withRowIds(threadId: String?, lines: JSONArray): JSONArray {
        val entry = threadId?.takeIf(String::isNotEmpty)?.let(::entry) ?: Entry()
        var isChanged = false
        val rows = (0 until lines.length()).map { index ->
            val line = lines.optJSONObject(index) ?: return@map lines.opt(index)
            entry.withRowId(line).also { if (it !== line) isChanged = true }
        }
        return if (isChanged) JSONArray(rows) else lines
    }

    /** The line itself, unless its item needs another id. */
    private fun Entry.withRowId(line: JSONObject): JSONObject {
        val item = line.optJSONObject("item")
        val key = when (line.optNonNullString("type").lowercase()) {
            "item.completed" -> if (item == null || isMessage(item)) return line else "id"
            "request.opened" -> "itemId"
            else -> return line
        }
        val holder = if (key == "id") item ?: return line else line
        val itemId = holder.optNonNullString(key).trim()
        val runId = line.optNonNullString("runId").trim().ifEmpty { item?.optNonNullString("runId")?.trim().orEmpty() }
        val rowId = rowId(itemId, runId)
        if (rowId == itemId) return line
        return JSONObject(line.toString()).apply { if (key == "id") getJSONObject("item").put("id", rowId) else put("itemId", rowId) }
    }
}
