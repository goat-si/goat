package si.goat.mobile.core.rpc

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectWorkflowRunUniFfi
import si.goat.mobile.core.ffi.RustLiveWork
import si.goat.mobile.core.ffi.RustLiveWorkReader

/** The native subagents and workflows that run now in one thread. [hiddenCount] tasks are left out of [items]. */
internal data class ThreadLiveWork(val items: List<RustLiveWork> = emptyList(), val hiddenCount: Int = 0) {
    val isEmpty: Boolean get() = items.isEmpty() && hiddenCount == 0
}

/** Feeds `thread_live_work` to the core, one reader per open thread. The core decides which frames count. */
internal class LiveThreadWorkStore(private val makeReader: () -> RustLiveWorkReader = DirectWorkflowRunUniFfi::liveWork) {
    private class Entry(val transportId: String, val reader: RustLiveWorkReader)

    private val lock = Any()
    private val entries = LinkedHashMap<String, Entry>()
    private val _work = MutableStateFlow<Map<String, ThreadLiveWork>>(emptyMap())

    /** By host-scoped thread id. A thread without running work has no entry. */
    val work: StateFlow<Map<String, ThreadLiveWork>> = _work.asStateFlow()

    /** `thread_caught_up`: the host sends its running work after it, and nothing when nothing runs. */
    fun caughtUp(transportId: String, scopedId: String, root: JSONObject) {
        val subId = if (root.isNull("subId")) return else root.optString("subId")
        synchronized(lock) {
            val reader = entries.remove(scopedId)?.reader ?: makeReader()
            reader.subscribed(subId)
            entries[scopedId] = Entry(transportId, reader)
            while (entries.size > MAX_THREADS) entries.keys.first().let { oldest -> entries.remove(oldest); _work.update { it - oldest } }
            _work.update { it - scopedId }
        }
    }

    fun apply(scopedId: String, rawJson: String) {
        synchronized(lock) {
            val reader = entries[scopedId]?.reader ?: return
            if (!reader.applyFrameJson(rawJson)) return
            val now = ThreadLiveWork(reader.items(), reader.hiddenCount())
            _work.update { if (now.isEmpty) it - scopedId else it + (scopedId to now) }
        }
    }

    /** The connection ended, so nothing says any more what runs. */
    fun disconnected(transportId: String) {
        synchronized(lock) {
            val gone = entries.filterValues { it.transportId == transportId }.keys.toSet()
            entries.keys.removeAll(gone)
            _work.update { it - gone }
        }
    }

    companion object {
        private const val MAX_THREADS = 64
        val shared = LiveThreadWorkStore()
    }
}
