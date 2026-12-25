package si.goat.mobile.core.rpc

import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadOutdatedRows
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus

/** The turn that runs now. */
internal fun List<ThreadRunBoundary>.openRun(): ThreadRunBoundary? = lastOrNull { it.finishedAtEpochMs == null }

/** A row that the log does not hold yet. */
internal val ThreadFeedItem.isUnlogged: Boolean get() = (seq ?: 0L) <= 0L

internal fun ThreadFeedItem.isAtWork(): Boolean =
    isStreaming || toolCall?.status == ToolCallStatus.RUNNING || subagent?.status?.isActive == true

/**
 * The turn a piece of live text or a running item belongs to, or null when it comes too late: its turn has ended by the log. An end
 * that was only guessed is taken back, because something still works. A computer that never named a turn gets no run id.
 */
internal fun ThreadDetailSnapshot.forLiveItem(runId: String? = null): ThreadDetailSnapshot? {
    if (runBoundaries.isEmpty()) return this
    val run = runBoundaries.lastOrNull { it.runId == runId } ?: runBoundaries.openRun() ?: runBoundaries.last()
    return when {
        run.finishedAtEpochMs == null -> this
        run.isEndGuessed && runBoundaries.openRun() == null -> copy(runBoundaries = runBoundaries.map { if (it === run) it.copy(finishedAtEpochMs = null, isEndGuessed = false) else it })
        // A run this phone has not heard of yet.
        runId != null && run.runId != runId -> this
        else -> null
    }
}

/**
 * The computer dropped its log and sends it again. The rows stay readable meanwhile, and nothing counts as running or as open:
 * [writtenByRow] are the words of the answers that were being written.
 */
internal fun ThreadDetailSnapshot.awaitingNewLog(writtenByRow: Map<String, String>, nowMs: Long): ThreadDetailSnapshot {
    val rows = items.mapNotNull { row ->
        when {
            !row.isUnlogged || !row.isAtWork() -> row
            row.kind == ThreadMessageKind.ASSISTANT && row.toolCall == null ->
                writtenByRow[row.id].orEmpty().ifBlank { row.body }.ifBlank { null }?.let { row.copy(body = it, isStreaming = false) }
            else -> null // A command that only ran live is not in the log.
        }
    }
    return copy(
        items = rows,
        runBoundaries = runBoundaries.map { if (it.finishedAtEpochMs == null) it.copy(finishedAtEpochMs = nowMs, isEndGuessed = true) else it },
        hasLoadedHistory = false, hasMoreHistory = false, oldestSeq = null, loadError = null, isStreaming = false, gaps = emptyList(),
        outdated = ThreadOutdatedRows(rows.mapTo(HashSet()) { it.id }, runBoundaries.mapTo(HashSet()) { it.runId }).takeIf { rows.isNotEmpty() },
    )
}

/** The new log arrives, so what [ThreadDetailSnapshot.outdated] names goes. */
internal fun ThreadDetailSnapshot.forNewLog(): ThreadDetailSnapshot {
    val old = outdated ?: return this
    return copy(
        items = items.filterNot { it.id in old.itemIds }, runBoundaries = runBoundaries.filterNot { it.runId in old.runIds },
        pendingResends = emptyList(), pendingApprovals = emptyList(), pendingUserInputs = emptyList(), outdated = null,
    )
}

/** Shows the answer in row [rowId] while it is written. Its words are in the thread's text flow; [held] are those of the others. */
internal fun ThreadDetailSnapshot.withLiveAnswer(rowId: String, runId: String?, held: Map<String, String>, nowMs: Long): ThreadDetailSnapshot {
    val isNew = items.none { it.id == rowId }
    val isMoved = items.any { (it.id == rowId && it.isUnlogged && it.body.isNotEmpty()) || (it.isStreaming && it.id in held) }
    if (!isNew && !isMoved) return if (isStreaming) this else copy(isStreaming = true)
    val rows = items.map { row ->
        when {
            !row.isUnlogged -> row
            row.id == rowId -> row.copy(body = "", isStreaming = true)
            row.id in held -> row.copy(body = held.getValue(row.id), isStreaming = false)
            else -> row
        }
    }
    val row = ThreadFeedItem(
        id = rowId, kind = ThreadMessageKind.ASSISTANT, authorLabel = "Assistant", body = "", timestampLabel = "now", isStreaming = true,
        runId = runId, createdAtEpochMs = nowMs,
    )
    return copy(items = if (isNew) listOf(row) + rows else rows, isStreaming = true)
}

/** Shows what the agent thinks while it is written: the same row that its finished item takes. */
internal fun ThreadDetailSnapshot.withLiveReasoning(rowId: String, runId: String?, text: String, nowMs: Long): ThreadDetailSnapshot {
    val index = items.indexOfFirst { it.id == rowId }
    val shown = items.getOrNull(index)
    if (shown != null && !shown.isReasoning) return if (isStreaming) this else copy(isStreaming = true) // What another item shows stays.
    val call = ToolCallPayload(
        toolName = "reasoning", commandOrPath = "", summary = LiveGoatCoreClientFeedParser.thoughtLine(text).ifEmpty { "Reasoning" },
        outputPreview = text, status = ToolCallStatus.RUNNING, durationLabel = "", itemType = "reasoning",
    )
    val row = shown?.copy(toolCall = call) ?: ThreadFeedItem(
        id = rowId, kind = ThreadMessageKind.TOOL, authorLabel = "Reasoning", body = "", timestampLabel = "now", toolCall = call,
        runId = runId, createdAtEpochMs = nowMs, isReasoning = true,
    )
    return copy(items = if (index < 0) listOf(row) + items else items.toMutableList().also { it[index] = row }, isStreaming = true)
}

/** Without the rows [ids], unless the log holds them. */
internal fun ThreadDetailSnapshot.withoutRows(ids: Set<String>): ThreadDetailSnapshot =
    if (ids.isEmpty()) this else copy(items = items.filterNot { it.id in ids && it.isUnlogged })

/** Rows that only say that something is being written, once nothing is. */
internal fun List<ThreadFeedItem>.withoutLiveText(): List<ThreadFeedItem> = filterNot { row ->
    row.isUnlogged && ((row.kind == ThreadMessageKind.ASSISTANT && row.isStreaming && row.body.isBlank() && row.attachments.isEmpty()) ||
        (row.isReasoning && row.toolCall?.status == ToolCallStatus.RUNNING))
}
