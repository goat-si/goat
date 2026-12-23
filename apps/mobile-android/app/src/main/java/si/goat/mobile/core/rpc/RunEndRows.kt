package si.goat.mobile.core.rpc

import org.json.JSONObject
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus

/**
 * The row at the end of a run that did not complete, with the computer's reason (web `projectThread.ts:674-693`). A run
 * can end without any item that says so: the agent process exits, or it reaches the memory limit.
 */
internal object RunEndRows {
    const val ITEM_TYPE = "run_interrupt_result"
    private const val ID_PREFIX = "run-end:"

    fun of(line: JSONObject, seq: Long?, timestampLabel: String, tsMs: Long?): ThreadFeedItem? {
        val runId = line.optNonNullString("runId").trim().ifEmpty { return null }
        val end = when (line.optNonNullString("outcome").trim().lowercase()) {
            "failed" -> FeedRunEnd.FAILED
            "interrupted" -> FeedRunEnd.INTERRUPTED
            "unknown" -> FeedRunEnd.UNKNOWN
            else -> return null
        }
        val id = ID_PREFIX + runId
        val reason = line.optNonNullString("reason").trim()
        FeedRowFactsStore.record(FeedRowFacts(id, runEnd = end))
        val failed = end == FeedRunEnd.FAILED
        val title = if (failed) "The run failed." else "Run interrupted"
        if (failed) TurnItemRichMetadataStore.recordErrorMeta(ErrorRowMeta(id, title, reason.ifEmpty { null }, null, timestampLabel.ifBlank { null }, false))
        return ThreadFeedItem(
            id = id, kind = ThreadMessageKind.TOOL, authorLabel = if (failed) "Error" else "Run", body = "", timestampLabel = timestampLabel,
            toolCall = ToolCallPayload(
                toolName = if (failed) "error" else ITEM_TYPE, commandOrPath = "", summary = title,
                outputPreview = reason.ifEmpty { if (end == FeedRunEnd.UNKNOWN) "The run ended without a result." else "" },
                status = if (failed) ToolCallStatus.FAILED else ToolCallStatus.SUCCEEDED, durationLabel = "",
                itemType = if (failed) "error" else ITEM_TYPE, isSevereError = failed,
            ),
            runId = runId, createdAtEpochMs = tsMs, seq = seq,
        )
    }

    /** An agent that reported its own error already said why the run failed. One it recovered from says nothing about the end. */
    fun withoutRepeatedErrors(items: List<ThreadFeedItem>): List<ThreadFeedItem> {
        if (items.none { it.isFailedEnd() }) return items
        val explained = items.mapNotNullTo(HashSet()) { item -> item.runId.takeIf { item.toolCall?.itemType == "error" && item.toolCall.isSevereError && !item.isFailedEnd() } }
        return items.filterNot { it.isFailedEnd() && it.runId in explained }
    }

    private fun ThreadFeedItem.isFailedEnd() = id.startsWith(ID_PREFIX) && toolCall?.isSevereError == true
}
