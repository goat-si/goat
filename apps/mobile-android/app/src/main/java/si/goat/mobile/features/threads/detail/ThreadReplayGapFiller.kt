package si.goat.mobile.features.threads.detail

import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import si.goat.mobile.core.ffi.RustBackfillMachineRef
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientActionsQueueBackfill
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.CoreValueResult

/** The lines a host left out of a resume that was too long to replay: `fromSeq` to `toSeq`, both included. */
internal data class ThreadReplayGap(val fromSeq: Long, val toSeq: Long) {
    companion object {
        fun of(caughtUp: JSONObject): ThreadReplayGap? = caughtUp.optJSONObject("replayGap")?.let { gap ->
            val from = gap.optLong("fromSeq", 0L)
            val to = gap.optLong("toSeq", 0L)
            if (from in 1L..to) ThreadReplayGap(from, to) else null
        }
    }
}

/**
 * Brings the left-out lines in, newest first, under the messages that already show. The thread stays readable and keeps
 * its place while this runs. The shared Rust client owns the gap: it issues each request, drops an answer it did not ask
 * for and widens the gap when another one opens, so this only asks for the next part until none is left. Without a connection
 * the gap waits for the next one. Parts that do not arrive over a working connection are read as pages of the thread instead, which
 * either close the gap or let go of the rows before it.
 */
internal object ThreadReplayGapFiller {
    private const val PAGE_LIMIT = 200
    private const val MAX_ATTEMPTS = 3
    private const val ANSWER_TIMEOUT_MS = 20_000L
    /** After a part that did not arrive. */
    private const val SMALL_PART_BYTES = 128 * 1024
    private val running = ConcurrentHashMap.newKeySet<String>()

    suspend fun fill(runtime: LiveGoatCoreClientRuntime, scopedThreadId: String, gap: ThreadReplayGap) {
        val scoped = runtime.resolveScopedThreadId(scopedThreadId)
        fun open() = runtime.frames.replayGapState(scoped.environmentId, scoped.threadId)
        // Without the native library nobody tracks the gap, and every answer is applied.
        val isOwned = open() != null
        var isSlow = false
        val isClosed = if (!isOwned) fillByRange(runtime, scopedThreadId, gap) else fillOnce(scopedThreadId, isOpen = { open()?.replayGap != null }) {
            loadNextPart(runtime, scoped, maxBytes = if (isSlow) SMALL_PART_BYTES else null).also { if (!it) isSlow = true }
        }
        // The Rust client widens a gap that is being filled, so with it all of them are closed now.
        if (isClosed == true) {
            if (isOwned) runtime.outboxSync.closeFilledGaps(scoped.compositeId) else runtime.outboxSync.closeGap(scoped.compositeId, gap.fromSeq - 1, gap.toSeq + 1)
        }
        if (isClosed != false) return
        if (isOwned && runtime.resolveAttachedSocket(runtime.resolveTransportAndMachine(scoped.environmentId.ifBlank { null }).first) == null) return
        val left = if (isOwned) open()?.replayGap?.let { ThreadReplayGap(it.fromSeq, it.toSeq) } ?: return else gap
        runtime.frames.threadFrames.forgetReplayGap(scoped)
        // The rows were replaced meanwhile and begin after the gap, so the older pages bring these lines too.
        if ((runtime.outboxSync.older.oldestSeq[scoped.compositeId] ?: 0L) > left.toSeq) return
        runtime.outboxSync.openLoader.attach(runtime)
        runtime.frames.coverage.gapStaysOpen(scoped.compositeId, after = left.fromSeq - 1, before = left.toSeq + 1)
    }

    /** True once the gap is closed. [loadNext] is false when a part did not arrive. */
    internal suspend fun fillOwned(scopedThreadId: String, isOpen: () -> Boolean, loadNext: suspend () -> Boolean): Boolean =
        fillOnce(scopedThreadId, isOpen, loadNext) == true

    /** Null when the same gap is being filled already. */
    private suspend fun fillOnce(scopedThreadId: String, isOpen: () -> Boolean, loadNext: suspend () -> Boolean): Boolean? {
        if (!running.add(scopedThreadId)) return null
        try {
            var failures = 0
            while (isOpen()) {
                if (loadNext()) {
                    failures = 0
                } else {
                    failures += 1
                    if (failures >= MAX_ATTEMPTS) return false
                    delay(1_000L * failures)
                }
            }
            return true
        } finally {
            running.remove(scopedThreadId)
        }
    }

    private suspend fun loadNextPart(runtime: LiveGoatCoreClientRuntime, scoped: HostScopedThreadId, maxBytes: Int?): Boolean {
        val (transport, machineRef) = runtime.resolveTransportAndMachine(scoped.environmentId.ifBlank { null })
        val socket = runtime.resolveAttachedSocket(transport) ?: return false
        val frames = runtime.frames
        val reqId = "bf-${UUID.randomUUID()}"
        val machine = machineRef?.let { RustBackfillMachineRef(it.optString("nodeId"), it.optString("name")) }
        // Null while another part is on its way.
        val command = frames.beginHistoryBackfill(scoped.environmentId, scoped.threadId, reqId, machine, limit = PAGE_LIMIT, maxBytes = maxBytes) ?: return false
        val waiter = frames.registerBackfillWaiter(reqId, scoped.environmentId, scoped.compositeId)
        var arrived = false
        try {
            runtime.bridge.sendRawTextFrame(socket.socketId, command.wireJson)
            withTimeoutOrNull(ANSWER_TIMEOUT_MS) {
                val oldest = waiter.await()
                arrived = true
                if (oldest != null) runtime.recordOldestLoadedSeq(scoped.compositeId, oldest)
            }
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (error: Exception) {
            GoatCoreLog.w("Replay gap part failed: ${error::class.simpleName}")
        } finally {
            if (!arrived) frames.failHistoryBackfill(scoped.environmentId, scoped.threadId, reqId, "no answer")
            frames.removeBackfillWaiter(reqId)
        }
        return arrived
    }

    private suspend fun fillByRange(runtime: LiveGoatCoreClientRuntime, scopedThreadId: String, gap: ThreadReplayGap): Boolean? {
        val calls = LiveGoatCoreClientActionsQueueBackfill(runtime)
        var before = gap.toSeq + 1
        return fillOnce(scopedThreadId, isOpen = { before > gap.fromSeq }) {
            when (val page = calls.backfillHistory(scopedThreadId, gap.fromSeq, before, PAGE_LIMIT)) {
                is CoreValueResult.Failure -> false
                is CoreValueResult.Success -> {
                    val next = if (page.value.hasMore) page.value.nextBeforeSeq ?: page.value.minSeq else null
                    before = next?.takeIf { it < before } ?: gap.fromSeq
                    true
                }
            }
        }
    }
}
