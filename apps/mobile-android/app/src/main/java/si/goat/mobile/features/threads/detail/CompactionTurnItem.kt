package si.goat.mobile.features.threads.detail

import java.util.Locale
import org.json.JSONObject
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ToolCallPayload
import si.goat.mobile.features.threads.ToolCallStatus

private val ACTIVE_ITEM_STATUSES = setOf("pending", "running", "waiting", "in_progress")

/** A context compaction, while it runs and after it (RN `work-log/presentation.ts:102-132`). */
internal fun parseCompactionTurnItem(
    item: JSONObject, id: String, timestampLabel: String, durationLabel: String, runId: String?, tsMs: Long?,
): ThreadFeedItem {
    val status = item.optString("status", "").trim().lowercase()
    val before = item.optLong("beforeTokenCount", -1L)
    val after = item.optLong("afterTokenCount", -1L)
    val label = when {
        status == "failed" -> "Context compaction failed"
        status == "cancelled" || status == "interrupted" -> "Context compaction stopped"
        status in ACTIVE_ITEM_STATUSES -> "Compacting context"
        before > 0L && after >= 0L -> "Context compacted ${compactTokens(before)} → ${compactTokens(after)} tokens"
        else -> "Context compacted"
    }
    val summary = if (item.isNull("summary")) "" else item.optString("summary", "").trim()
    return ThreadFeedItem(
        id = id, kind = ThreadMessageKind.TOOL, authorLabel = "System", body = "", timestampLabel = timestampLabel,
        toolCall = ToolCallPayload(
            toolName = COMPACTION_ITEM_TYPE, commandOrPath = "", summary = label, outputPreview = summary,
            status = when (status) {
                in ACTIVE_ITEM_STATUSES -> ToolCallStatus.RUNNING
                "failed" -> ToolCallStatus.FAILED
                else -> ToolCallStatus.SUCCEEDED
            },
            durationLabel = durationLabel, itemType = COMPACTION_ITEM_TYPE,
        ),
        runId = runId, createdAtEpochMs = tsMs,
    )
}

/** 950, 12k, 1.2M (RN `formatTokens`). */
internal fun compactTokens(count: Long): String = when {
    count < 1_000L -> count.toString()
    count < 1_000_000L -> trimmed(count / 1_000.0, if (count < 10_000L) 1 else 0) + "k"
    else -> trimmed(count / 1_000_000.0, 1) + "M"
}

private fun trimmed(value: Double, digits: Int): String = String.format(Locale.ROOT, "%.${digits}f", value).removeSuffix(".0")
