package si.goat.mobile.core.transport

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.ThreadLocalRandom
import kotlin.coroutines.coroutineContext
import si.goat.mobile.core.models.GoatCoreLog

/**
 * Continuous exponential-backoff reconnect coordinator for [LiveGoatCoreClientRuntime]
 * (1:1 parity with iOS `#6715` `LiveGoatCoreClient+Reconnect.swift`).
 *
 * - Retries indefinitely on non-revoked drops (`4404`, `1006`, pending dial failure) using
 *   jittered exponential backoff (`1s -> 2s -> 4s -> 8s -> 16s -> 30s` cap + bounded jitter)
 *   until connected, revoked (`4401`), or explicitly disconnected by the user.
 * - Stops immediately on `4401` (`unlisted`) so revoked devices stay in `AuthExpired` until
 *   explicitly re-paired or manually retried.
 * - Supports immediate foreground / network-available retry for offline non-revoked hosts,
 *   staggering large multi-machine fleets (> 4 hosts) in waves to avoid Pen socket cap/handshake
 *   thundering herds while keeping the first wave immediate.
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
    private val jitterMsProvider: (environmentId: String, rawDelayMs: Long) -> Long = ::defaultJitterMs,
    private val staggerWaveSize: Int = DEFAULT_STAGGER_WAVE_SIZE,
    private val staggerWaveDelayMs: Long = DEFAULT_STAGGER_WAVE_DELAY_MS,
    private val activeEnvironmentIdProvider: () -> String? = { null },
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

    private fun eligible(id: String, supersedePending: Boolean = true): Boolean =
        foreground &&
            hostLookup(id)?.isEnabled == true &&
            !isConnected(id) &&
            !isRevoked(id) &&
            !isUserDisconnected(id) &&
            (supersedePending || !hasPendingSocket(id))

    private fun retry(id: String, supersedePending: Boolean = true) = synchronized(dialLock(id)) {
        val host = hostLookup(id)?.takeIf { it.isEnabled } ?: return
        if (!eligible(id, supersedePending)) return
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
        val rawDelayMs = computeBackoffDelayMs(attempt, baseDelayMs, maxDelayMs)
        val jitter = if (allHostsProvider().size > 1) {
            jitterMsProvider(environmentId, rawDelayMs).coerceIn(0L, maxOf(0L, rawDelayMs / 2L))
        } else {
            0L
        }
        val delayMs = (rawDelayMs + jitter).coerceAtMost(maxDelayMs.coerceAtLeast(baseDelayMs))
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
                hostLookup(environmentId)?.isEnabled != true ||
                !foreground
            ) {
                return@launch
            }
            if (hostLookup(environmentId) != null) {
                GoatCoreLog.i("Auto-reconnecting Pen socket env=$environmentId attempt=$attempt delayMs=$delayMs")
            }
            retry(environmentId, supersedePending = false)
        }
        reconnectJobs[environmentId] = job
        if (!foreground) cancelPendingTimer(environmentId)
    }

    fun retryOfflineHostsImmediately(reason: String, supersedePending: Boolean = true) {
        if (!foreground) return
        val activeId = activeEnvironmentIdProvider()?.trim()?.takeIf { it.isNotEmpty() }
        val targets = allHostsProvider()
            .filter { it.isEnabled }
            .map { it.environmentId }
            .filter { eligible(it, supersedePending) }
            .sortedByDescending { it == activeId }
        if (targets.isEmpty()) return
        GoatCoreLog.i("Immediate Pen reconnect triggered reason=$reason hosts=${targets.size}")
        val waveSize = staggerWaveSize.coerceAtLeast(1)
        targets.forEachIndexed { index, id ->
            resetBackoff(id)
            val staggerDelayMs = computeWaveStaggerDelayMs(index, waveSize, staggerWaveDelayMs)
            if (staggerDelayMs <= 0L) {
                // Runtime atomically replaces the pending id before closing when superseding.
                scope.launch { retry(id, supersedePending) }
            } else {
                val job = scope.launch {
                    delay(staggerDelayMs)
                    coroutineContext[Job]?.let { currentJob ->
                        reconnectJobs.remove(id, currentJob)
                    }
                    if (!eligible(id, supersedePending)) return@launch
                    retry(id, supersedePending)
                }
                reconnectJobs[id] = job
                if (!foreground) cancelPendingTimer(id)
            }
        }
    }

    companion object {
        const val DEFAULT_BASE_DELAY_MS: Long = 1_000L
        const val DEFAULT_MAX_DELAY_MS: Long = 30_000L
        const val DEFAULT_STAGGER_WAVE_SIZE: Int = 4
        const val DEFAULT_STAGGER_WAVE_DELAY_MS: Long = 120L

        internal fun computeBackoffDelayMs(
            attempt: Int,
            baseDelayMs: Long = DEFAULT_BASE_DELAY_MS,
            maxDelayMs: Long = DEFAULT_MAX_DELAY_MS,
        ): Long {
            val shift = (attempt - 1).coerceIn(0, 5)
            val raw = baseDelayMs.coerceAtLeast(10L) shl shift
            return raw.coerceAtMost(maxDelayMs.coerceAtLeast(baseDelayMs))
        }

        internal fun computeWaveStaggerDelayMs(
            index: Int,
            waveSize: Int = DEFAULT_STAGGER_WAVE_SIZE,
            waveDelayMs: Long = DEFAULT_STAGGER_WAVE_DELAY_MS,
        ): Long {
            if (index < waveSize || waveDelayMs <= 0L) return 0L
            val waveIndex = index / waveSize
            val intraWaveSlot = index % waveSize
            return waveIndex * waveDelayMs + intraWaveSlot * 15L
        }

        private fun defaultJitterMs(environmentId: String, rawDelayMs: Long): Long {
            val maxJitter = (rawDelayMs / 4L).coerceAtLeast(0L)
            if (maxJitter <= 0L) return 0L
            val randomSpread = ThreadLocalRandom.current().nextLong(maxJitter + 1L)
            val envSpread = ((environmentId.hashCode().toLong() and 0x7FFF_FFFFL) % (maxJitter + 1L))
            return ((randomSpread + envSpread) / 2L).coerceIn(0L, maxJitter)
        }
    }
}
