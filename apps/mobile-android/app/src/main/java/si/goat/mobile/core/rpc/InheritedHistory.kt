package si.goat.mobile.core.rpc

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadRunBoundary

/**
 * The conversation a fork took over from the threads before it, newest first (`InheritedHistory`,
 * crates/goat2-contracts/src/subscribe/cursors.rs). It stays apart from the fork's own lines: each thread counts its lines
 * from 1, and requests that were open in the other thread are not this one's to answer.
 */
internal data class InheritedHistory(
    val items: List<ThreadFeedItem> = emptyList(),
    val boundaries: List<ThreadRunBoundary> = emptyList(),
    val sourceByItemId: Map<String, String> = emptyMap(),
    val sourceByRunId: Map<String, String> = emptyMap(),
    /** Where the next older part starts, as the host wrote it. */
    val nextCursor: String? = null,
    /** The host has a part it could not send yet, because the fork's own lines come first. */
    val isPending: Boolean = false,
    /** The computer no longer has all of it. */
    val isIncomplete: Boolean = false,
) {
    val hasMore: Boolean get() = isPending || nextCursor != null
}

/** What each open fork inherited. It lives as long as the thread's cursor: a resumed subscription does not send it again. */
internal object InheritedHistoryStore {
    private val _histories = MutableStateFlow<Map<String, InheritedHistory>>(emptyMap())
    val histories: StateFlow<Map<String, InheritedHistory>> = _histories.asStateFlow()
    private val attachmentOwners = ConcurrentHashMap<String, (sourceThreadId: String, attachmentId: String) -> Unit>()

    fun of(scopedThreadId: String): InheritedHistory? = _histories.value[scopedThreadId]

    /** The first part, from `thread_caught_up`. [recordAttachment] remembers which thread serves a file. */
    fun receiveFirst(scopedThreadId: String, wire: JSONObject, recordAttachment: (String, String) -> Unit) {
        attachmentOwners[scopedThreadId] = recordAttachment
        val part = InheritedHistoryParser.parse(wire)
        recordAttachments(scopedThreadId, part)
        _histories.update { all ->
            val held = all[scopedThreadId]
            // A subscription that starts over sends the newest part again. Older parts that are loaded stay.
            val known = held != null && held.items.isNotEmpty() && part.items.all { it.id in held.sourceByItemId }
            if (known) all else all + (scopedThreadId to part)
        }
    }

    /** An older part, from `read_page`. */
    fun receiveOlder(scopedThreadId: String, wire: JSONObject) {
        val part = InheritedHistoryParser.parse(wire)
        recordAttachments(scopedThreadId, part)
        _histories.update { all -> all + (scopedThreadId to InheritedHistoryParser.join(all[scopedThreadId], part)) }
    }

    /** The host refused the place to continue from, so the next read starts at the newest part again. */
    fun startOver(scopedThreadId: String) = _histories.update { all ->
        val held = all[scopedThreadId] ?: return@update all
        all + (scopedThreadId to held.copy(nextCursor = null, isPending = true))
    }

    fun remove(scopedThreadId: String) {
        attachmentOwners.remove(scopedThreadId)
        _histories.update { if (scopedThreadId in it) it - scopedThreadId else it }
    }

    fun clearForTests() {
        attachmentOwners.clear()
        _histories.value = emptyMap()
    }

    private fun recordAttachments(scopedThreadId: String, part: InheritedHistory) {
        val record = attachmentOwners[scopedThreadId] ?: return
        for (item in part.items) {
            val source = part.sourceByItemId[item.id] ?: continue
            item.attachments.forEach { record(source, it.id) }
        }
    }
}

internal object InheritedHistoryParser {
    /** The host sends segments oldest thread first. */
    fun parse(wire: JSONObject): InheritedHistory {
        val status = wire.optNonNullString("status").trim().lowercase()
        var result = InheritedHistory(
            nextCursor = wire.optJSONObject("nextCursor")?.toString(),
            isPending = status == "pending",
            isIncomplete = status == "incomplete",
        )
        val segments = wire.optJSONArray("segments") ?: return result
        for (index in segments.length() - 1 downTo 0) {
            val part = segments.optJSONObject(index)?.let(::parseSegment) ?: continue
            result = join(result, part).copy(nextCursor = result.nextCursor, isPending = result.isPending, isIncomplete = result.isIncomplete)
        }
        return result
    }

    private fun parseSegment(segment: JSONObject): InheritedHistory? {
        val source = segment.optNonNullString("threadId").trim().ifEmpty { return null }
        val lines = segment.optJSONArray("lines") ?: return null
        val context = segment.optJSONArray("contextLines") ?: JSONArray()
        val shown = HashSet<Long>()
        val all = JSONArray()
        for (i in 0 until context.length()) context.optJSONObject(i)?.let(all::put)
        for (i in 0 until lines.length()) lines.optJSONObject(i)?.let { shown.add(it.optLong("seq", 0L)); all.put(it) }
        val page = LiveGoatCoreClientFeedParser.parseThreadPage(JSONObject().put("threadId", source).put("lines", all).put("hasMore", false).toString())
        // Context lines only explain the others: whose message it was, when its run started.
        val items = page.items.filter { item -> item.seq == null || item.seq in shown }
            // A preparation that failed was settled before anyone could fork the thread.
            .filterNot { it.toolCall?.itemType == "workspace_preparation" || it.approval != null || (it.ask != null && it.ask.selectedAnswer == null) }
            .map {
                // A line number counts within one thread, so a notice of the other thread has no name here.
                it.copy(seq = null, isStreaming = false, hostMessageId = it.hostMessageId?.takeUnless { id -> id.startsWith("notify:") })
            }
        // The fork was made in the middle of a run: that run goes on in the other thread, not here.
        val boundaries = page.runBoundaries.map { run ->
            if (run.finishedAtEpochMs != null) run else run.copy(finishedAtEpochMs = items.firstOrNull { it.runId == run.runId }?.createdAtEpochMs ?: run.startedAtEpochMs ?: 0L)
        }
        return InheritedHistory(
            items = items, boundaries = boundaries,
            sourceByItemId = items.associate { it.id to source },
            sourceByRunId = (items.mapNotNull { it.runId } + boundaries.map { it.runId }).associateWith { source },
        )
    }

    /** [older] goes behind what is [held], and says where to go on from there. */
    fun join(held: InheritedHistory?, older: InheritedHistory): InheritedHistory {
        if (held == null) return older
        val boundaries = LinkedHashMap<String, ThreadRunBoundary>()
        for (run in older.boundaries + held.boundaries) {
            val before = boundaries[run.runId]
            boundaries[run.runId] = run.copy(startedAtEpochMs = before?.startedAtEpochMs ?: run.startedAtEpochMs)
        }
        return older.copy(
            items = held.items + older.items.filterNot { it.id in held.sourceByItemId },
            boundaries = boundaries.values.toList(),
            sourceByItemId = older.sourceByItemId + held.sourceByItemId,
            sourceByRunId = older.sourceByRunId + held.sourceByRunId,
        )
    }
}
