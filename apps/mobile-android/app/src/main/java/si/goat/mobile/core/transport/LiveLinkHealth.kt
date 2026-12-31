package si.goat.mobile.core.transport

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.transformLatest
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.copyWhileShared
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntimeSocketLifecycle

/**
 * What the supervisor knows about each connection, and the second socket that takes the place of a doubtful one. The older socket
 * keeps its subscriptions until the second one is open. Both belong to one computer: `attachedSockets` has the older one,
 * `pendingSockets` the second.
 */
internal class LiveLinkHealth(private val rt: LiveGoatCoreClientRuntime) {
    private val changes = MutableStateFlow(0L)
    /** Sockets that gave no answer and only stay until the second one is open or failed. */
    private val condemned = ConcurrentHashMap<String, String>()
    private val keysOfSecond = ConcurrentHashMap<String, LiveGoatCoreClientRuntime.DialledKeys>()
    /** Whatever was asked before says nothing about the network or the tunnel of now. */
    @Volatile private var provenFromMs = Long.MIN_VALUE

    private val link get() = rt.reconnect.link
    private val legs get() = rt.reconnect.legs

    // ---- What the screens say ----

    /** Follows whether [environmentId], or the computer that carries it, may be called slow. */
    @OptIn(ExperimentalCoroutinesApi::class)
    fun observeSlowNotice(environmentId: String): Flow<Boolean> = changes.transformLatest {
        while (true) {
            val health = health(environmentId)
            emit(health?.showSlowNotice == true)
            val waitMs = health?.let(::recheckInMs) ?: break
            val before = rt.clockMs()
            delay(waitMs)
            if (rt.clockMs() - before < waitMs / 2) break // A clock that stands still, as in a test.
        }
    }.distinctUntilChanged()

    fun health(environmentId: String): LinkHealth? {
        val carrier = if (rt.attachedSockets.containsKey(environmentId)) environmentId else rt.resolveTransportAndMachine(environmentId).first ?: environmentId
        val now = rt.clockMs()
        progress(carrier)?.let { link.onInboundProgress(carrier, rt.reconnect.linkSocketId(carrier), it.idleMs, it.uplinkBusy, now) }
        return link.linkHealth(carrier, now)
    }

    /** Null when only an event can change the answer. */
    private fun recheckInMs(health: LinkHealth): Long? = when (health.phase) {
        LinkPhase.PROBING, LinkPhase.DEGRADED -> RECHECK_MS
        LinkPhase.RECONNECTING -> if (health.showSlowNotice) null else (LocalLinkHealth.RECONNECTING_NOTICE_MS - health.phaseElapsedMs).coerceAtLeast(MIN_RECHECK_MS)
        else -> null
    }

    private fun changed() = changes.update { it + 1 }

    // ---- What the supervisor hears ----

    /** Bytes that arrive count, also in the middle of a frame. Without them, the last frame does. */
    fun progress(environmentId: String): LinkProgress? {
        val attached = rt.attachedSockets[environmentId] ?: return null
        val socket = rt.bridge.socketLinkHealth(attached.socketId)
        val now = rt.clockMs()
        val idleMs = socket?.idleMs ?: (now - (rt.lastInboundFrameMsByEnv[environmentId] ?: 0L)).coerceAtLeast(0L)
        val wholeAtMs = rt.fastRecovery.lastFrameMs(environmentId)
        val isPartial = socket != null && idleMs < PARTIAL_STALL_MS && now - idleMs > wholeAtMs
        return LinkProgress(idleMs, socket?.uplinkBusy == true || rt.fastRecovery.isSending(environmentId), wholeAtMs.takeIf { isPartial })
    }

    fun onAsked(environmentId: String) { link.noteAsked(environmentId, rt.clockMs()); changed() }

