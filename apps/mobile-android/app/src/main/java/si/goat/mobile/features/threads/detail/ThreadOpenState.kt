package si.goat.mobile.features.threads.detail

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import si.goat.mobile.core.auth.HostConnectionSummary

/** Why a thread's newest messages are not here. Only [CONNECTION_LOST] and [NOTHING_SAVED] are about being offline. */
enum class ThreadLoadProblem {
    /** The connection works, and no answer came in time. */
    NO_ANSWER,
    CONNECTION_LOST,
    /** Offline, with no message on this phone. */
    NOTHING_SAVED,
    SIGN_IN,
    DELETED,
    HOST_ERROR,
}

/**
 * How the last load of one thread went. [isUnconfirmed]: what shows was saved on this phone and the computer has not sent it
 * since. [detail] is the technical reason, for Copy details only.
 */
internal data class ThreadOpenRecord(
    val savedAtMs: Long? = null,
    val isUnconfirmed: Boolean = false,
    val problem: ThreadLoadProblem? = null,
    val detail: String? = null,
)

/** Beside the thread's messages, so that a failed load never has to touch them. */
internal object ThreadOpenStore {
    private val records = MutableStateFlow<Map<String, ThreadOpenRecord>>(emptyMap())

    fun observe(scopedThreadId: String): Flow<ThreadOpenRecord?> = records.map { it[scopedThreadId] }.distinctUntilChanged()
    fun get(scopedThreadId: String): ThreadOpenRecord? = records.value[scopedThreadId]

    fun showsSaved(scopedThreadId: String, savedAtMs: Long?) = change(scopedThreadId) { it.copy(savedAtMs = savedAtMs, isUnconfirmed = true) }
    fun loading(scopedThreadId: String) = change(scopedThreadId) { it.copy(problem = null, detail = null) }
    fun confirmed(scopedThreadId: String, nowMs: Long) = change(scopedThreadId) { ThreadOpenRecord(savedAtMs = nowMs) }
    fun failed(scopedThreadId: String, problem: ThreadLoadProblem, detail: String) =
        change(scopedThreadId) { it.copy(problem = problem, detail = detail) }

    fun forget(scopedThreadId: String) = records.update { it - scopedThreadId }
    fun clearForTests() { records.value = emptyMap() }

    private fun change(id: String, next: (ThreadOpenRecord) -> ThreadOpenRecord) =
        records.update { it + (id to next(it[id] ?: ThreadOpenRecord())) }
}

/** Since when each computer is out of reach. A thread opened later must not count its five seconds from zero again. */
internal object ThreadLinkClock {
    private val downSince = ConcurrentHashMap<String, Long>()

    fun note(hosts: List<HostConnectionSummary>, nowMs: Long) = hosts.forEach { host ->
        if (host.isOnline) downSince.remove(host.id) else downSince.putIfAbsent(host.id, nowMs)
    }

    /** Null for a computer nothing is known about. */
    fun downSince(environmentId: String): Long? = downSince[environmentId]
    fun clearForTests() = downSince.clear()
}
