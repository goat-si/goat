package si.goat.mobile.core.rpc

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalForInheritanceCoroutinesApi
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.FlowCollector
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.onCompletion
import kotlinx.coroutines.flow.onEach
import kotlinx.coroutines.flow.stateIn
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

/**
 * [StateFlow] backed by [SharingStarted.WhileSubscribed] so off-screen derived flows burn zero
 * background CPU when unsubscribed while synchronous `.value` callers still observe a fresh
 * on-demand snapshot.
 */
@OptIn(ExperimentalForInheritanceCoroutinesApi::class)
internal fun <T> Flow<T>.stateInWhileSubscribedOnDemand(
    scope: CoroutineScope,
    initialValue: T,
    stopTimeoutMillis: Long = DEFAULT_WHILE_SUBSCRIBED_STOP_TIMEOUT_MS,
    computeOnDemand: () -> T,
): StateFlow<T> {
    val activeCollectors = AtomicInteger(0)
    val upstreamLive = AtomicBoolean(false)
    val upstream = this
        .onEach { upstreamLive.set(true) }
        .onCompletion { upstreamLive.set(false) }
        .stateIn(scope, SharingStarted.WhileSubscribed(stopTimeoutMillis), initialValue)

    return object : StateFlow<T> {
        override val value: T
            get() = if (activeCollectors.get() > 0 && upstreamLive.get()) upstream.value else computeOnDemand()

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

internal const val DEFAULT_WHILE_SUBSCRIBED_STOP_TIMEOUT_MS: Long = 5_000L
