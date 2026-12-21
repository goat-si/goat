package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiSupervisorCommand
import expo.modules.goatpenrs.core.FfiSupervisorConfig
import expo.modules.goatpenrs.core.FfiSupervisorConnectionKind
import expo.modules.goatpenrs.core.FfiSupervisorDrainState
import expo.modules.goatpenrs.core.FfiSupervisorEvictionReason
import expo.modules.goatpenrs.core.FfiSupervisorHostInput
import expo.modules.goatpenrs.core.FfiSupervisorHostRole
import expo.modules.goatpenrs.core.FfiSupervisorHostState
import expo.modules.goatpenrs.core.FfiSupervisorLifecyclePhase
import expo.modules.goatpenrs.core.FfiSupervisorPeerReachability
import expo.modules.goatpenrs.core.FfiSupervisorRouteCandidate
import expo.modules.goatpenrs.core.FfiSupervisorRouteKind
import expo.modules.goatpenrs.core.FfiSupervisorRoutePreference
import expo.modules.goatpenrs.core.SupervisorHandle
import si.goat.mobile.core.transport.SupervisorAction
import si.goat.mobile.core.transport.SupervisorEvictionKind
import si.goat.mobile.core.transport.SupervisorFleetBinding
import si.goat.mobile.core.transport.SupervisorFleetConfig
import si.goat.mobile.core.transport.SupervisorHostSpec
import si.goat.mobile.core.transport.SupervisorHostState
import si.goat.mobile.core.transport.createFallbackSupervisorBinding

/**
 * Direct compile-time UniFFI adapter (zero reflection, 100% R8-safe) for Rust
 * `crates/goat2-client-ffi/src/supervisor_ffi/handle.rs` (`SupervisorHandle`).
 *
 * Delegates AWS Full Jitter backoff (`300ms..30s`), 30s healthy-uptime reset gate, `4430` 60s
 * over-cap floor, 5-failure 60s circuit breaker, 45s quiet keepalive + 10s pong timeout, and
 * 1-hop `MAX_ACTIVE_MOBILE_SOCKETS = 2` slot eviction directly to Rust.
 * Falls back ONLY on [LinkageError] (JVM hosts without native `.so`).
 */
internal object DirectSupervisorUniFfi {
    const val IS_DIRECT_COMPILED: Boolean = true

    fun create(config: SupervisorFleetConfig): SupervisorFleetBinding =
        try {
            val nativeConfig = FfiSupervisorConfig(
                maxActiveSockets = config.maxActiveSockets.coerceIn(1, 2).toUInt(),
                maxQueuedEvents = 256u,
                keepaliveIntervalMs = config.keepaliveIntervalMs.coerceAtLeast(1L).toULong(),
                stickyHysteresisMs = 15_000uL,
                hysteresisRttMarginMs = 30uL,
                betterRouteCooldownMs = 300_000uL,
                circuitFailureThreshold = config.circuitFailureThreshold.coerceAtLeast(1).toUInt(),
                circuitCooldownMs = config.circuitCooldownMs.coerceAtLeast(1L).toULong(),
                rngSeed = config.rngSeed.toULong(),
            )
            DirectNativeSupervisorFleetBinding(SupervisorHandle.withConfig(nativeConfig))
        } catch (_: LinkageError) {
            createFallbackSupervisorBinding(config)
        }
}

