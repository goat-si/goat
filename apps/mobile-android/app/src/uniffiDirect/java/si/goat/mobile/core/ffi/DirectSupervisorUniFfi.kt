package si.goat.mobile.core.ffi

import expo.modules.goatpenrs.core.FfiSupervisorCommand
import expo.modules.goatpenrs.core.FfiSupervisorConfig
import expo.modules.goatpenrs.core.FfiSupervisorConnectionKind
import expo.modules.goatpenrs.core.FfiSupervisorDrainState
import expo.modules.goatpenrs.core.FfiSupervisorEvictionReason
import expo.modules.goatpenrs.core.FfiSupervisorException
import expo.modules.goatpenrs.core.FfiSupervisorHostInput
import expo.modules.goatpenrs.core.FfiSupervisorHostRole
import expo.modules.goatpenrs.core.FfiSupervisorHostState
import expo.modules.goatpenrs.core.FfiSupervisorLifecyclePhase
import expo.modules.goatpenrs.core.FfiSupervisorPeerReachability
import expo.modules.goatpenrs.core.FfiSupervisorRouteCandidate
import expo.modules.goatpenrs.core.FfiSupervisorRouteKind
import expo.modules.goatpenrs.core.FfiSupervisorRoutePreference
import expo.modules.goatpenrs.core.SupervisorHandle
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect
import si.goat.mobile.core.transport.SupervisorAction
import si.goat.mobile.core.transport.SupervisorEvictionKind
import si.goat.mobile.core.transport.SupervisorFleetBinding
import si.goat.mobile.core.transport.SupervisorFleetConfig
import si.goat.mobile.core.transport.SupervisorHostSpec
import si.goat.mobile.core.transport.SupervisorHostState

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
            SupervisorHandle.withConfig(nativeConfig).let { DirectLinkHealthUniFfi.attach(it, DirectNativeSupervisorFleetBinding(it)) }
        } catch (_: LinkageError) {
            MobileCoreStandInSeam.createSupervisor(config)
        }
}

private const val MAX_SUPERVISOR_ID_UTF8_BYTES: Int = 128

private fun clampUtf8Bytes(raw: String, maxBytes: Int = MAX_SUPERVISOR_ID_UTF8_BYTES): String {
    val trimmed = raw.trim()
    if (trimmed.toByteArray(Charsets.UTF_8).size <= maxBytes) return trimmed
    var bytes = 0
    var i = 0
    while (i < trimmed.length) {
        val cp = trimmed.codePointAt(i)
        val charCount = Character.charCount(cp)
        val cpBytes = when {
            cp <= 0x7F -> 1
            cp <= 0x7FF -> 2
            cp <= 0xFFFF -> 3
            else -> 4
        }
        if (bytes + cpBytes > maxBytes) break
        bytes += cpBytes
        i += charCount
    }
    return trimmed.substring(0, i)
}

