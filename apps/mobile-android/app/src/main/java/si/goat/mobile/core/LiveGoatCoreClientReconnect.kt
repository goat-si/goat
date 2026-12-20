package si.goat.mobile.core

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import java.util.concurrent.ConcurrentHashMap
import kotlin.coroutines.coroutineContext

/**
 * Continuous exponential-backoff reconnect coordinator for [LiveGoatCoreClientRuntime]
 * (1:1 parity with iOS `#6715` `LiveGoatCoreClient+Reconnect.swift`).
 *
 * - Retries indefinitely on non-revoked drops (`4404`, `1006`, pending dial failure) using
 *   exponential backoff (`1s -> 2s -> 4s -> 8s -> 16s -> 30s` cap) until connected, revoked
 *   (`4401`), or explicitly disconnected by the user.
 * - Stops immediately on `4401` (`unlisted`) so revoked devices stay in `AuthExpired` until
 *   explicitly re-paired or manually retried.
 * - Supports immediate foreground / network-available retry for all offline non-revoked hosts.
 */
internal class LiveGoatCoreClientReconnect(
    private val scope: CoroutineScope,
    private val hostLookup: (String) -> PersistedPairedHost?,
    private val allHostsProvider: () -> List<PersistedPairedHost>,
    private val isConnected: (String) -> Boolean,
    private val hasPendingSocket: (String) -> Boolean,
    private val reconnectHost: (PersistedPairedHost) -> Unit,
    private val baseDelayMs: Long = DEFAULT_BASE_DELAY_MS,
    private val maxDelayMs: Long = DEFAULT_MAX_DELAY_MS,
    private val dialLock: (String) -> Any = { it },
) {
    private val userDisconnectedEnvs = ConcurrentHashMap.newKeySet<String>()
    private val revokedEnvs = ConcurrentHashMap.newKeySet<String>()
    private val reconnectJobs = ConcurrentHashMap<String, Job>()
    private val reconnectAttempts = ConcurrentHashMap<String, Int>()

    @Volatile private var foreground = true

    fun setForeground(active: Boolean) {
        foreground = active
        if (!active) reconnectJobs.keys.toList().forEach(::cancelPendingTimer)
    }

    private fun eligible(id: String) =
        foreground && !isConnected(id) && !isRevoked(id) && !isUserDisconnected(id)

    private fun retry(id: String) = synchronized(dialLock(id)) {
        val host = hostLookup(id) ?: return
        if (!eligible(id)) return
        try {
            reconnectHost(host)
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            GoatCoreLog.w("Automatic reconnect failed")
            scheduleBackoffIfEligible(id)
        }
    }

    fun markUserDisconnected(environmentId: String) = synchronized(dialLock(environmentId)) {
        userDisconnectedEnvs.add(environmentId)
        resetBackoff(environmentId)
    }

    fun clearUserDisconnected(environmentId: String) {
        userDisconnectedEnvs.remove(environmentId)
        revokedEnvs.remove(environmentId)
        resetBackoff(environmentId)
    }

    fun markRevoked(environmentId: String) {
        revokedEnvs.add(environmentId)
        resetBackoff(environmentId)
    }

    fun isRevoked(environmentId: String): Boolean = revokedEnvs.contains(environmentId)

    fun isUserDisconnected(environmentId: String): Boolean = userDisconnectedEnvs.contains(environmentId)

    fun onConnected(environmentId: String) {
        userDisconnectedEnvs.remove(environmentId)
        revokedEnvs.remove(environmentId)
        resetBackoff(environmentId)
    }

    /** Cancels any sleeping backoff timer without wiping [reconnectAttempts] so backoff keeps escalating. */
    fun cancelPendingTimer(environmentId: String) {
        reconnectJobs.remove(environmentId)?.cancel()
    }

    /** Cancels any pending timer AND resets the exponential backoff attempt counter back to 0. */
    fun resetBackoff(environmentId: String) {
        reconnectJobs.remove(environmentId)?.cancel()
        reconnectAttempts.remove(environmentId)
    }

    fun hasPendingTimer(environmentId: String): Boolean =
        reconnectJobs[environmentId]?.isActive == true

    fun scheduleBackoffIfEligible(environmentId: String) {
        if (!eligible(environmentId)) return
        if (isConnected(environmentId) || hasPendingSocket(environmentId)) return
        if (hasPendingTimer(environmentId)) return
        if (hostLookup(environmentId) == null) return

        val attempt = reconnectAttempts.compute(environmentId) { _, prev -> (prev ?: 0) + 1 } ?: 1
        val delayMs = computeBackoffDelayMs(attempt, baseDelayMs, maxDelayMs)
        reconnectJobs.remove(environmentId)?.cancel()
        val job = scope.launch {
            delay(delayMs)
            coroutineContext[Job]?.let { currentJob ->
                reconnectJobs.remove(environmentId, currentJob)
            }
            if (isConnected(environmentId) ||
                hasPendingSocket(environmentId) ||
                userDisconnectedEnvs.contains(environmentId) ||
                revokedEnvs.contains(environmentId) ||
                !foreground
            ) {
                return@launch
            }
            if (hostLookup(environmentId) != null) {
                GoatCoreLog.i("Auto-reconnecting Pen socket env=$environmentId attempt=$attempt delayMs=$delayMs")
            }
            retry(environmentId)
        }
        reconnectJobs[environmentId] = job
        if (!foreground) cancelPendingTimer(environmentId)
    }

    fun retryOfflineHostsImmediately(reason: String) {
        if (!foreground) return
        val targets = allHostsProvider().map { it.environmentId }.filter(::eligible)
        if (targets.isEmpty()) return
        GoatCoreLog.i("Immediate Pen reconnect triggered reason=$reason hosts=${targets.size}")
        for (id in targets) {
            resetBackoff(id)
            // Runtime atomically replaces the pending id before closing the superseded socket.
            scope.launch { retry(id) }
        }
    }

    companion object {
        const val DEFAULT_BASE_DELAY_MS: Long = 1_000L
        const val DEFAULT_MAX_DELAY_MS: Long = 30_000L

        internal fun computeBackoffDelayMs(
            attempt: Int,
            baseDelayMs: Long = DEFAULT_BASE_DELAY_MS,
            maxDelayMs: Long = DEFAULT_MAX_DELAY_MS,
        ): Long {
            val shift = (attempt - 1).coerceIn(0, 5)
            val raw = baseDelayMs.coerceAtLeast(10L) shl shift
            return raw.coerceAtMost(maxDelayMs.coerceAtLeast(baseDelayMs))
        }
    }
}