private class DirectNativeSupervisorFleetBinding(
    private val handle: SupervisorHandle,
) : SupervisorFleetBinding {
    override val isNativeRust: Boolean = true

    private val lock = Any()
    private val catalogHosts = HashMap<String, SupervisorHostSpec>()
    private val trackedSocketByEnv = HashMap<String, String>()
    private val revokedEnvs = HashSet<String>()

    private fun ensureHostLocked(spec: SupervisorHostSpec) {
        val existing = catalogHosts[spec.environmentId]
        if (existing == spec) return
        catalogHosts[spec.environmentId] = spec
        handle.upsertHost(
            FfiSupervisorHostInput(
                environmentId = spec.environmentId,
                displayName = spec.displayName.ifBlank { spec.environmentId },
                role = if (spec.isHub) FfiSupervisorHostRole.PRIMARY else FfiSupervisorHostRole.LINKED,
                connectionKind = if (spec.isDirectLan) {
                    FfiSupervisorConnectionKind.DIRECT_LAN
                } else {
                    FfiSupervisorConnectionKind.PEN
                },
                isHub = spec.isHub,
                enabled = spec.enabled,
                reachability = FfiSupervisorPeerReachability.UNKNOWN,
                serverVersion = null,
                drainState = FfiSupervisorDrainState.ACTIVE,
                routePreference = FfiSupervisorRoutePreference.AUTO,
                directAddresses = emptyList(),
                lastSeenMs = null,
            ),
        )
        drainEventsQuietlyLocked()
    }

    private fun ensureHostByIdLocked(environmentId: String) {
        if (environmentId !in catalogHosts) {
            ensureHostLocked(
                SupervisorHostSpec(
                    environmentId = environmentId,
                    displayName = environmentId,
                    isHub = false,
                    enabled = true,
                    isDirectLan = false,
                ),
            )
        }
    }

    private fun candidatesForLocked(environmentId: String): List<FfiSupervisorRouteCandidate> {
        val isDirect = catalogHosts[environmentId]?.isDirectLan == true
        return listOf(
            FfiSupervisorRouteCandidate(
                routeId = if (isDirect) "direct:$environmentId" else "relay:$environmentId",
                routeKind = if (isDirect) FfiSupervisorRouteKind.DIRECT_LAN else FfiSupervisorRouteKind.PEN_RELAY,
                endpoint = if (isDirect) "direct://$environmentId" else "relay://$environmentId",
                rttEstimateMs = null,
            ),
        )
    }

    private fun drainEventsQuietlyLocked() {
        var guard = 0
        while (guard++ < 16) {
            val batch = handle.drainEvents(0uL)
            if (!batch.hasMore) break
        }
    }

    private fun drainCommandsLocked(): List<SupervisorAction> {
        drainEventsQuietlyLocked()
        return handle.takeCommands().mapNotNull { cmd ->
            when (cmd) {
                is FfiSupervisorCommand.DialSocket -> {
                    trackedSocketByEnv[cmd.environmentId] = cmd.socketId
                    SupervisorAction.DialSocket(
                        environmentId = cmd.environmentId,
                        socketId = cmd.socketId,
                        delayMs = cmd.delayMs.toLong(),
                    )
                }
                is FfiSupervisorCommand.CloseSocket -> {
                    if (trackedSocketByEnv[cmd.environmentId] == cmd.socketId) {
                        trackedSocketByEnv.remove(cmd.environmentId)
                    }
                    SupervisorAction.CloseSocket(
                        environmentId = cmd.environmentId,
                        socketId = cmd.socketId,
                        reason = cmd.reason.toDomain(),
                    )
                }
                is FfiSupervisorCommand.SendKeepalivePing -> SupervisorAction.SendKeepalivePing(
                    environmentId = cmd.environmentId,
                    socketId = cmd.socketId,
                )
                is FfiSupervisorCommand.ProbeSocket -> SupervisorAction.ProbeSocket(
                    environmentId = cmd.environmentId,
                    socketId = cmd.socketId,
                )
                is FfiSupervisorCommand.FreezeSubscriptions,
                FfiSupervisorCommand.UnfreezeSubscriptions,
                -> null
            }
        }
    }

    override fun syncCatalog(hosts: List<SupervisorHostSpec>, homeHostId: String?): List<SupervisorAction> =
        synchronized(lock) {
            for (host in hosts) {
                ensureHostLocked(host)
            }
            if (!homeHostId.isNullOrBlank()) {
                handle.setHomeHost(homeHostId)
            }
            drainCommandsLocked()
        }

    override fun setHomeHost(environmentId: String?): List<SupervisorAction> = synchronized(lock) {
        if (!environmentId.isNullOrBlank()) ensureHostByIdLocked(environmentId)
        handle.setHomeHost(environmentId)
        drainCommandsLocked()
    }

    override fun focusHost(environmentId: String?, nowMs: Long): List<SupervisorAction> = synchronized(lock) {
        if (!environmentId.isNullOrBlank()) ensureHostByIdLocked(environmentId)
        handle.focusHost(environmentId, nowMs.coerceAtLeast(0L).toULong())
        drainCommandsLocked()
    }

    override fun requestConnect(environmentId: String, nowMs: Long): List<SupervisorAction> = synchronized(lock) {
        ensureHostByIdLocked(environmentId)
        val ids = handle.requestConnect(
            environmentId = environmentId,
            candidates = candidatesForLocked(environmentId),
            nowMs = nowMs.coerceAtLeast(0L).toULong(),
        )
        if (ids.isNotEmpty()) {
            trackedSocketByEnv[environmentId] = ids.first()
        }
        drainCommandsLocked()
    }

    override fun onSocketConnected(environmentId: String, nowMs: Long): List<SupervisorAction> = synchronized(lock) {
        ensureHostByIdLocked(environmentId)
        val clampedNow = nowMs.coerceAtLeast(0L).toULong()
        var sockId = trackedSocketByEnv[environmentId]
        if (sockId == null) {
            val ids = handle.requestConnect(environmentId, candidatesForLocked(environmentId), clampedNow)
            sockId = ids.firstOrNull()
            if (sockId != null) trackedSocketByEnv[environmentId] = sockId
        }
        if (sockId != null) {
            handle.onSocketConnected(environmentId, sockId, null, clampedNow)
        }
        drainCommandsLocked()
    }

    override fun onSocketActivity(environmentId: String, nowMs: Long): Boolean = synchronized(lock) {
        val sockId = trackedSocketByEnv[environmentId] ?: return@synchronized false
        handle.onSocketActivity(environmentId, sockId, nowMs.coerceAtLeast(0L).toULong())
        drainEventsQuietlyLocked()
        true
    }

    override fun onSocketClosed(
        environmentId: String,
        closeCode: Int?,
        reason: String,
        nowMs: Long,
    ): SupervisorHostState = synchronized(lock) {
        ensureHostByIdLocked(environmentId)
        val clampedNow = nowMs.coerceAtLeast(0L).toULong()
        var sockId = trackedSocketByEnv[environmentId]
        if (sockId == null) {
            val current = handle.hostState(environmentId).toDomain()
            if (current is SupervisorHostState.CircuitOpen && current.cooldownUntilMs > nowMs) {
                return@synchronized current
            }
            val ids = handle.requestConnect(environmentId, candidatesForLocked(environmentId), clampedNow)
            sockId = ids.firstOrNull()
        }
        if (sockId != null) {
            handle.onSocketClosed(
                environmentId = environmentId,
                socketId = sockId,
                closeCode = closeCode?.takeIf { it in 0..65535 }?.toUShort(),
                reason = reason,
                nowMs = clampedNow,
            )
            trackedSocketByEnv.remove(environmentId)
        }
        drainCommandsLocked()
        handle.hostState(environmentId).toDomain()
    }

    override fun requestDisconnect(environmentId: String): List<SupervisorAction> = synchronized(lock) {
        ensureHostByIdLocked(environmentId)
        trackedSocketByEnv.remove(environmentId)
        handle.requestDisconnect(environmentId)
        drainCommandsLocked()
    }

    override fun revokeHost(environmentId: String): List<SupervisorAction> = synchronized(lock) {
        ensureHostByIdLocked(environmentId)
        revokedEnvs.add(environmentId)
        trackedSocketByEnv.remove(environmentId)
        handle.revokeHost(environmentId)
        drainCommandsLocked()
    }

    override fun clearHostForManualRetry(environmentId: String): List<SupervisorAction> = synchronized(lock) {
        revokedEnvs.remove(environmentId)
        trackedSocketByEnv.remove(environmentId)
        val spec = catalogHosts.remove(environmentId)
        handle.removeHost(environmentId)
        if (spec != null) {
            ensureHostLocked(spec)
        }
        drainCommandsLocked()
    }

    override fun setForeground(active: Boolean, nowMs: Long): List<SupervisorAction> = synchronized(lock) {
        val phase = if (active) FfiSupervisorLifecyclePhase.ACTIVE else FfiSupervisorLifecyclePhase.BACKGROUND
        handle.setLifecyclePhase(phase, nowMs.coerceAtLeast(0L).toULong())
        drainCommandsLocked()
    }

    override fun onNetworkPathChanged(nowMs: Long): List<SupervisorAction> = synchronized(lock) {
        handle.onNetworkPathChanged(nowMs.coerceAtLeast(0L).toULong())
        drainCommandsLocked()
    }

    override fun tick(nowMs: Long): List<SupervisorAction> = synchronized(lock) {
        handle.tick(nowMs.coerceAtLeast(0L).toULong())
        drainCommandsLocked()
    }

    override fun hostState(environmentId: String): SupervisorHostState = synchronized(lock) {
        handle.hostState(environmentId).toDomain()
    }

    override fun isRevoked(environmentId: String): Boolean = synchronized(lock) {
        environmentId in revokedEnvs
    }

    override fun activeSocketCount(): Int = synchronized(lock) {
        handle.stats().activeSockets.toInt()
    }

    override fun close() {
        runCatching { handle.close() }
    }
}

