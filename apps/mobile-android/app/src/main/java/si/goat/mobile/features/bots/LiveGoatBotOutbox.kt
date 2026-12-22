package si.goat.mobile.features.bots

import java.util.concurrent.ConcurrentHashMap
import org.json.JSONObject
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

    sealed interface Outcome {
        data class Delivered(val answer: String) : Outcome

        /** The computer did not answer. The message stays in the outbox. */
        data object Kept : Outcome
        data class Refused(val failure: CoreValueResult.Failure) : Outcome
    }

    /** Saves the message first and then sends it, so an app kill in between does not lose it. */
    suspend fun send(
        runtime: LiveGoatCoreClientRuntime,
        environmentId: String,
        rawThreadId: String,
        method: String,
        params: JSONObject,
        clientRequestId: String,
    ): Outcome {
        val entryId = "$ENTRY_PREFIX$clientRequestId"
        val bridge = runtime.bridge
        val saved = bridge.enqueueOutboxMessage(entryId, clientRequestId, environmentId, rawThreadId, params.toString(), runtime.clockMs())
        val outcome = when (val answer = runtime.performCanonicalRpc(environmentId, method, params, clientRequestId)) {
            is CoreValueResult.Success -> {
                if (saved) bridge.ackOutboxDelivered(clientRequestId, runtime.clockMs())
                Outcome.Delivered(answer.value)
            }
            is CoreValueResult.Failure -> if (saved && answer.isUnavailable && answer.errorCode != "revoked") {
                Outcome.Kept
            } else {
                if (saved) bridge.cancelOutboxEntry(entryId, runtime.clockMs())
                Outcome.Refused(answer)
            }
        }
        // Something else may have read the outbox during the call and still show the message as waiting.
        if (saved) runtime.refreshOutboxSnapshots()
        return outcome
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
