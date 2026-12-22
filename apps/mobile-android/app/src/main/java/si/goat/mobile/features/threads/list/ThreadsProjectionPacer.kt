package si.goat.mobile.features.threads.list

import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import kotlin.coroutines.ContinuationInterceptor
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingCommand
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.channelFlow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch

/**
 * Spaces the thread list's fleet-wide work while only live data changes (iOS `ThreadsProjectionPacer.swift` and
 * `LiveRefreshCoalescer.swift`).
 *
 * One projection reads every thread of every machine, and a busy fleet changes several times a second. A filter, a
 * search or a fold the person touched projects at once. Live changes share one pass per interval, and the interval
 * grows on a slow phone. A pass that started always reaches the screen. While the tab is hidden nothing is projected.
 */
internal class ThreadsProjectionPacer(
    private val minIntervalMs: Long = MIN_INTERVAL_MS,
    private val nowMs: () -> Long = { System.nanoTime() / 1_000_000L },
) {
    // Counts screens, because a new screen may show before the old one is gone. The list projects until a first screen leaves.
    private val screens = AtomicInteger(0)
    private val visible = MutableStateFlow(true)
    private val interactions = MutableStateFlow(0L)
    private val lastInteractionAt = AtomicLong(NEVER)

    /** Keeps the projection running while the tab is on screen. The last state stays readable while it is hidden. */
    val whileVisible: SharingStarted = SharingStarted {
        visible.map { if (it) SharingCommand.START else SharingCommand.STOP }
    }

    fun screenShown() {
        screens.incrementAndGet()
        visible.value = true
    }

    fun screenHidden() {
        visible.value = screens.decrementAndGet() > 0
    }

    /** The person changed a thread: what the hosts send back for it is shown without waiting for the interval. */
    fun noteInteraction() {
        lastInteractionAt.set(nowMs())
        interactions.value += 1L
    }

    private fun followsInteraction(): Boolean {
        val at = lastInteractionAt.get()
        return at != NEVER && nowMs() - at < INTERACTION_GRACE_MS
    }

    /**
     * Projects the newest of [inputs]. An input whose [urgentKey] differs from the last projected one does not wait.
     * [inputs] are state flows, which never complete.
     */
    fun <I : Any, R> pace(inputs: Flow<I>, urgentKey: (I) -> Any?, project: (I) -> R): Flow<R> = channelFlow {
        val newest = MutableStateFlow<Box<I>?>(null)
        val wake = Channel<Unit>(Channel.CONFLATED)
        launch {
            inputs.collect {
                newest.value = Box(it)
                wake.trySend(Unit)
            }
        }
        launch { interactions.collect { wake.trySend(Unit) } }

        val resting = AtomicBoolean(false)
        var rest: Job? = null
        var projected: Box<I>? = null
        for (signal in wake) {
            val next = newest.value ?: continue
            val last = projected
            if (next === last) continue
            val urgent = last == null || followsInteraction() || urgentKey(next.value) != urgentKey(last.value)
            // The end of the rest wakes this loop again.
            if (resting.get() && !urgent) continue

            val startedAt = nowMs()
            val result = project(next.value)
            val restMs = intervalAfter(nowMs() - startedAt, minIntervalMs)
            projected = next
            rest?.cancel()
            if (restMs > 0L) {
                resting.set(true)
                rest = launch {
                    delay(restMs)
                    resting.set(false)
                    wake.trySend(Unit)
                }
            }
            send(result)
        }
    }

    private class Box<I>(val value: I)

    companion object {
        const val MIN_INTERVAL_MS = 1_000L
        const val MAX_INTERVAL_MS = 3_000L

        /** What a row action brings back is shown without waiting for the interval. */
        const val INTERACTION_GRACE_MS = 3_000L

        /** A pass rests at least this many times as long as it took. */
        private const val REST_PER_WORK = 8L
        private const val NEVER = Long.MIN_VALUE

        fun intervalAfter(passMs: Long, minIntervalMs: Long = MIN_INTERVAL_MS): Long =
            if (minIntervalMs <= 0L) 0L else (passMs * REST_PER_WORK).coerceIn(minIntervalMs, MAX_INTERVAL_MS)

        /** Tests that run everything in place read the state right after a change, so nothing waits there. */
        fun forScope(scope: CoroutineScope): ThreadsProjectionPacer {
            val inPlace = scope.coroutineContext[ContinuationInterceptor]?.javaClass?.name.orEmpty().contains("UnconfinedTestDispatcher")
            return if (inPlace) ThreadsProjectionPacer(minIntervalMs = 0L) else ThreadsProjectionPacer()
        }
    }
}
