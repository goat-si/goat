package si.goat.mobile.core.rpc

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.async
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.models.HostScopedThreadId

/** A reply from a notification has 10 seconds in all (NotificationReplyActionReceiver), so a slow answer is not waited for that long. */
internal const val SAVED_MESSAGE_ANSWER_WAIT_MS = 7_000L

/** The reason code of a cancel that came too late. */
internal const val OUTBOX_NOT_REMOVED_REASON = "outbox_not_removed"

/**
 * Sends a message the outbox already holds. The delivery belongs to the client: it goes on when the caller leaves or
 * stops waiting, and a message that is still saved then counts as queued, never as failed.
 */
internal suspend fun LiveGoatCoreClientRuntime.deliverSavedMessage(
    carrierId: String?,
    clientRequestId: String?,
    entryId: String,
    scopedThreadId: String,
): CoreActionResult {
    val attached = resolveAttachedSocket(carrierId) ?: return outboxSync.notices.queued(bridge, entryId, scopedThreadId)
    val delivery = scope.async { dispatchReadyOutbox(attached, clientRequestId, entryId) }
    val result = try {
        withTimeoutOrNull(SAVED_MESSAGE_ANSWER_WAIT_MS) { delivery.await() }
    } catch (cancelled: CancellationException) {
        currentCoroutineContext().ensureActive()
        null // The client closed. The message is still saved.
    } catch (failure: Exception) {
        GoatCoreLog.w("A saved message was not sent yet env=${attached.environmentId}", failure)
        null
    }
    return if (result == null || result is CoreActionResult.QueuedOffline) outboxSync.notices.queued(bridge, entryId, scopedThreadId) else result
}

/** The result for an answer given while its computer [carrierId] is away. */
internal fun LiveGoatCoreClientRuntime.queuedAnswer(
    saved: Boolean, entryId: String, carrierId: String, rawThreadId: String, params: JSONObject,
): CoreActionResult {
    if (!saved) return CoreActionResult.Rejected(OutboxCopy.answerNotSaved())
    val threadEnv = LiveGoatCoreClientProjections.canonicalizeMachineNodeId(
        params.optJSONObject("machine")?.optNonNullString("nodeId"), frames.localNodeIdToEnvironmentIdSnapshot(),
    ) ?: carrierId
    return outboxSync.notices.queued(bridge, entryId, HostScopedThreadId.format(threadEnv, rawThreadId), isAnswer = true)
}

/** Removes a saved message. It is refused when the outbox does not let go of it: the message is on its way, or gone. */
internal fun LiveGoatCoreClientRuntime.cancelSavedMessage(entryId: String): CoreActionResult {
    val removed = bridge.cancelOutboxEntry(entryId, clockMs())
    refreshOutboxSnapshots()
    return if (removed) CoreActionResult.Accepted else CoreActionResult.Rejected(OutboxCopy.notRemoved(), reason = OUTBOX_NOT_REMOVED_REASON)
}
