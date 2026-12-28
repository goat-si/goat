package si.goat.mobile.core.rpc

import org.json.JSONObject
import si.goat.mobile.core.ffi.RustWorkflowRunStatus
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind

/** The background work whose end started a turn (`input.accepted.trigger`). */
internal data class ThreadWakeTrigger(val workflowName: String?, val status: RustWorkflowRunStatus, val failedAgents: Int) {
    companion object {
        fun of(line: JSONObject): ThreadWakeTrigger? {
            if (line.optString("type") != "input.accepted") return null
            val trigger = line.optJSONObject("trigger") ?: return null
            val status = trigger.optString("status").uppercase()
            return ThreadWakeTrigger(
                workflowName = if (trigger.isNull("workflowName")) null else trigger.optString("workflowName").trim().ifEmpty { null },
                status = RustWorkflowRunStatus.entries.firstOrNull { it.name == status } ?: RustWorkflowRunStatus.UNKNOWN,
                failedAgents = trigger.optInt("failedAgents", 0),
            )
        }

        /** The row of such an input. Its text is written for the model, so the feed draws the trigger. */
        fun feedItem(line: JSONObject, id: String, timestampLabel: String, runId: String?, tsMs: Long?, seq: Long?): ThreadFeedItem? {
            val trigger = of(line) ?: return null
            FeedRowFactsStore.record(FeedRowFacts(id, wake = trigger))
            return ThreadFeedItem(
                id = id, kind = ThreadMessageKind.SYSTEM, authorLabel = "System", body = line.optString("text"),
                timestampLabel = timestampLabel, runId = runId, createdAtEpochMs = tsMs, seq = seq,
            )
        }
    }
}
