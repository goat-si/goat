package si.goat.mobile.core.rpc

import java.util.IdentityHashMap
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.ExperimentalForInheritanceCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.flow.FlowCollector
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.core.models.ThreadSummary

/**
 * Whether a screen shows the whole thread list. The list reads its metadata only while it is on screen. Two others read
 * it too: the parts of an open thread, which says that it covers the list while it fills the window, and the thread's
 * session, which goes on reading under other pages and in the background and is not counted.
 */
internal class ThreadListVisibility(private val onShown: () -> Unit) {
    private val lock = Any()
    private val readers = IdentityHashMap<Any, Job?>()
    private val sessions = IdentityHashMap<Job, Unit>()
    private var covers = 0

    val isHidden: Boolean get() = synchronized(lock) { hiddenLocked() }

    /** A screen covers the list until the result is closed. */
    fun cover(): AutoCloseable {
        change { covers += 1 }
        val open = AtomicBoolean(true)
        return AutoCloseable { if (open.compareAndSet(true, false)) change { covers -= 1 } }
    }

    /** Reads that belong to [session], a thread's, do not show the list. This holds until the session ends. */
    fun doNotCount(session: Job) {
        val added = synchronized(lock) { sessions.put(session, Unit) == null }
        if (added) session.invokeOnCompletion { change { sessions.remove(session) } }
    }

    /** [flow], counting its collectors as readers of the list. */
    @OptIn(ExperimentalForInheritanceCoroutinesApi::class)
    fun <T> counted(flow: StateFlow<T>): StateFlow<T> = object : StateFlow<T> {
        override val value: T get() = flow.value
        override val replayCache: List<T> get() = flow.replayCache
        override suspend fun collect(collector: FlowCollector<T>): Nothing {
            val reader = Any()
            val job = currentCoroutineContext()[Job]
            change { readers[reader] = job }
            try { flow.collect(collector) } finally { change { readers.remove(reader) } }
        }
    }

    private fun hiddenLocked() = covers > 0 || readers.values.none(::countsLocked)

    @OptIn(ExperimentalCoroutinesApi::class)
    private fun countsLocked(reader: Job?): Boolean = sessions.isEmpty() || generateSequence(reader) { it.parent }.none(sessions::containsKey)

    private inline fun change(update: () -> Unit) {
        val shown = synchronized(lock) {
            val before = hiddenLocked()
            update()
            before && !hiddenLocked()
        }
        if (shown) onShown()
    }
}

/** The order of the thread list: pinned first, then the latest. */
internal class ThreadListOrder {
    private var input: List<ThreadSummary> = emptyList()
    private var positions: Array<Int> = emptyArray()
    private var ordered: List<ThreadSummary> = emptyList()

    /** Passes that had to sort. The others kept the order they had. */
    val sortCount = AtomicLong(0L)

    @Synchronized
    fun order(cards: List<ThreadSummary>): List<ThreadSummary> {
        if (hasSameKeys(cards)) {
            if (cards.indices.all { cards[it] === input[it] }) return ordered
        } else {
            sortCount.incrementAndGet()
            positions = Array(cards.size) { it }.also { all -> all.sortWith { a, b -> COMPARATOR.compare(cards[a], cards[b]) } }
        }
        input = cards
        ordered = positions.map { cards[it] }
        return ordered
    }

    private fun hasSameKeys(cards: List<ThreadSummary>): Boolean = cards.size == input.size && cards.indices.all {
        val next = cards[it]; val last = input[it]
        next === last || (next.id == last.id && COMPARATOR.compare(next, last) == 0)
    }

    companion object {
        private val COMPARATOR = compareByDescending<ThreadSummary> { it.isPinned }.thenByDescending { it.updatedEpochMs }

        /** [threads] with [cards] put in or replaced, each where its keys belong. The same list when nothing differs. */
        fun place(threads: List<ThreadSummary>, cards: Collection<ThreadSummary>): List<ThreadSummary> {
            var next: ArrayList<ThreadSummary>? = null
            for (card in cards) {
                val current = next ?: threads
                val at = current.indexOfFirst { it.id == card.id }
                if (at >= 0 && current[at] == card) continue
                val out = next ?: ArrayList(threads).also { next = it }
                if (at >= 0 && COMPARATOR.compare(out[at], card) == 0) { out[at] = card; continue }
                if (at >= 0) out.removeAt(at)
                val before = out.indexOfFirst { COMPARATOR.compare(it, card) > 0 }
                if (before < 0) out.add(card) else out.add(before, card)
            }
            return next ?: threads
        }
    }
}
