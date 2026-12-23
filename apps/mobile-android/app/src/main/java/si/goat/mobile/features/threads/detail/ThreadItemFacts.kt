package si.goat.mobile.features.threads.detail

import si.goat.mobile.designsystem.theme.GoatTheme
import androidx.compose.ui.unit.dp
import androidx.compose.ui.Modifier
import androidx.compose.runtime.Composable
import androidx.compose.material3.Text
import androidx.compose.foundation.layout.padding
import org.json.JSONObject
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.features.threads.ThreadFeedCommandAction
import si.goat.mobile.features.threads.ThreadFeedCommandActionType

/** What a work row says beside its text: the files a command read or searched, and how long the item took. */
internal data class ThreadItemFacts(val commandActions: List<ThreadFeedCommandAction> = emptyList(), val elapsedMs: Long? = null)

/** Facts of turn items by item id, read once when the item is parsed. */
internal object ThreadItemFactsStore {
    private const val LIMIT = 4_000
    private val facts = object : LinkedHashMap<String, ThreadItemFacts>() {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, ThreadItemFacts>?) = size > LIMIT
    }

    fun record(itemId: String, item: JSONObject) {
        val read = ThreadItemFacts(commandActions(item), elapsedMs(item))
        synchronized(facts) { if (read == ThreadItemFacts()) facts.remove(itemId) else facts[itemId] = read }
    }

    fun of(itemId: String?): ThreadItemFacts? = itemId?.let { synchronized(facts) { facts[it] } }

    /** `commandActions` of a `command_execution` item (goat2-engine-codex items.rs). */
    private fun commandActions(item: JSONObject): List<ThreadFeedCommandAction> {
        val wire = item.optJSONArray("commandActions") ?: return emptyList()
        return (0 until wire.length()).mapNotNull { index ->
            val action = wire.optJSONObject(index) ?: return@mapNotNull null
            ThreadFeedCommandAction(
                type = when (action.text("type")?.lowercase()) {
                    "read" -> ThreadFeedCommandActionType.READ
                    "list", "listfiles", "list_files" -> ThreadFeedCommandActionType.LIST
                    "search" -> ThreadFeedCommandActionType.SEARCH
                    null -> return@mapNotNull null
                    else -> ThreadFeedCommandActionType.UNKNOWN
                },
                path = action.text("path"), query = action.text("query"),
            )
        }
    }

    /** Only the item's own times count. The start of its turn would make every later call look long. */
    private fun elapsedMs(item: JSONObject): Long? {
        item.optLong("durationMs", -1L).takeIf { it >= 0L }?.let { return it }
        val from = LiveGoatCoreClientProjections.parseRfc3339Ms(item.text("startedAt").orEmpty()) ?: return null
        val to = LiveGoatCoreClientProjections.parseRfc3339Ms(item.text("completedAt").orEmpty()) ?: return null
        return (to - from).takeIf { it >= 0L }
    }

    private fun JSONObject.text(key: String): String? = if (isNull(key)) null else optString(key, "").trim().ifEmpty { null }
}

/** "0.4s", "12s", "3m 5s". Shorter work says nothing: a duration on every row would only be noise. */
internal fun threadItemElapsedLabel(elapsedMs: Long?): String? = when {
    elapsedMs == null || elapsedMs < 100L -> null
    elapsedMs < 10_000L -> "${elapsedMs / 1_000}.${elapsedMs % 1_000 / 100}s"
    elapsedMs < 60_000L -> "${elapsedMs / 1_000}s"
    elapsedMs < 3_600_000L -> "${elapsedMs / 60_000}m ${elapsedMs / 1_000 % 60}s"
    else -> "${elapsedMs / 3_600_000}h ${elapsedMs / 60_000 % 60}m"
}

/** How long a finished step took, at the end of its row. */
@Composable
internal fun ThreadItemDuration(itemId: String?) {
    val label = threadItemElapsedLabel(ThreadItemFactsStore.of(itemId)?.elapsedMs) ?: return
    Text(label, style = ThreadWorkLogMetrics.NoteStyle, color = GoatTheme.colors.foregroundTertiary, maxLines = 1, modifier = Modifier.padding(horizontal = 4.dp))
}
