package si.goat.mobile.app

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import si.goat.mobile.core.ffi.DirectCoreUtilityUniFfi
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.transport.NetworkConnectivityPolicy
import si.goat.mobile.core.transport.retireOldPenTunnels

/**
 * Debounced roaming recovery coordinator invoking path reset, tunnel retirement, and HTTP pool
 * eviction off the main thread while preserving healthy tunnels on brief resumes and captive portals,
 * and failing fast on confirmed total network loss.
 */
internal class PenRoamingRecoveryCoordinator(
    private val scope: CoroutineScope,
    private val dispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val debounceMs: Long = DEFAULT_DEBOUNCE_MS,
    private val onForgetPaths: () -> Boolean = { DirectCoreUtilityUniFfi.penForgetPaths() },
    private val onRetireTunnels: () -> Int? = { retireOldPenTunnels() },
    private val onEvictHttpPools: () -> Unit = { LivePenHttp.evictPools() },
    private val onNetworkAvailable: (isPathChange: Boolean) -> Unit = {},
    private val onNetworkLost: () -> Unit = {},
    private val lossConfirmDelayMs: Long = DEFAULT_LOSS_CONFIRM_MS,
    private val hasHealthyConnections: () -> Boolean = { false },
    private val clockMs: () -> Long = System::currentTimeMillis,
    private val shortBackgroundThresholdMs: Long = DEFAULT_SHORT_BACKGROUND_THRESHOLD_MS,
) {
    private val lock = Any()
    private val effectMutex = Mutex()
    private var hasObservedNetwork: Boolean = false
    private var lastNetworkKey: String? = null
    private var lastCapabilitiesFingerprint: String? = null
    private var lastLinkFingerprint: String? = null
    private var networkLostSinceLastAvailable: Boolean = false
    private var reportedTotalLoss: Boolean = false
    private var backgroundEnteredAtMs: Long? = null
    private var initialAvailableGeneration: Long = 0L
    private var pendingJob: Job? = null
    private var pendingGeneration: Long = 0L
    private var pendingNotifyNetworkAvailable: Boolean = false
    private var pendingLossJob: Job? = null
    private var pendingLossGeneration: Long = 0L

    fun onAvailable(networkKey: String) {
        val initialGeneration = synchronized(lock) {
            cancelPendingLossLocked()
            if (!hasObservedNetwork) {
                hasObservedNetwork = true
                lastNetworkKey = networkKey
                networkLostSinceLastAvailable = false
                reportedTotalLoss = false
                ++initialAvailableGeneration
            } else {
                val changed = networkKey != lastNetworkKey || networkLostSinceLastAvailable || reportedTotalLoss
                lastNetworkKey = networkKey
                networkLostSinceLastAvailable = false
                reportedTotalLoss = false
                if (changed) {
                    lastCapabilitiesFingerprint = null
                    lastLinkFingerprint = null
                    scheduleRecoveryLocked(notifyNetworkAvailable = true)
                }
                null
            }
        }
        if (initialGeneration != null) {
            scope.launch(dispatcher) {
                effectMutex.withLock {
                    val shouldFire = synchronized(lock) {
                        initialGeneration == initialAvailableGeneration &&
                            !networkLostSinceLastAvailable &&
                            !reportedTotalLoss
                    }
                    if (shouldFire) runCatching { onNetworkAvailable(false) }
                }
            }
        }
    }

    fun onLost(networkKey: String) {
        synchronized(lock) {
            if (hasObservedNetwork && (lastNetworkKey == null || lastNetworkKey == networkKey)) {
                networkLostSinceLastAvailable = true
                initialAvailableGeneration += 1L
                pendingJob?.cancel()
                pendingJob = null
                pendingGeneration += 1L
                pendingNotifyNetworkAvailable = false
                scheduleLossConfirmationLocked()
            }
        }
    }

    fun onCapabilitiesChanged(networkKey: String, capabilitiesFingerprint: String) {
        synchronized(lock) {
            val isCaptive = NetworkConnectivityPolicy.isCaptivePortalFingerprint(capabilitiesFingerprint)
            if (!hasObservedNetwork) {
                hasObservedNetwork = true
                lastNetworkKey = networkKey
                lastCapabilitiesFingerprint = capabilitiesFingerprint
                return
            }
            val networkChanged = lastNetworkKey != null && lastNetworkKey != networkKey
            val recoveredFromLoss = !isCaptive && (networkLostSinceLastAvailable || reportedTotalLoss)
            if (networkChanged || recoveredFromLoss) {
                cancelPendingLossLocked()
                lastNetworkKey = networkKey
                networkLostSinceLastAvailable = false
                reportedTotalLoss = false
                lastCapabilitiesFingerprint = capabilitiesFingerprint
                if (networkChanged) lastLinkFingerprint = null
                if (!isCaptive) scheduleRecoveryLocked(notifyNetworkAvailable = true)
                return
            }
            val previous = lastCapabilitiesFingerprint
            if (previous == null) {
                lastCapabilitiesFingerprint = capabilitiesFingerprint
                if (isCaptive) {
                    // Captive Wi-Fi portal detected before debounce fired: cancel destructive tunnel teardown.
                    pendingJob?.cancel()
                    pendingJob = null
                    pendingGeneration += 1L
                    pendingNotifyNetworkAvailable = false
                    return
                }
                if (pendingJob?.isActive == true && pendingNotifyNetworkAvailable) {
                    scheduleRecoveryLocked(notifyNetworkAvailable = true)
                }
                return
            }
            if (previous == capabilitiesFingerprint) return
            lastCapabilitiesFingerprint = capabilitiesFingerprint
            if (isCaptive) {
                pendingJob?.cancel()
                pendingJob = null
                pendingGeneration += 1L
                pendingNotifyNetworkAvailable = false
                return
            }
            scheduleRecoveryLocked(notifyNetworkAvailable = true)
        }
    }

    fun onLinkPropertiesChanged(networkKey: String, linkFingerprint: String) {
        synchronized(lock) {
            val isCaptive = NetworkConnectivityPolicy.isCaptivePortalFingerprint(lastCapabilitiesFingerprint)
            if (!hasObservedNetwork) {
                hasObservedNetwork = true
                lastNetworkKey = networkKey
                lastLinkFingerprint = linkFingerprint
                return
            }
            val networkChanged = lastNetworkKey != null && lastNetworkKey != networkKey
            val recoveredFromLoss = !isCaptive && (networkLostSinceLastAvailable || reportedTotalLoss)
            if (networkChanged || recoveredFromLoss) {
                cancelPendingLossLocked()
                lastNetworkKey = networkKey
                networkLostSinceLastAvailable = false
                reportedTotalLoss = false
                lastLinkFingerprint = linkFingerprint
                if (networkChanged) lastCapabilitiesFingerprint = null
                scheduleRecoveryLocked(notifyNetworkAvailable = true)
                return
            }
            val previous = lastLinkFingerprint
            if (previous == null) {
                lastLinkFingerprint = linkFingerprint
                if (!isCaptive && pendingJob?.isActive == true && pendingNotifyNetworkAvailable) {
                    scheduleRecoveryLocked(notifyNetworkAvailable = true)
                }
                return
            }
            if (previous == linkFingerprint || isCaptive) return
            lastLinkFingerprint = linkFingerprint
            scheduleRecoveryLocked(notifyNetworkAvailable = true)
        }
    }

    fun onBackground() {
        synchronized(lock) {
            if (backgroundEnteredAtMs == null) backgroundEnteredAtMs = clockMs()
        }
    }

    fun onForegroundResume() {
        synchronized(lock) {
            val enteredAt = backgroundEnteredAtMs
            backgroundEnteredAtMs = null
            val isBriefBackground = enteredAt == null || (clockMs() - enteredAt).coerceAtLeast(0L) < shortBackgroundThresholdMs
            val preserveHealthy = isBriefBackground && !networkLostSinceLastAvailable &&
                !reportedTotalLoss && !pendingNotifyNetworkAvailable && hasHealthyConnections()
            if (preserveHealthy) return
            scheduleRecoveryLocked(notifyNetworkAvailable = false)
        }
    }

    private fun cancelPendingLossLocked() {
        pendingLossJob?.cancel()
        pendingLossJob = null
        pendingLossGeneration += 1L
    }

    private fun scheduleLossConfirmationLocked() {
        if (reportedTotalLoss || pendingLossJob?.isActive == true) return
        val generation = ++pendingLossGeneration
        pendingLossJob = scope.launch(dispatcher) {
            if (lossConfirmDelayMs > 0L) delay(lossConfirmDelayMs)
            // Serialize loss/recovery side effects and re-validate generation inside effectMutex
            // so a delayed onNetworkLost cannot run after or overwrite a newer onAvailable recovery.
            effectMutex.withLock {
                val shouldFire = synchronized(lock) {
                    if (generation != pendingLossGeneration || !networkLostSinceLastAvailable || reportedTotalLoss) {
                        false
                    } else {
                        pendingLossJob = null
                        reportedTotalLoss = true
                        true
                    }
                }
                if (shouldFire) runCatching { onNetworkLost() }
            }
        }
    }

    private fun scheduleRecoveryLocked(notifyNetworkAvailable: Boolean) {
        pendingNotifyNetworkAvailable = pendingNotifyNetworkAvailable || notifyNetworkAvailable
        val generation = ++pendingGeneration
        pendingJob?.cancel()
        pendingJob = scope.launch(dispatcher) {
            if (debounceMs > 0L) delay(debounceMs)
            effectMutex.withLock {
                val shouldNotify = synchronized(lock) {
                    if (generation != pendingGeneration) {
                        null
                    } else {
                        val notify = pendingNotifyNetworkAvailable
                        pendingNotifyNetworkAvailable = false
                        pendingJob = null
                        notify
                    }
                } ?: return@withLock
                runCatching { onForgetPaths() }
                runCatching { onRetireTunnels() }
                if (shouldNotify) {
                    runCatching { onEvictHttpPools() }
                    runCatching { onNetworkAvailable(true) }
                }
            }
        }
    }

    companion object {
        const val DEFAULT_DEBOUNCE_MS: Long = 350L
        const val DEFAULT_LOSS_CONFIRM_MS: Long = 1_500L
        const val DEFAULT_SHORT_BACKGROUND_THRESHOLD_MS: Long = 30_000L
    }
}