private fun FfiSupervisorHostState.toDomain(): SupervisorHostState = when (this) {
    FfiSupervisorHostState.Disconnected -> SupervisorHostState.Disconnected
    is FfiSupervisorHostState.Connecting -> SupervisorHostState.Connecting(
        attempt = attempt.toInt(),
        socketId = socketId,
        startedAtMs = startedAtMs.toLong(),
    )
    is FfiSupervisorHostState.Connected -> SupervisorHostState.Connected(
        socketId = socketId,
        connectedAtMs = connectedAtMs.toLong(),
        lastActivityAtMs = lastActivityAtMs.toLong(),
    )
    is FfiSupervisorHostState.Backoff -> SupervisorHostState.Backoff(
        attempt = attempt.toInt(),
        retryAtMs = retryAtMs.toLong(),
        lastError = lastError,
    )
    is FfiSupervisorHostState.Suspended -> SupervisorHostState.Suspended(
        resumeDesired = resumeDesired,
        suspendedAtMs = suspendedAtMs.toLong(),
    )
    is FfiSupervisorHostState.CircuitOpen -> SupervisorHostState.CircuitOpen(
        openedAtMs = openedAtMs.toLong(),
        cooldownUntilMs = cooldownUntilMs.toLong(),
        consecutiveFailures = consecutiveFailures.toInt(),
        reason = reason,
    )
}

private fun FfiSupervisorEvictionReason.toDomain(): SupervisorEvictionKind = when (this) {
    FfiSupervisorEvictionReason.REPLACED -> SupervisorEvictionKind.REPLACED
    FfiSupervisorEvictionReason.IDLE -> SupervisorEvictionKind.IDLE
    FfiSupervisorEvictionReason.SWITCH_GRACE -> SupervisorEvictionKind.SWITCH_GRACE
    FfiSupervisorEvictionReason.BACKGROUND -> SupervisorEvictionKind.BACKGROUND
    FfiSupervisorEvictionReason.RACE_LOST -> SupervisorEvictionKind.RACE_LOST
    FfiSupervisorEvictionReason.HOST_REMOVED -> SupervisorEvictionKind.HOST_REMOVED
    FfiSupervisorEvictionReason.REVOKED -> SupervisorEvictionKind.REVOKED
    FfiSupervisorEvictionReason.KEEPALIVE_TIMEOUT -> SupervisorEvictionKind.KEEPALIVE_TIMEOUT
}
