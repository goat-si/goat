package si.goat.mobile.features.bots

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.ThreadDetailSnapshot

/**
 * Bot messages in the phone's durable outbox, the one thread messages use. It survives an app kill and is sent when the
 * computer reconnects. Every attempt carries the same clientRequestId, which the host uses to take a message only once.
 */
internal object LiveGoatBotOutbox {
    private const val ENTRY_PREFIX = "outbox-"
    private const val MAX_KNOWN_TIMES = 256

    /** When this phone first saw a waiting message, so its row does not move with every refresh. */
    private val firstSeenMs = ConcurrentHashMap<String, Long>()

    /** Pauses between tries while the computer stays connected. After a disconnect the reconnect sends what waits. */
    private val RETRY_PAUSES_MS = longArrayOf(2_000L, 4_000L, 8_000L, 16_000L, 30_000L)
    private val retries = ConcurrentHashMap<String, Job>()

    sealed interface Outcome {
        /** [answer] is empty for a message that went through the outbox, which keeps no answers. */
        data class Delivered(val answer: String) : Outcome

        /** The computer did not answer. The message stays in the outbox. */
        data object Kept : Outcome
        data class Refused(val failure: CoreValueResult.Failure) : Outcome
    }

    /**
     * Saves the message, then sends it as the outbox sends thread messages. A later message waits for an earlier one, and
     * the outbox lets go of a message only when it handed that message out itself.
     */
    suspend fun send(
        runtime: LiveGoatCoreClientRuntime,
        environmentId: String,
        rawThreadId: String,
        params: JSONObject,
        clientRequestId: String,
    ): Outcome {
        val entryId = "$ENTRY_PREFIX$clientRequestId"
        val bridge = runtime.bridge
        if (!bridge.enqueueOutboxMessage(entryId, clientRequestId, environmentId, rawThreadId, params.toString(), runtime.clockMs())) {
            return Outcome.Refused(CoreValueResult.Failure("Could not save the message."))
        }
        runtime.refreshOutboxSnapshots()
        val attached = runtime.resolveAttachedSocket(environmentId) ?: return Outcome.Kept
        return when (val result = runtime.dispatchReadyOutbox(attached, clientRequestId, entryId)) {
            CoreActionResult.Accepted -> Outcome.Delivered("")
            is CoreActionResult.Rejected -> {
                // The person still has the text in the message box, so the outbox does not keep a second copy.
                bridge.cancelOutboxEntry(entryId, runtime.clockMs())
                runtime.refreshOutboxSnapshots()
                Outcome.Refused(CoreValueResult.Failure(result.message))
            }
            is CoreActionResult.QueuedOffline, is CoreActionResult.Unavailable -> if (isWaiting(runtime, entryId)) {
                retryWhileConnected(runtime, environmentId)
                Outcome.Kept
            } else {
                // Another pass over the outbox delivered it first.
                Outcome.Delivered("")
            }
        }
    }

    fun isWaiting(runtime: LiveGoatCoreClientRuntime, entryId: String): Boolean = runtime.bridge.listOutboxEntries(null).any { it.entryId == entryId }

    private fun retryWhileConnected(runtime: LiveGoatCoreClientRuntime, environmentId: String) {
        retries.compute(environmentId) { _, running ->
            if (running?.isActive == true) return@compute running
            runtime.scope.launch {
                for (pause in RETRY_PAUSES_MS) {
                    delay(pause)
                    val waits = runtime.bridge.listOutboxEntries(environmentId).any { it.entryId.startsWith(ENTRY_PREFIX) && it.status != OutboxStatus.FAILED }
                    val attached = runtime.resolveAttachedSocket(environmentId)
                    if (!waits || attached == null) break
                    runtime.dispatchReadyOutbox(attached, targetClientRequestId = null, targetEntryId = null)
                }
            }
        }
    }

    /** Messages the host holds until the turn ends, then those this phone could not deliver yet. */
    fun waiting(scopedThreadId: String, thread: ThreadDetailSnapshot?): List<OutboxMessageItem> = ServerQueueAndHoldStore.mergeOutbox(
        ServerQueueAndHoldStore.serverQueuedFor(scopedThreadId),
        thread?.outbox.orEmpty().filter { it.id.startsWith(ENTRY_PREFIX) },
    )

    /** Marks the transcript rows of waiting messages, and adds a row for one the transcript does not have yet. */
    fun project(entries: MutableList<GoatBotEntry>, waiting: List<OutboxMessageItem>, nowMs: Long) {
        if (firstSeenMs.size > MAX_KNOWN_TIMES) firstSeenMs.clear()
        for (item in waiting) {
            val delivery = when (item.status) {
                OutboxStatus.QUEUED -> GoatBotDelivery.QUEUED
                OutboxStatus.SENDING -> GoatBotDelivery.SENDING
                OutboxStatus.FAILED -> GoatBotDelivery.FAILED
            }
            val at = entries.indexOfFirst { it is GoatBotEntry.User && it.id == item.id }
            if (at >= 0) {
                entries[at] = (entries[at] as GoatBotEntry.User).copy(delivery = delivery)
            } else {
                entries += GoatBotEntry.User(
                    id = item.id,
                    text = item.text,
                    createdAtMillis = firstSeenMs.getOrPut(item.id) { nowMs },
                    delivery = delivery,
                    attachments = item.attachments.map(LiveGoatBotParityCalls::userAttachment),
                )
            }
        }
    }
}