private class DirectNativeSupervisorFleetBinding(
    private val handle: SupervisorHandle,
) : SupervisorFleetBinding {
    override val isNativeRust: Boolean = true

    private val lock = Any()
    private val catalogHosts = HashMap<String, SupervisorHostSpec>()
    private val trackedSocketByEnv = HashMap<String, String>()
    private val revokedEnvs = HashSet<String>()
    /** Closed with 4430 and not dialled since. Rust refuses every dial during that pause, so a granted dial ends it. */
    private val overCapEnvs = HashSet<String>()
    private var trackedHomeHostId: String? = null
    /** Commands for other computers that came up in a call about one computer. The next drain hands them out. */
    private val undelivered = ArrayList<SupervisorAction>()

    private inline fun <T> guardFfi(op: String, fallback: T, block: () -> T): T =
        try {
            block()
        } catch (err: FfiSupervisorException) {
            GoatCoreLog.w("SupervisorHandle.$op rejected by Rust FFI: ${err.message}")
            fallback
        }

    private fun ensureHostLocked(spec: SupervisorHostSpec): Boolean {
        val envId = clampUtf8Bytes(spec.environmentId)
        if (envId.isEmpty()) return false
        val normalized = spec.copy(
            environmentId = envId,
            displayName = clampUtf8Bytes(spec.displayName.ifBlank { envId }).ifEmpty { envId },
        )
        if (catalogHosts[envId] == normalized) return true
        val ok = guardFfi("upsertHost($envId)", false) {
            handle.upsertHost(
                FfiSupervisorHostInput(
                    environmentId = normalized.environmentId,
                    displayName = normalized.displayName,
                    role = if (normalized.isHub) FfiSupervisorHostRole.PRIMARY else FfiSupervisorHostRole.LINKED,
                    connectionKind = if (normalized.isDirectLan) {
                        FfiSupervisorConnectionKind.DIRECT_LAN
                    } else {
                        FfiSupervisorConnectionKind.PEN
                    },
                    isHub = normalized.isHub,
                    enabled = normalized.enabled,
                    reachability = FfiSupervisorPeerReachability.UNKNOWN,
                    serverVersion = null,
                    drainState = FfiSupervisorDrainState.ACTIVE,
                    routePreference = FfiSupervisorRoutePreference.AUTO,
                    directAddresses = emptyList(),
                    lastSeenMs = null,
                ),
            )
            drainEventsQuietlyLocked()
            true
        }
        if (ok) catalogHosts[envId] = normalized
        return ok
    }

    private fun ensureHostByIdLocked(environmentId: String): Boolean {
        val envId = clampUtf8Bytes(environmentId)
        if (envId.isEmpty()) return false
        if (envId in catalogHosts) return true
        return ensureHostLocked(
            SupervisorHostSpec(
                environmentId = envId,
                displayName = envId,
                isHub = false,
                enabled = true,
                isDirectLan = false,
            ),
        )
    }

    /**
     * Uses `android-direct:` / `android-relay:` prefixes (never `direct:` / `relay:`) so Rust's
     * `RouteRaceEngine::sync_catalog_candidates` never prunes explicit candidates on later
     * `upsertHost` calls when catalog `direct_addresses` is empty.
     */
    private fun candidatesForLocked(environmentId: String): List<FfiSupervisorRouteCandidate> {
        val isDirect = catalogHosts[environmentId]?.isDirectLan == true
        return listOf(
            FfiSupervisorRouteCandidate(
                routeId = if (isDirect) "android-direct:$environmentId" else "android-relay:$environmentId",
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
        val earlier = undelivered.toList()
        undelivered.clear()
        return earlier + takeCommandsLocked()
    }

    /** For a call whose caller looks at [environmentId] alone. */
    private fun drainCommandsOfLocked(environmentId: String): List<SupervisorAction> {
        val (own, others) = drainCommandsLocked().partition { it.environmentId == environmentId }
        undelivered += others
        return own
    }

    private fun takeCommandsLocked(): List<SupervisorAction> =
        guardFfi("takeCommands", emptyList()) {
            drainEventsQuietlyLocked()
            handle.takeCommands().mapNotNull { cmd ->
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
            val normalizedHome = homeHostId?.let { clampUtf8Bytes(it) }?.takeIf { it.isNotEmpty() }
            if (normalizedHome != null) {
                trackedHomeHostId = normalizedHome
                guardFfi("setHomeHost", Unit) { handle.setHomeHost(normalizedHome) }
            }
            drainCommandsLocked()
        }

    override fun setHomeHost(environmentId: String?): List<SupervisorAction> = synchronized(lock) {
        val normalized = environmentId?.let { clampUtf8Bytes(it) }?.takeIf { it.isNotEmpty() }
        if (normalized != null) ensureHostByIdLocked(normalized)
        trackedHomeHostId = normalized
        guardFfi("setHomeHost", Unit) { handle.setHomeHost(normalized) }
        drainCommandsLocked()
    }

    override fun focusHost(environmentId: String?, nowMs: Long): List<SupervisorAction> = synchronized(lock) {
        val normalized = environmentId?.let { clampUtf8Bytes(it) }?.takeIf { it.isNotEmpty() }
        if (normalized != null) ensureHostByIdLocked(normalized)
        guardFfi("focusHost", Unit) { handle.focusHost(normalized, nowMs.coerceAtLeast(0L).toULong()) }
        drainCommandsLocked()
    }

    override fun requestConnect(environmentId: String, nowMs: Long): List<SupervisorAction> = synchronized(lock) {
        val envId = clampUtf8Bytes(environmentId)
        if (!ensureHostByIdLocked(envId) || catalogHosts[envId]?.enabled == false) {
            return@synchronized emptyList()
        }
        val ids = guardFfi("requestConnect($envId)", emptyList()) {
            handle.requestConnect(
                environmentId = envId,
                candidates = candidatesForLocked(envId),
                nowMs = nowMs.coerceAtLeast(0L).toULong(),
            )
        }
        if (ids.isNotEmpty()) {
            trackedSocketByEnv[envId] = ids.first()
            overCapEnvs.remove(envId)
        }
        drainCommandsLocked()
    }

    override fun onSocketConnected(environmentId: String, nowMs: Long): List<SupervisorAction> = synchronized(lock) {
        val envId = clampUtf8Bytes(environmentId)
        if (!ensureHostByIdLocked(envId) || catalogHosts[envId]?.enabled == false) {
            return@synchronized emptyList()
        }
        val clampedNow = nowMs.coerceAtLeast(0L).toULong()
        var sockId = trackedSocketByEnv[envId]
        // It counts on the open socket already. A dial made up beside that would push the second dial of another computer out.
        if (sockId == null && hostStateLocked(envId) is SupervisorHostState.Connected) return@synchronized drainCommandsLocked()
        if (sockId == null) {
            val ids = guardFfi("requestConnect($envId)", emptyList()) {
                handle.requestConnect(envId, candidatesForLocked(envId), clampedNow)
            }
            sockId = ids.firstOrNull()
            if (sockId != null) trackedSocketByEnv[envId] = sockId
        }
        if (sockId != null) {
            guardFfi("onSocketConnected($envId)", Unit) {
                handle.onSocketConnected(envId, sockId, null, clampedNow)
            }
        }
        // The app has this socket open already, so the dial that made it known here must not start another one.
        drainCommandsLocked().filterNot { it is SupervisorAction.DialSocket && it.socketId == sockId }
    }

    override fun onSocketActivity(environmentId: String, nowMs: Long): Boolean = synchronized(lock) {
        val envId = clampUtf8Bytes(environmentId)
        val sockId = trackedSocketByEnv[envId] ?: return@synchronized false
        guardFfi("onSocketActivity($envId)", false) {
            handle.onSocketActivity(envId, sockId, nowMs.coerceAtLeast(0L).toULong())
            drainEventsQuietlyLocked()
            true
        }
    }

    override fun onSocketClosed(
        environmentId: String,
        closeCode: Int?,
        reason: String,
        nowMs: Long,
    ): SupervisorHostState = synchronized(lock) {
        val envId = clampUtf8Bytes(environmentId)
        if (!ensureHostByIdLocked(envId)) return@synchronized SupervisorHostState.Disconnected
        val clampedNow = nowMs.coerceAtLeast(0L).toULong()
        // Rust gives a second dial up once the open socket answers. That one is what ends here then. A dial made up beside it would count as
        // a failed one, and Rust would rest the only route of the phone for five minutes.
        var sockId = trackedSocketByEnv[envId] ?: (hostStateLocked(envId) as? SupervisorHostState.Connected)?.socketId
        if (sockId == null && catalogHosts[envId]?.enabled != false) {
            val current = hostStateLocked(envId)
            if (current is SupervisorHostState.CircuitOpen && current.cooldownUntilMs > nowMs) {
                return@synchronized current
            }
            val ids = guardFfi("requestConnect($envId)", emptyList()) {
                handle.requestConnect(envId, candidatesForLocked(envId), clampedNow)
            }
            sockId = ids.firstOrNull()
        }
        if (sockId != null) {
            guardFfi("onSocketClosed($envId)", Unit) {
                handle.onSocketClosed(
                    environmentId = envId,
                    socketId = sockId,
                    closeCode = closeCode?.takeIf { it in 0..65535 }?.toUShort(),
                    reason = reason,
                    nowMs = clampedNow,
                )
            }
            if (closeCode == LiveGoatCoreClientReconnect.WS_CLOSE_OVER_CAP) overCapEnvs.add(envId)
            trackedSocketByEnv.remove(envId)
        }
        drainCommandsOfLocked(envId)
        hostStateLocked(envId)
    }

    override fun requestDisconnect(environmentId: String): List<SupervisorAction> = synchronized(lock) {
        val envId = clampUtf8Bytes(environmentId)
        if (!ensureHostByIdLocked(envId)) return@synchronized emptyList()
        trackedSocketByEnv.remove(envId)
        guardFfi("requestDisconnect($envId)", Unit) { handle.requestDisconnect(envId) }
        drainCommandsOfLocked(envId)
    }

    override fun revokeHost(environmentId: String): List<SupervisorAction> = synchronized(lock) {
        val envId = clampUtf8Bytes(environmentId)
        if (!ensureHostByIdLocked(envId)) return@synchronized emptyList()
        revokedEnvs.add(envId)
        trackedSocketByEnv.remove(envId)
        guardFfi("revokeHost($envId)", Unit) { handle.revokeHost(envId) }
        drainCommandsOfLocked(envId)
    }

    /**
     * Ends the ordinary retry pause and the circuit breaker, and keeps the pause the relay asked for with 4430: removing the host
     * would erase it, and `requestDisconnect` keeps it. Only a removal lifts a revocation, so a revoked host always starts over.
     */
    override fun clearHostForManualRetry(environmentId: String): List<SupervisorAction> = synchronized(lock) {
        val envId = clampUtf8Bytes(environmentId)
        val wasRevoked = revokedEnvs.remove(envId)
        trackedSocketByEnv.remove(envId)
        if (envId in overCapEnvs && !wasRevoked) {
            guardFfi("requestDisconnect($envId)", Unit) { handle.requestDisconnect(envId) }
            return@synchronized drainCommandsOfLocked(envId)
        }
        overCapEnvs.remove(envId)
        val spec = catalogHosts.remove(envId)
        guardFfi("removeHost($envId)", false) { handle.removeHost(envId) }
        if (spec != null) {
            ensureHostLocked(spec)
        }
        // Restore Home role if removeHost cleared home_host_id for this environment (P1-4d).
        if (trackedHomeHostId == envId) {
            guardFfi("setHomeHost($envId)", Unit) { handle.setHomeHost(envId) }
        }
        drainCommandsOfLocked(envId)
    }

    override fun setForeground(active: Boolean, nowMs: Long): List<SupervisorAction> = synchronized(lock) {
        val phase = if (active) FfiSupervisorLifecyclePhase.ACTIVE else FfiSupervisorLifecyclePhase.BACKGROUND
        guardFfi("setLifecyclePhase", Unit) {
            handle.setLifecyclePhase(phase, nowMs.coerceAtLeast(0L).toULong())
        }
        drainCommandsLocked()
    }

    override fun onNetworkPathChanged(nowMs: Long): List<SupervisorAction> = synchronized(lock) {
        guardFfi("onNetworkPathChanged", Unit) {
            handle.onNetworkPathChanged(nowMs.coerceAtLeast(0L).toULong())
        }
        drainCommandsLocked()
    }

    override fun tick(nowMs: Long): List<SupervisorAction> = synchronized(lock) {
        guardFfi("tick", Unit) { handle.tick(nowMs.coerceAtLeast(0L).toULong()) }
        drainCommandsLocked()
    }

    private fun hostStateLocked(envId: String): SupervisorHostState =
        guardFfi("hostState($envId)", SupervisorHostState.Disconnected) {
            handle.hostState(envId).toDomain()
        }

    override fun hostState(environmentId: String): SupervisorHostState = synchronized(lock) {
        val envId = clampUtf8Bytes(environmentId)
        if (envId.isEmpty()) SupervisorHostState.Disconnected else hostStateLocked(envId)
    }

    override fun isRevoked(environmentId: String): Boolean = synchronized(lock) {
        clampUtf8Bytes(environmentId) in revokedEnvs
    }

    override fun activeSocketCount(): Int = synchronized(lock) {
        guardFfi("stats", 0) { handle.stats().activeSockets.toInt() }
    }

    override fun trackedSocketId(environmentId: String): String? = synchronized(lock) { trackedSocketByEnv[clampUtf8Bytes(environmentId)] }

    // ---- Wave 17-D: Cross-host Hub failover & one-hop machine interest folding ----

    override fun configureHubFailover(config: RustHubFailoverConfig): Boolean = synchronized(lock) {
        guardFfi("configureHubFailover", false) {
            handle.configureHubFailover(DirectSupervisorFailoverMappers.toFfiConfig(config))
            drainEventsQuietlyLocked()
            true
        }
    }

    override fun setPreferredHub(preferredHubId: String?, nowMs: Long): RustHubFailoverState? = synchronized(lock) {
        val normalizedHubId = preferredHubId?.let(::clampUtf8Bytes)?.takeIf { it.isNotEmpty() }
        guardFfi("setPreferredHub", null) {
            val state = handle.setPreferredHub(normalizedHubId, nowMs.coerceAtLeast(0L).toULong())
            drainEventsQuietlyLocked()
            DirectSupervisorFailoverMappers.mapState(state)
        }
    }

    override fun setHubFailoverCandidates(
        preferredHubId: String?,
        candidates: List<RustHubCandidate>,
        nowMs: Long,
    ): RustHubFailoverState? = synchronized(lock) {
        val normalizedHubId = preferredHubId?.let(::clampUtf8Bytes)?.takeIf { it.isNotEmpty() }
        val normalizedCandidates = candidates.mapNotNull { candidate ->
            val envId = clampUtf8Bytes(candidate.environmentId)
            if (envId.isEmpty()) null else DirectSupervisorFailoverMappers.toFfiCandidate(candidate.copy(environmentId = envId))
        }
        guardFfi("setHubFailoverCandidates", null) {
            val state = handle.setHubFailoverCandidates(
                preferredHubId = normalizedHubId,
                candidates = normalizedCandidates,
                nowMs = nowMs.coerceAtLeast(0L).toULong(),
            )
            drainEventsQuietlyLocked()
            DirectSupervisorFailoverMappers.mapState(state)
        }
    }

    override fun promoteStandbyHub(environmentId: String, nowMs: Long): RustHubFailoverState? = synchronized(lock) {
        val envId = clampUtf8Bytes(environmentId)
        if (envId.isEmpty()) return@synchronized null
        guardFfi("promoteStandbyHub", null) {
            val state = handle.promoteStandbyHub(envId, nowMs.coerceAtLeast(0L).toULong())
            drainEventsQuietlyLocked()
            DirectSupervisorFailoverMappers.mapState(state)
        }
    }

    override fun reportHubHealth(
        environmentId: String,
        health: RustHubHealth,
        nowMs: Long,
    ): RustHubFailoverState? = synchronized(lock) {
        val envId = clampUtf8Bytes(environmentId)
        if (envId.isEmpty()) return@synchronized null
        guardFfi("reportHubHealth", null) {
            val state = handle.reportHubHealth(
                environmentId = envId,
                health = DirectSupervisorFailoverMappers.toFfiHealth(health),
                nowMs = nowMs.coerceAtLeast(0L).toULong(),
            )
            drainEventsQuietlyLocked()
            DirectSupervisorFailoverMappers.mapState(state)
        }
    }

    override fun resetHubFailoverFailures(nowMs: Long): RustHubFailoverState? = synchronized(lock) {
        guardFfi("resetHubFailoverFailures", null) {
            val state = handle.resetHubFailoverFailures(nowMs.coerceAtLeast(0L).toULong())
            drainEventsQuietlyLocked()
            DirectSupervisorFailoverMappers.mapState(state)
        }
    }

    override fun setHubFailbackProbeAllowed(allowed: Boolean, nowMs: Long): RustHubFailoverState? = synchronized(lock) {
        guardFfi("setHubFailbackProbeAllowed", null) {
            val state = handle.setHubFailbackProbeAllowed(allowed, nowMs.coerceAtLeast(0L).toULong())
            drainEventsQuietlyLocked()
            DirectSupervisorFailoverMappers.mapState(state)
        }
    }

    override fun hubFailoverState(): RustHubFailoverState? = synchronized(lock) {
        guardFfi("hubFailoverState", null) {
            DirectSupervisorFailoverMappers.mapState(handle.hubFailoverState())
        }
    }

    override fun hubFailoverNextDeadlineMs(nowMs: Long): Long? = synchronized(lock) {
        guardFfi("hubFailoverNextDeadlineMs", null) {
            handle.hubFailoverNextDeadlineMs(nowMs.coerceAtLeast(0L).toULong())?.toLong()
        }
    }

    override fun hubFailoverWatchedIds(): List<String> = synchronized(lock) {
        guardFfi("hubFailoverWatchedIds", emptyList()) { handle.hubFailoverWatchedIds() }
    }

    override fun foldMachineInterest(
        input: RustMachineInterestInput,
        nowMs: Long,
    ): RustFoldedMachineInterestPlan? = synchronized(lock) {
        val normalizedInput = input.copy(
            routeEnvironmentId = input.routeEnvironmentId?.let(::clampUtf8Bytes)?.takeIf { it.isNotEmpty() },
            explicitPeerId = input.explicitPeerId?.let(::clampUtf8Bytes)?.takeIf { it.isNotEmpty() },
            persistedFocusedEnvironmentId = input.persistedFocusedEnvironmentId?.let(::clampUtf8Bytes)?.takeIf { it.isNotEmpty() },
            visibleEnvironmentIds = input.visibleEnvironmentIds.map(::clampUtf8Bytes).filter { it.isNotEmpty() },
        )
        guardFfi("foldMachineInterest", null) {
            val plan = handle.foldMachineInterest(
                input = DirectSupervisorFailoverMappers.toFfiInterestInput(normalizedInput),
                nowMs = nowMs.coerceAtLeast(0L).toULong(),
            )
            drainEventsQuietlyLocked()
            DirectSupervisorFailoverMappers.mapPlan(plan)
        }
    }

    override fun foldInterestLevels(
        levels: List<RustMachineInterestLevel>,
        hidden: Boolean,
    ): RustMachineInterestLevel? = synchronized(lock) {
        guardFfi("foldInterestLevels", null) {
            val res = handle.foldInterestLevels(
                levels = levels.map(DirectSupervisorFailoverMappers::toFfiInterestLevel),
                hidden = hidden,
            )
            DirectSupervisorFailoverMappers.mapInterestLevel(res)
        }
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
