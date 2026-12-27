package si.goat.mobile.features.bots

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.features.threads.detail.isDeliveryUnconfirmed
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.bots.chat.GoatBotComposerTarget
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotUserAttachment
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.ComposerAttachment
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

    /** Pauses after passes that delivered nothing. The last one repeats until the core gives the message up as failed. */
    private val RETRY_PAUSES_MS = longArrayOf(500L, 1_000L, 2_000L, 4_000L, 8_000L)
    private const val BACKGROUND_PAUSE_MS = 30_000L
    private val drains = ConcurrentHashMap<Pair<LiveGoatCoreClientRuntime, String>, Job>()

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
            is CoreActionResult.QueuedOffline, is CoreActionResult.Unavailable -> {
                // An entry that is gone was delivered by another pass or taken back. Only the host's copy can tell, so no
                // sent row is added here.
                drain(runtime, environmentId)
                Outcome.Kept
            }
        }
    }

    fun isWaiting(runtime: LiveGoatCoreClientRuntime, entryId: String): Boolean = runtime.bridge.listOutboxEntries(null).any { it.entryId == entryId }

    /**
     * Sends what waits for a connected computer. One pass of the outbox takes only the oldest message of each thread, so
     * this goes on until nothing is left. It starts when a computer reports in, after a send it did not answer, and after
     * a failed message was retried or removed.
     */
    fun drain(runtime: LiveGoatCoreClientRuntime, environmentId: String) {
        if (sendable(runtime, environmentId).isEmpty()) return
        val key = runtime to environmentId
        // Started only after it is registered, so a second caller never runs next to it.
        val job = runtime.scope.launch(start = CoroutineStart.LAZY) { drainNow(runtime, environmentId) }
        job.invokeOnCompletion { failure ->
            // A message saved while this drain was ending found it still registered, so look once more.
            if (drains.remove(key, job) && failure == null && runtime.resolveAttachedSocket(environmentId) != null) drain(runtime, environmentId)
        }
        if (drains.putIfAbsent(key, job) == null) job.start() else job.cancel()
    }

    private suspend fun drainNow(runtime: LiveGoatCoreClientRuntime, environmentId: String) {
        var idlePasses = 0
        while (true) {
            val before = sendable(runtime, environmentId)
            val attached = runtime.resolveAttachedSocket(environmentId)
            if (before.isEmpty() || attached == null) return
            runtime.dispatchReadyOutbox(attached, targetClientRequestId = null, targetEntryId = null)
            if (sendable(runtime, environmentId).containsAll(before)) {
                val pauseMs = RETRY_PAUSES_MS[idlePasses.coerceAtMost(RETRY_PAUSES_MS.lastIndex)]
                delay(if (runtime.reconnect.isForeground()) pauseMs else BACKGROUND_PAUSE_MS)
                idlePasses += 1
            } else {
                idlePasses = 0
            }
        }
    }

    /** Drains the computer that carries [threadId], which for a relayed Hub is the paired one. */
    fun drainThread(runtime: LiveGoatCoreClientRuntime, threadId: String) {
        val environmentId = runtime.resolveScopedThreadId(threadId).environmentId
        drain(runtime, runtime.resolveTransportAndMachine(environmentId).first ?: environmentId)
    }

    /** Waiting messages, without those that an earlier message of their thread holds back: one that failed, or one nobody confirmed. */
    private fun sendable(runtime: LiveGoatCoreClientRuntime, environmentId: String): Set<String> =
        runtime.bridge.listOutboxEntries(environmentId).groupBy { it.threadId }.values
            .filter { it.first().status != OutboxStatus.FAILED && !isDeliveryUnconfirmed(it.first().lastError) }
            .flatMapTo(HashSet()) { thread -> thread.map { it.entryId }.filter { it.startsWith(ENTRY_PREFIX) } }

    /** Messages the host holds until the turn ends, then those this phone could not deliver yet. */
    fun waiting(scopedThreadId: String, thread: ThreadDetailSnapshot?): List<OutboxMessageItem> = ServerQueueAndHoldStore.mergeOutbox(
        // A child report or a board wake also waits for the turn, but the person did not write it. The computer's queue never
        // holds an "outbox-" id (ThreadControlCoordinator.isServerQueuedInputId), so no local entry, nor its files, is dropped.
        ServerQueueAndHoldStore.serverQueuedFor(scopedThreadId).filterNot { it.isInternalDelivery },
        thread?.outbox.orEmpty().filter { it.id.startsWith(ENTRY_PREFIX) },
    )

    /** The phone's address of a file: by id, else by position when both lists hold the same files. */
    private fun localCopyFor(id: String, index: Int, localFiles: List<ComposerAttachment>, sameFiles: Boolean): String? =
        (localFiles.firstOrNull { it.id == id } ?: localFiles.getOrNull(index)?.takeIf { sameFiles })
            ?.uriString?.takeIf(String::isNotBlank)

    /** Marks the transcript rows of waiting messages, and adds a row for one the transcript does not have yet. */
    fun project(entries: MutableList<GoatBotEntry>, waiting: List<OutboxMessageItem>, nowMs: Long) {
        if (firstSeenMs.size > MAX_KNOWN_TIMES) firstSeenMs.clear()
        for (item in waiting) {
            val delivery = when {
                item.status == OutboxStatus.SENDING -> GoatBotDelivery.SENDING
                // Nobody confirmed it, so it waits for the person: Retry sends it under its own request id, which the host knows.
                item.status == OutboxStatus.FAILED || isDeliveryUnconfirmed(item) -> GoatBotDelivery.FAILED
                else -> GoatBotDelivery.QUEUED
            }
            val at = entries.indexOfFirst { it is GoatBotEntry.User && it.id == item.id }
            val routedTo = item.routedBotId?.let { GoatBotComposerTarget(it, item.routedBotName ?: it) }
            if (at >= 0) {
                val row = entries[at] as GoatBotEntry.User
                entries[at] = row.copy(
                    delivery = delivery,
                    routedTo = routedTo,
                    attachments = withLocalCopies(row.attachments, item.attachments),
                )
            } else {
                entries += GoatBotEntry.User(
                    id = item.id,
                    text = item.text,
                    createdAtMillis = firstSeenMs.getOrPut(item.id) { nowMs },
                    delivery = delivery,
                    attachments = item.attachments.map(LiveGoatBotParityCalls::userAttachment),
                    routedTo = routedTo,
                    quote = item.quote,
                    hostMessageId = item.hostMessageId,
                )
            }
        }
    }

    /**
     * A waiting message's row can come from the computer's queue while this phone still holds the files. Each file then keeps
     * the phone's address, so its preview reads the phone's copy: by id, else by position when both list the same files.
     */
    internal fun withLocalCopies(rowFiles: List<GoatBotUserAttachment>, waitingFiles: List<ComposerAttachment>): List<GoatBotUserAttachment> {
        if (waitingFiles.none { !it.uriString.isNullOrBlank() }) return rowFiles
        if (rowFiles.isEmpty()) return waitingFiles.map(LiveGoatBotParityCalls::userAttachment)
        val sameFiles = rowFiles.size == waitingFiles.size
        return rowFiles.mapIndexed { index, file ->
            if (file.localUri != null) return@mapIndexed file
            localCopyFor(file.id, index, waitingFiles, sameFiles)?.let { file.copy(localUri = it) } ?: file
        }
    }
}
