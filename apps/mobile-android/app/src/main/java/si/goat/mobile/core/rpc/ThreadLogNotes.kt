package si.goat.mobile.core.rpc

import java.util.TreeMap
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.threads.CodeCellApproval
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.codeCellApproval
import si.goat.mobile.features.threads.isAnotherRequest
import si.goat.mobile.features.threads.requestItemId

/** `child.reported`: how a worker of this thread ended (crates/goat2-contracts/src/log/run_events.rs). */
internal data class LoggedChildReport(
    val seq: Long,
    val childThreadId: String,
    val childRunId: String?,
    val status: String,
    val summary: String,
    val atMs: Long?,
)

/** What the line of an open request says that the list of the Inbox does not. [lacksItem]: it names an item and does not have it itself. */
internal data class LoggedRequest(val lacksItem: Boolean, val codeCell: CodeCellApproval?)

/**
 * Two things a thread's log says that its messages do not show: the requests that are open now, and the reports of its workers. Pages,
 * live lines and checkpoints add to it. Keyed by the thread id without its machine, as a page names it.
 */
internal object ThreadLogNotes {
    private const val MAX_THREADS = 64
    private const val MAX_ENTRIES = 400

    private class Opened(val seq: Long, val line: JSONObject)

    private class Notes {
        val open = LinkedHashMap<String, Opened>()
        val resolvedAt = capped<String, Long>()
        val items = capped<String, JSONObject>()
        val reports = TreeMap<Long, LoggedChildReport>()

        /** The newest list of all open requests, and the line it stands for. */
        var listSeq = -1L
        var listed: List<String> = emptyList()
        var newestSeq = 0L
    }