    /** The computer answered a question that was asked at [askedAtMs]. */
    fun onAnswer(environmentId: String, askedAtMs: Long) {
        if (askedAtMs < provenFromMs) return
        condemned.remove(environmentId)
        link.onKeepalivePong(environmentId, rt.reconnect.linkSocketId(environmentId), rt.clockMs())
        // This answer can withdraw the second dial, which is told only to whoever asks for the actions.
        if (legs.isSecondOut(environmentId)) rt.reconnect.tickSupervisor(rt.clockMs())
        changed()
    }

    fun setSyncing(environmentId: String, isSyncing: Boolean) {
        if (environmentId.isBlank()) return
        link.setHostSyncing(environmentId, isSyncing, rt.clockMs())
        changed()
    }

    fun onForegroundWake() = afterChange { rt.reconnect.onForegroundWake(it) }
    fun onNetworkPathChange() = afterChange { rt.reconnect.onNetworkPathChange(it) }

    private fun afterChange(tell: (Long) -> Unit) {
        if (!rt.reconnect.isForeground()) return
        val now = rt.clockMs()
        provenFromMs = now
        tell(now)
        changed()
    }

    fun onDialling(environmentId: String) { link.noteDialling(environmentId, rt.clockMs()); changed() }
    fun onLost(environmentId: String) {
        condemned.remove(environmentId)
        // A dial that goes on from here is an ordinary one.
        if (rt.hasPendingSocket(environmentId)) legs.onOlderLost(environmentId) else legs.release(environmentId)
        link.noteLost(environmentId, rt.clockMs())
        changed()
    }

    fun onAttached(environmentId: String, socketId: String) {
        condemned.remove(environmentId)
        keysOfSecond.remove(environmentId)?.takeIf { it.socketId == socketId }?.let { rt.dialledKeysByEnv[environmentId] = it }
        link.noteConnected(environmentId)
        changed()
    }

    // ---- The second socket ----

    /** The supervisor asked for the second socket that is on its way, and still waits for that one. */
    fun isSecondAnnounced(environmentId: String): Boolean =
        legs[environmentId]?.let { it.isSecond && it.id == rt.reconnect.trackedSocketId(environmentId) } == true

    /** Whether the supervisor withdrew the dial that [socketId] came of. Asked under the dial lock, before that socket is used. */
    fun refuses(environmentId: String, socketId: String): Boolean {
        if (legs[environmentId]?.let { it.socketId == socketId && !it.isOwnDial } != true) return false
        if (link.ownsKeepaliveDeadline) rt.reconnect.tickSupervisor(rt.clockMs())
        val now = legs[environmentId] // The tick can have given this socket a newer id.
        if (now?.socketId == socketId && !now.isWithdrawn) {
            // Another thread can have read the close before this dial was known here. Without an open socket the supervisor wants any dial.
            val isWanted = !now.isSecond || !link.ownsKeepaliveDeadline || !countsOnOpenSocket(environmentId) ||
                now.id == rt.reconnect.trackedSocketId(environmentId)
            if (isWanted) return false
            closeSecond(environmentId, WITHDRAWN_REASON)
        }
        legs.refuse(environmentId)
        return true
    }

    private fun countsOnOpenSocket(environmentId: String) = rt.reconnect.supervisorState(environmentId) is SupervisorHostState.Connected

    private fun hasSecond(environmentId: String) = rt.attachedSockets.containsKey(environmentId) && rt.hasPendingSocket(environmentId)

