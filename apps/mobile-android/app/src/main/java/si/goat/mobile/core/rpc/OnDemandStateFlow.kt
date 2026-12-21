package si.goat.mobile.core.rpc

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalForInheritanceCoroutinesApi
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.FlowCollector
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.onCompletion
import kotlinx.coroutines.flow.onEach
import kotlinx.coroutines.flow.shareIn
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference

/**
 * [StateFlow] backed by [SharingStarted.WhileSubscribed] with `replayExpirationMillis = 0L` so
 * off-screen derived flows burn zero background CPU when unsubscribed, never flash stale
 * `initialValue` on resubscribe, and still serve fresh on-demand snapshots from `.value`.
 */
@OptIn(ExperimentalForInheritanceCoroutinesApi::class)
internal fun <T> Flow<T>.stateInWhileSubscribedOnDemand(
    scope: CoroutineScope,
    @Suppress("UNUSED_PARAMETER") initialValue: T,
    stopTimeoutMillis: Long = DEFAULT_WHILE_SUBSCRIBED_STOP_TIMEOUT_MS,
    computeOnDemand: () -> T,
): StateFlow<T> {
    val activeCollectors = AtomicInteger(0)
    val latestValue = AtomicReference<Any?>(UNSET_SENTINEL)
    val upstream = this
        .distinctUntilChanged()
        .onEach { latestValue.set(it) }
        .onCompletion { latestValue.set(UNSET_SENTINEL) }
        .shareIn(
            scope = scope,
            started = SharingStarted.WhileSubscribed(
                stopTimeoutMillis = stopTimeoutMillis,
                replayExpirationMillis = 0L,
            ),
            replay = 1,
        )

    return object : StateFlow<T> {
        @Suppress("UNCHECKED_CAST")
        override val value: T
            get() {
                if (activeCollectors.get() > 0) {
                    val cached = latestValue.get()
                    if (cached !== UNSET_SENTINEL) return cached as T
                }
                return computeOnDemand()
            }

        override val replayCache: List<T>
            get() = listOf(value)

        override suspend fun collect(collector: FlowCollector<T>): Nothing {
            activeCollectors.incrementAndGet()
            try {
                upstream.collect(collector)
            } finally {
                activeCollectors.decrementAndGet()
            }
        }
    }
}

/**
 * [StateFlow] whose synchronous [value] always reflects the latest atomic snapshot without forcing
 * a redundant second flow emission when a sibling flow (`workspaceFlow`) already emitted the flush.
 */
@OptIn(ExperimentalForInheritanceCoroutinesApi::class)
internal class CoalescedSignalStateFlow<T>(
    private val readValue: () -> T,
) : StateFlow<T> {
    private val signalGen = MutableStateFlow(0L)

    override val value: T
        get() = readValue()

    override val replayCache: List<T>
        get() = listOf(readValue())

    override suspend fun collect(collector: FlowCollector<T>): Nothing {
        signalGen.collect { collector.emit(readValue()) }
    }

    fun notifyChanged() {
        signalGen.value += 1L
    }
}

private val UNSET_SENTINEL = Any()
internal const val DEFAULT_WHILE_SUBSCRIBED_STOP_TIMEOUT_MS: Long = 5_000L