    private val threads = object : LinkedHashMap<String, Notes>(16, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, Notes>?) = size > MAX_THREADS
    }
    private val _version = MutableStateFlow(0L)

    /** Moves whenever something here changed. A request that closes may change nothing that shows in the thread. */
    val version: StateFlow<Long> = _version.asStateFlow()

    /** [isPage]: [lines] are a stretch of the log without holes, so what lies between it and the lines known before is unknown. */
    fun record(rawThreadId: String?, lines: List<JSONObject>, isPage: Boolean = false) {
        val key = rawThreadId?.trim()?.ifEmpty { null } ?: return
        if (lines.isEmpty()) return
        BotAnsweredRuns.record(key, lines)
        val changed = synchronized(this) {
            val notes = threads.getOrPut(key) { Notes() }
            var changed = false
            val seqs = lines.mapNotNull { line -> line.optLong("seq", 0L).takeIf { it > 0L } }
            val first = seqs.minOrNull()
            if (isPage && first != null && notes.newestSeq > 0L && first > notes.newestSeq + 1) {
                // A request can have closed in the hole. The page's own list, if it has one, names the ones still open.
                changed = notes.open.values.removeAll { it.seq < first }
                notes.listSeq = -1L
                notes.listed = emptyList()
            }
            for (line in lines.sortedBy { it.optLong("seq", Long.MAX_VALUE) }) if (notes.add(line)) changed = true
            seqs.maxOrNull()?.let { notes.newestSeq = maxOf(notes.newestSeq, it) }
            changed
        }
        if (changed) _version.update { it + 1 }
    }

    /** The state a computer sends when it has replayed a thread. It lists every open request. */
    fun recordFold(rawThreadId: String, fold: JSONObject, seq: Long?) {
        val changed = synchronized(this) {
            val notes = threads.getOrPut(rawThreadId) { Notes() }
            notes.list(fold, seq ?: notes.newestSeq)
        }
        if (changed) _version.update { it + 1 }
    }

    private fun Notes.add(line: JSONObject): Boolean {
        val seq = line.optLong("seq", 0L)
        val id = line.text("requestId")
        return when (line.text("type").lowercase()) {
            "request.opened" -> {
                val closedLater = (resolvedAt[id] ?: -1L) > seq
                val missingLater = seq in 1L until listSeq && id !in listed
                if (id.isEmpty() || closedLater || missingLater) return false
                val known = open[id]
                val isAnother = known != null && known.line.isAnotherRequestThan(line)
                if (known != null && isAnother && known.seq > seq) return false
                open.put(id, Opened(seq, line)) == null || isAnother
            }
            "request.resolved" -> {
                if (id.isEmpty()) return false
                resolvedAt[id] = maxOf(resolvedAt[id] ?: 0L, seq)
                if ((open[id]?.seq ?: Long.MAX_VALUE) <= seq) open.remove(id) != null else false
            }
            "checkpoint" -> line.optJSONObject("fold")?.let { list(it, seq) } == true
            "item.completed" -> {
                val item = line.optJSONObject("item") ?: return false
                val itemId = item.text("id")
                if (itemId.isEmpty() || item.text("type").lowercase() !in REQUEST_ITEMS) return false
                // An engine that was started again can use an item id of an earlier run.
                items.put(line.text("runId") + "\u0000" + itemId, line) == null
            }
            "child.reported" -> {
                val child = line.text("childThreadId")
                if (child.isEmpty() || seq <= 0L) return false
                val report = LoggedChildReport(
                    seq, child, line.text("childRunId").ifEmpty { null }, line.text("status").lowercase(),
                    if (line.isNull("summary")) "" else line.optString("summary"), LiveGoatCoreClientFeedParser.extractTimestampMs(line),
                )
                val isNew = reports.put(seq, report) == null
                while (reports.size > MAX_ENTRIES) reports.pollFirstEntry()
                isNew
            }
            else -> false
        }
    }

    private fun Notes.list(fold: JSONObject, seq: Long): Boolean {
        val requests = fold.optJSONArray("openRequests").objects().filter { it.text("requestId").isNotEmpty() }
        if (!fold.has("openRequests") || seq < listSeq) return false
        val ids = requests.map { it.text("requestId") }
        val before = open.keys.toList()
        open.entries.removeAll { (id, opened) -> opened.seq <= seq && id !in ids }
        var isReplaced = false
        for (request in requests) {
            val id = request.text("requestId")
            val known = open[id]
            // The computer can use an id again. The line that is known is then about an older request.
            val isAnother = known != null && known.seq <= seq && known.line.isAnotherRequestThan(request)
            if ((resolvedAt[id] ?: -1L) <= seq && (known == null || isAnother)) open[id] = Opened(seq, request)
            if (isAnother) isReplaced = true
        }
        val isNews = open.keys.toList() != before || listSeq < 0L || isReplaced
        listSeq = seq
        listed = ids
        return isNews
    }

    /** The lines that tell the open requests, for the shared core: a list of them, oldest first, and the approvals and questions they name. */
    fun openRequestLines(rawThreadId: String): String = synchronized(this) {
        val notes = threads[rawThreadId] ?: return "[]"
        val open = notes.open.entries
            .sortedWith(compareBy({ entry -> notes.listed.indexOf(entry.key).takeIf { it >= 0 } ?: notes.listed.size }, { it.value.seq }))
            .map { it.value.line }
        val list = JSONObject().put("type", "checkpoint").put("fold", JSONObject().put("openRequests", JSONArray(open)))
        JSONArray(listOf(list) + notes.items.values).toString()
    }

    fun hasNotes(rawThreadId: String): Boolean = synchronized(this) { rawThreadId in threads }

    /** The open requests of the threads that were read, each by its thread and its id. */
    fun loggedRequests(): Map<Pair<String, String>, LoggedRequest> = synchronized(this) {
        val found = HashMap<Pair<String, String>, LoggedRequest>()
        for ((threadId, notes) in threads) for ((requestId, opened) in notes.open) {
            val lacksItem = opened.line.text("itemId").isNotEmpty() && opened.line.optJSONObject("item") == null
            found[threadId to requestId] = LoggedRequest(lacksItem, opened.line.codeCellApproval())
        }
        found
    }

    /** Whether the log has a newer request under the id that the open one of [row] has. */
    fun isAskedAnew(rawThreadId: String, row: ThreadFeedItem): Boolean {
        val id = row.approval?.takeIf { it.isOpen }?.approvalId ?: row.ask?.takeIf { it.selectedAnswer == null && !it.isItemOnly }?.askId ?: return false
        return synchronized(this) {
            val opened = threads[rawThreadId]?.open?.get(id) ?: return false
            opened.seq >= (row.seq ?: 0L) && isAnotherRequest(row.runId, row.requestItemId, opened.line.text("runId"), opened.line.text("itemId"))
        }
    }

    /** True once a list of all open requests was read, so one that is not here is closed. */
    fun knowsOpenRequests(rawThreadId: String): Boolean = synchronized(this) { (threads[rawThreadId]?.listSeq ?: -1L) >= 0L }

    fun isResolved(rawThreadId: String, requestId: String): Boolean =
        synchronized(this) { threads[rawThreadId]?.let { requestId in it.resolvedAt && requestId !in it.open } == true }

    /** Oldest first. */
    fun childReports(rawThreadId: String): List<LoggedChildReport> = synchronized(this) { threads[rawThreadId]?.reports?.values?.toList().orEmpty() }

    fun forget(rawThreadId: String) {
        BotAnsweredRuns.forget(rawThreadId)
        synchronized(this) { threads.remove(rawThreadId) }
        _version.update { it + 1 }
    }

    fun clearForTests() = synchronized(this) { threads.clear() }

    private val REQUEST_ITEMS = setOf("approval_request", "user_input_request")

    private fun <K, V> capped(): MutableMap<K, V> = object : LinkedHashMap<K, V>() {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<K, V>?) = size > MAX_ENTRIES
    }

    private fun JSONObject.isAnotherRequestThan(other: JSONObject) = isAnotherRequest(text("runId"), text("itemId"), other.text("runId"), other.text("itemId"))
    private fun JSONObject.text(key: String): String = if (isNull(key)) "" else optString(key, "").trim()
    private fun JSONArray?.objects(): List<JSONObject> = if (this == null) emptyList() else (0 until length()).mapNotNull(::optJSONObject)
}

/** The rows without an open request whose id the log uses for a newer one. The words of the older must not stand on it. */
internal fun List<ThreadFeedItem>.withoutAskedAnew(rawThreadId: String): List<ThreadFeedItem> =
    if (none { ThreadLogNotes.isAskedAnew(rawThreadId, it) }) this else filterNot { ThreadLogNotes.isAskedAnew(rawThreadId, it) }
