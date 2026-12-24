package si.goat.mobile.features.threads.detail

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.threads.resolveLiveThreadRuntime

/**
 * Threads whose newest messages are on their way while the screen already shows saved ones. The first load has its own
 * state; this one lets the header say "Syncing messages…" over a readable thread.
 */
internal object ThreadSyncStore {
    private const val OPEN_STARTS_WITHIN_MS = 1_000L
    private val pending = MutableStateFlow<Map<String, Int>>(emptyMap())

    fun observe(scopedThreadId: String): Flow<Boolean> = pending.map { scopedThreadId in it }.distinctUntilChanged()

    fun isSyncing(scopedThreadId: String): Boolean = scopedThreadId in pending.value

    /** Returns once the thread's newest page arrived or failed. Everything else a thread screen reads can wait behind it. */
    suspend fun awaitFirstPage(scopedThreadId: String, coreClient: GoatCoreClient) {
        val live = resolveLiveThreadRuntime(coreClient)
        if (live != null && live.isConnected(HostScopedThreadId.parse(scopedThreadId).environmentId) && live.outboxSync.needsPage(scopedThreadId)) {
            // The app opens a thread a moment after its screen appears.
            withTimeoutOrNull(OPEN_STARTS_WITHIN_MS) { pending.first { scopedThreadId in it } }
        }
        pending.first { scopedThreadId !in it }
    }

    /** Runs [load] in [scope]. The thread counts as syncing before this returns, so a refresh can wait for the end. */
    fun launchTracked(scope: CoroutineScope, scopedThreadId: String, load: suspend () -> Unit): Job {
        pending.update { it + (scopedThreadId to (it[scopedThreadId] ?: 0) + 1) }
        val job = scope.launch { load() }
        job.invokeOnCompletion {
            pending.update { counts ->
                val left = (counts[scopedThreadId] ?: 1) - 1
                if (left <= 0) counts - scopedThreadId else counts + (scopedThreadId to left)
            }
        }
        return job
    }
}
