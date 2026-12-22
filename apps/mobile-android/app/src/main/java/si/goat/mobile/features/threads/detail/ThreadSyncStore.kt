package si.goat.mobile.features.threads.detail

import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update

/**
 * Threads whose newest messages are on their way while the screen already shows saved ones. The first load has its own
 * state; this one lets the header say "Syncing messages…" over a readable thread.
 */
internal object ThreadSyncStore {
    private val pending = MutableStateFlow<Map<String, Int>>(emptyMap())

    fun observe(scopedThreadId: String): Flow<Boolean> = pending.map { scopedThreadId in it }.distinctUntilChanged()

    fun isSyncing(scopedThreadId: String): Boolean = scopedThreadId in pending.value

    suspend fun track(scopedThreadId: String, load: suspend () -> Unit) {
        pending.update { it + (scopedThreadId to (it[scopedThreadId] ?: 0) + 1) }
        try {
            load()
        } finally {
            pending.update { counts ->
                val left = (counts[scopedThreadId] ?: 1) - 1
                if (left <= 0) counts - scopedThreadId else counts + (scopedThreadId to left)
            }
        }
    }
}
