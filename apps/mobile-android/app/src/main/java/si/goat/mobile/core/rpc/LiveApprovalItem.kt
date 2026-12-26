package si.goat.mobile.core.rpc

import java.util.UUID
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.detail.REQUEST_NOT_FOUND_REASON
import si.goat.mobile.features.threads.hasLogGap
import si.goat.mobile.features.threads.isAnotherRequestThan
import si.goat.mobile.features.threads.joinedRequest

/** Reads the item of an approval whose request came without it, so that the card shows all of what is asked. */
internal suspend fun LiveGoatCoreClientRuntime.loadWholeApproval(threadId: String, requestId: String): CoreActionResult {
    val gone = CoreActionResult.Rejected("This request is no longer open.", reason = REQUEST_NOT_FOUND_REASON)
    val scoped = resolveScopedThreadId(threadId)
    val row = threadFlows[scoped.compositeId]?.value?.items?.firstOrNull { it.approval?.approvalId == requestId } ?: return gone
    val rowItemId = row.approval?.itemId ?: return gone
    val runId = row.runId
    // Outside a turn the computer takes the newest item of that id, so the item has to name the request.
    val params = JSONObject().put("threadId", scoped.threadId).putOpt("runId", runId)
        .put("itemId", ThreadItemIds.source(scoped.threadId, rowItemId)?.itemId ?: rowItemId)
    val answer = when (val read = performRoutedRpc(scoped.environmentId.ifBlank { null }, "get_turn_item", params, "crq-${UUID.randomUUID()}")) {
        is CoreValueResult.Failure -> return if (read.isUnavailable) CoreActionResult.Unavailable(read.message) else CoreActionResult.Rejected(read.message, reason = read.errorCode)
        is CoreValueResult.Success -> runCatching { JSONObject(read.value) }.getOrNull()
    }
    // The reply names it "turnItem" (command_value_core.rs). It can still lack a part. What the engine itself cut is all there is, and shows as cut.
    val item = answer?.optJSONObject("turnItem")?.takeIf { read ->
        read.optString("type") == "approval_request" && (runId != null || read.optString("requestId") == requestId) &&
            listOf("prompt", "reason").none { hasLogGap(read.optString(it)) }
    } ?: return CoreActionResult.Rejected("The request could not be read.")
    val line = JSONObject().put("type", "item.completed").putOpt("runId", runId).put("item", item.put("id", rowItemId))
    val whole = LiveGoatCoreClientFeedParser.parseLogLine(line, 0, mapOf(rowItemId to requestId))?.approval ?: return CoreActionResult.Rejected("The request could not be read.")
    threadFlows[scoped.compositeId]?.update { current ->
        current?.copy(items = current.items.map { shown ->
            shown.approval?.takeIf { it.approvalId == requestId && !shown.isAnotherRequestThan(row) }?.let { shown.copy(approval = it.copy(request = it.joinedRequest(whole))) } ?: shown
        })
    }
    return CoreActionResult.Accepted
}
