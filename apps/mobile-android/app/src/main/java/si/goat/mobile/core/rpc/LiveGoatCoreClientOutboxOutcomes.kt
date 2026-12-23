package si.goat.mobile.core.rpc

import kotlinx.coroutines.CoroutineStart
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.NativeOutboxEntryRecord
import si.goat.mobile.core.ffi.NativeOutboxKind
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.OutboxStatus

/** The code of a request that left the phone and got no answer: the computer may have done it. */
internal const val RPC_OUTCOME_UNKNOWN = "outcome_unknown"

/** What the outbox records for a saved entry the computer did not confirm. */
internal data class OutboxFailure(val error: String, val isRefusal: Boolean)

internal object OutboxOutcomes {
    /** The core reads this ending as "nobody knows" (outbox_delivery/uncertain.rs) and holds the message for Check, Resend or Discard. */
    const val NO_ANSWER = "no answer before delivery ack"

    /** How every text of the core ends that says so. */
    const val UNANSWERED = "before delivery ack"
    private const val TOMBSTONE = "tombstone floor"
    private val UNKNOWN = setOf(RPC_OUTCOME_UNKNOWN, "unknown_outcome")

    /** The hub answered, and says that it did not reach the computer behind it (goat2-host-peer rpc.rs, remote_dispatch). */
    private val UNREACHED = setOf("peer_unreachable", "remote_unreachable")

    /**
     * [wasSent] is false when a step before the message failed, so the message itself never left.
     *
     * An answer to a request has no row to send it again from, so only a computer that decided against it may end it.
     */
    fun of(kind: NativeOutboxKind, failure: CoreValueResult.Failure, wasSent: Boolean): OutboxFailure = when {
        wasSent && failure.errorCode in UNKNOWN -> OutboxFailure(NO_ANSWER, isRefusal = false)
        kind == NativeOutboxKind.OFFLINE_APPROVAL && failure.errorCode in UNREACHED -> OutboxFailure(failure.message, isRefusal = false)
        else -> OutboxFailure(failure.message, isRefusal = !failure.isUnavailable)
    }

    /** Given before its computer was paired again. The core never sends it. */
    fun isStaleAnswer(entry: NativeOutboxEntryRecord): Boolean = entry.lastError?.contains(TOMBSTONE) == true
}

/**
 * The core gives up on an answer after five attempts, about 15 seconds, and a computer can be away for longer. This tries
 * a waiting answer again every minute while its connection lasts, as iOS does.
 */
internal class SavedAnswerRetry(private val waitMs: Long = 60_000L) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private val timers = ConcurrentHashMap<String, Job>()

    fun arm(environmentId: String, isWaiting: Boolean, retry: suspend () -> Unit) {
        if (!isWaiting) {
            timers.remove(environmentId)?.cancel()
            return
        }
        // The newest round knows the connection that is open now, so its timer takes the place of an older one.
        val timer = scope.launch(start = CoroutineStart.LAZY) {
            delay(waitMs)
            // Out of the map first: the round that starts here arms the next timer, and must not cancel this one.
            coroutineContext[Job]?.let { timers.remove(environmentId, it) }
            runCatching { retry() }.onFailure { GoatCoreLog.w("A saved answer was not sent again env=$environmentId", it) }
        }
        timers.put(environmentId, timer)?.cancel()
        timer.start()
    }
}

/**
 * Remembers what the outbox held. A read that fails says nothing about the messages in it, so the last list stands until
 * the next read works.
 */
internal class OutboxReadMemory {
    private val entries = LinkedHashMap<String, NativeOutboxEntryRecord>()

    fun read(environmentId: String?, load: () -> List<NativeOutboxEntryRecord>): List<NativeOutboxEntryRecord> = synchronized(entries) {
        val loaded = runCatching(load)
        loaded.onSuccess { fresh ->
            entries.values.removeAll { environmentId == null || it.environmentId == environmentId }
            fresh.associateByTo(entries) { it.entryId }
            lastReadFailed = false
            return fresh
        }
        lastReadFailed = true
        GoatCoreLog.w("The outbox could not be read; the last known list stays: ${loaded.exceptionOrNull()?.javaClass?.simpleName}")
        entries.values.filter { environmentId == null || it.environmentId == environmentId }
    }

    /** An entry that was delivered or removed since the last read. */
    fun forget(isGone: (NativeOutboxEntryRecord) -> Boolean) = synchronized(entries) { entries.values.removeAll(isGone); Unit }

    companion object {
        /** Nothing may be settled or cleaned up by a list that could not be read. */
        @Volatile var lastReadFailed: Boolean = false
            internal set
    }
}

/** Exhausted answers go back into the queue under the same request id, which the computer takes only once. */
internal fun requeueAnswer(bridge: NativeClientBridge, entry: NativeOutboxEntryRecord, nowMs: Long): Boolean =
    entry.kind == NativeOutboxKind.OFFLINE_APPROVAL && entry.status == OutboxStatus.FAILED && bridge.retryOutboxEntry(entry.entryId, nowMs)
