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
) {
    private val userDisconnectedEnvs = ConcurrentHashMap.newKeySet<String>()
    private val revokedEnvs = ConcurrentHashMap.newKeySet<String>()
    private val reconnectJobs = ConcurrentHashMap<String, Job>()
    private val reconnectAttempts = ConcurrentHashMap<String, Int>()

    fun markUserDisconnected(environmentId: String) {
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
        if (userDisconnectedEnvs.contains(environmentId) || revokedEnvs.contains(environmentId)) return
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
                revokedEnvs.contains(environmentId)
            ) {
                return@launch
            }
            val currentHost = hostLookup(environmentId) ?: return@launch
            GoatCoreLog.i("Auto-reconnecting Pen socket env=$environmentId attempt=$attempt delayMs=$delayMs")
            runCatching { reconnectHost(currentHost) }
                .onFailure { err ->
                    GoatCoreLog.w("Auto-reconnect failed env=$environmentId attempt=$attempt", err)
                    scheduleBackoffIfEligible(environmentId)
                }
        }
        reconnectJobs[environmentId] = job
    }

    fun retryOfflineHostsImmediately(reason: String) {
        val targets = allHostsProvider().filter { host ->
            val envId = host.environmentId
            !isConnected(envId) &&
                !hasPendingSocket(envId) &&
                !userDisconnectedEnvs.contains(envId) &&
                !revokedEnvs.contains(envId)
        }
        if (targets.isEmpty()) return
        GoatCoreLog.i("Immediate Pen reconnect triggered reason=$reason hosts=${targets.size}")
        for (host in targets) {
            resetBackoff(host.environmentId)
            scope.launch {
                if (isConnected(host.environmentId) || hasPendingSocket(host.environmentId)) return@launch
                runCatching { reconnectHost(host) }
                    .onFailure { err ->
                        GoatCoreLog.w("Immediate reconnect failed env=${host.environmentId} reason=$reason", err)
                        scheduleBackoffIfEligible(host.environmentId)
                    }
            }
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