    /**
     * Dials a second socket beside the open one. Never while something is sent, because the upload would end with its socket, and
     * never while the relay refuses more (4430). [leg] is the supervisor's id of the socket when it asked for one.
     */
    fun dialSecond(environmentId: String, leg: String?) = synchronized(rt.dialLock(environmentId)) {
        if (leg != null && !legs.claim(environmentId, leg)) return@synchronized
        val pending = rt.pendingSockets[environmentId]
        // The supervisor gave the open socket up and starts over. The dial that is on its way already is the one it asks for.
        val isAsked = leg != null && leg == rt.reconnect.trackedSocketId(environmentId) // It can have started over while this waited for the lock.
        if (isAsked && pending != null && !countsOnOpenSocket(environmentId) && legs[environmentId]?.isWithdrawn != true) {
            legs.adopt(environmentId, leg, pending, isSecond = rt.attachedSockets.containsKey(environmentId))
            return@synchronized
        }
        val host = rt.hostLookup(environmentId)
        val isWelcome = host != null && rt.attachedSockets.containsKey(environmentId) && !rt.hasPendingSocket(environmentId) &&
            rt.reconnect.mayDialSecond(environmentId, rt.clockMs()) && progress(environmentId)?.uplinkBusy != true
        if (!isWelcome) return@synchronized tellClosed(environmentId, leg, null, "not_dialled")
        if (leg != null) legs.expect(environmentId, leg, isSecond = true)
        try {
            rt.dialHost(host!!)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            GoatCoreLog.w("Could not dial a second socket env=$environmentId")
        }
        if (!rt.hasPendingSocket(environmentId) && legs[environmentId] != null) onSecondFailed(environmentId, null, "not_dialled")
    }

    /** Ends only the Pen socket of [leg]. [next] takes its place under the same lock, so that no other dial comes in between. */
    fun onWithdrawn(environmentId: String, leg: String, next: String?) = synchronized(rt.dialLock(environmentId)) {
        val ended = legs.finish(environmentId, leg)
        val socketId = ended?.socketId
        val isEnded = socketId != null && rt.pendingSockets.remove(environmentId, socketId)
        if (socketId != null && isEnded) {
            rt.pendingSocketOpenedAtMs.remove(environmentId)
            keysOfSecond.remove(environmentId)
            runCatching { rt.bridge.closePenSocket(socketId, 1000, WITHDRAWN_REASON) }
        }
        if (rt.attachedSockets.containsKey(environmentId)) {
            if (next != null) dialSecond(environmentId, next)
            if (!rt.hasPendingSocket(environmentId)) goOnWithOlder(environmentId, WITHDRAWN_REASON)
        } else {
            if (next != null && legs.claim(environmentId, next) && !rt.hasPendingSocket(environmentId)) dialReserved(environmentId, next)
            if (isEnded && !rt.hasPendingSocket(environmentId)) onOnlyDialGone(environmentId, ended?.withdrawnFor)
        }
        changed()
    }

    private fun dialReserved(environmentId: String, leg: String) {
        val host = rt.hostLookup(environmentId)
        if (host?.isEnabled == true && rt.reconnect.mayDialSecond(environmentId, rt.clockMs())) {
            legs.expect(environmentId, leg, isSecond = false, isReserved = true)
            try {
                rt.dialHost(host)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                GoatCoreLog.w("Could not dial again env=$environmentId")
            }
        }
        if (rt.hasPendingSocket(environmentId)) return
        legs.release(environmentId)
        rt.reconnect.scheduleBackoffIfEligible(environmentId, reason = "not_dialled")
    }

    private fun onOnlyDialGone(environmentId: String, reason: SupervisorEvictionKind?) {
        // A replaced one gave its slot to another computer.
        if (reason == SupervisorEvictionKind.RACE_LOST) rt.reconnect.scheduleBackoffIfEligible(environmentId)
        if (rt.activeEnvironmentId == environmentId) {
            rt.workspaceFlow.update { it.copy(connectionState = CoreConnectionState.Disconnected, isOffline = true) }
        }
        rt.rebuildHostList()
        rt.reconnect.armOfflineWatchdog()
    }

    private fun goOnWithOlder(environmentId: String, reason: String) {
        val attached = rt.attachedSockets[environmentId] ?: return
        val isWatched = rt.reconnect.keepalive.sockets[environmentId]?.monitor?.isSameSocketConnected?.invoke() == true
        if (condemned.remove(environmentId) == attached.socketId) rt.fastRecovery.replace(attached, reason)
        else if (!isWatched) LiveGoatCoreClientRuntimeSocketLifecycle.startQuietKeepalive(rt, attached)
    }

    /** The keys of the open socket stay in use until the second one takes over. */
    fun onSecondDialled(environmentId: String, keys: LiveGoatCoreClientRuntime.DialledKeys) {
        keysOfSecond[environmentId] = keys
        rt.scope.launch {
            delay(rt.reconnect.dialTimeoutMs(environmentId))
            synchronized(rt.dialLock(environmentId)) {
                // Without the older socket it is an ordinary dial, which the reconnect timers follow.
                if (rt.pendingSockets[environmentId] == keys.socketId && rt.attachedSockets.containsKey(environmentId)) {
                    rt.fastRecovery.onDialStalled(environmentId)
                    closeSecond(environmentId, "pending_dial_timeout")
                }
            }
        }
    }

    /** The older socket goes on. When it already failed its own question, nothing is left to wait for. */
    fun onSecondFailed(environmentId: String, closeCode: Int?, reason: String) {
        keysOfSecond.remove(environmentId)
        val leg = legs.release(environmentId)
        if (leg?.isWithdrawn != true) tellClosed(environmentId, leg?.id, closeCode, reason)
        val attached = rt.attachedSockets[environmentId]
        if (attached != null) {
            if (condemned.remove(environmentId) == attached.socketId) rt.fastRecovery.replace(attached, reason)
            else LiveGoatCoreClientRuntimeSocketLifecycle.startQuietKeepalive(rt, attached) // The question that failed ended its watch.
        }
        changed()
    }

    private fun tellClosed(environmentId: String, leg: String?, closeCode: Int?, reason: String) {
        if (leg != null) link.onReplacementClosed(environmentId, leg, closeCode, reason, rt.clockMs())
    }

    /** [dead] gave no answer. True when a second socket is on its way: then [dead] stays until that one is open or failed. */
    fun waitsForSecond(dead: LiveGoatCoreClientRuntime.AttachedSocket): Boolean {
        if (!hasSecond(dead.environmentId)) return false
        condemned[dead.environmentId] = dead.socketId
        changed()
        return true
    }

    /** An upload begins over the open socket, which must then not be replaced under it. */
    fun onUploadStarts(environmentId: String) = synchronized(rt.dialLock(environmentId)) {
        if (hasSecond(environmentId) && !condemned.containsKey(environmentId)) closeSecond(environmentId, "upload_started")
    }

    /** Nothing dials in the background. */
    fun onBackground() {
        for (id in rt.attachedSockets.keys.copyWhileShared()) synchronized(rt.dialLock(id)) {
            condemned.remove(id)
            if (hasSecond(id)) closeSecond(id, "background")
        }
        changed()
    }

    private fun closeSecond(environmentId: String, reason: String) {
        val second = rt.pendingSockets.remove(environmentId) ?: return
        rt.pendingSocketOpenedAtMs.remove(environmentId)
        runCatching { rt.bridge.closePenSocket(second, 1000, reason) }
        onSecondFailed(environmentId, null, reason)
    }

    /** The screens keep their subscriptions, but nothing answers what was asked over the older socket. It is not sent again. */
    fun onTakenOver(environmentId: String, older: LiveGoatCoreClientRuntime.AttachedSocket) {
        rt.rpc.failPendingRpcsForEnvironment(environmentId, "The connection was replaced.", isHostGone = false)
        runCatching { rt.bridge.closePenSocket(older.socketId, 1000, LiveGoatCoreClientRuntimeSocketLifecycle.REPLACED_REASON) }
        // A live picture is the exception. Its stream ended with the older socket, and its view asks for a new one.
        rt.frames.notifyPreviewEnvironmentDisconnected(environmentId)
    }

    private companion object {
        const val RECHECK_MS = 1_000L
        const val MIN_RECHECK_MS = 100L
        const val PARTIAL_STALL_MS = 3_000L
        const val WITHDRAWN_REASON = "withdrawn"
    }
}
