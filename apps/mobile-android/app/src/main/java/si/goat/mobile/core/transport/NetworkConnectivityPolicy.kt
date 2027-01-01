package si.goat.mobile.core.transport

import kotlinx.coroutines.flow.update
import si.goat.mobile.core.copyWhileShared
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntimeSocketLifecycle

/**
 * Android roaming and total-loss connectivity policy matching iOS path debouncing: fails stalled
 * RPCs immediately on sustained network loss, frees supervisor slots, and preserves valid cursors.
 */
internal object NetworkConnectivityPolicy {
    const val CAPTIVE_PORTAL_TOKEN: String = "captive_portal"
    private const val NETWORK_LOST_CLOSE_CODE: Int = 1006

    fun isCaptivePortalFingerprint(fingerprint: String?): Boolean =
        fingerprint != null && fingerprint.split('|').any { it == CAPTIVE_PORTAL_TOKEN }

    fun hasHealthyForegroundConnections(rt: LiveGoatCoreClientRuntime): Boolean {
        if (rt.reconnect.isNetworkOffline() || rt.attachedSockets.isEmpty() || rt.pendingSockets.isNotEmpty()) return false
        val homeId = rt.reconnect.currentHomeHostId() ?: rt.activeEnvironmentId
        return homeId == null || rt.attachedSockets.containsKey(homeId)
    }

    /** Handles confirmed total network loss: closes dead sockets, frees supervisor slots, fails stalled RPCs, and preserves cursors. */
    fun handleTotalNetworkLoss(rt: LiveGoatCoreClientRuntime, reason: String = "network_lost") {
        rt.reconnect.setNetworkOffline(true)
        val nowMs = rt.clockMs()
        val envIds = LinkedHashSet<String>().apply {
            addAll(rt.attachedSockets.keys.copyWhileShared())
            addAll(rt.pendingSockets.keys.copyWhileShared())
            rt.allHostsProvider().forEach { add(it.environmentId) }
        }
        var closedActive = 0
        var cancelledPending = 0
        for (envId in envIds) {
            synchronized(rt.dialLock(envId)) {
                val pending = rt.pendingSockets.remove(envId)
                if (pending != null) {
                    rt.pendingSocketOpenedAtMs.remove(envId)
                    runCatching { rt.bridge.closePenSocket(pending, NETWORK_LOST_CLOSE_CODE, reason) }
                    runCatching { rt.bridge.onSocketClosed(envId, pending, 0L, NETWORK_LOST_CLOSE_CODE, reason, nowMs) }
                    cancelledPending += 1
                }
                val active = rt.attachedSockets.remove(envId)
                if (active != null) {
                    LiveGoatCoreClientRuntimeSocketLifecycle.clearRemoteCardsOwner(rt, envId)
                    rt.activeTransportPathByEnv.remove(envId)
                    rt.frames.botRoster.disconnect(envId, active.socketId)
                    rt.connectedSocketIdsByEnv.remove(envId, active.socketId)
                    rt.linkHealth.onLost(envId)
                    rt.firstCards.endConnection(envId)
                    runCatching { rt.bridge.closePenSocket(active.socketId, NETWORK_LOST_CLOSE_CODE, reason) }
                    runCatching { rt.bridge.onSocketClosed(envId, active.socketId, active.attachmentEpoch, NETWORK_LOST_CLOSE_CODE, reason, nowMs) }
                    // Non-4401 close preserves retained subscriptions and valid cardsCursor.
                    rt.rpcCoordinator.onSocketClosed(envId, active.socketId, closeCode = NETWORK_LOST_CLOSE_CODE)
                    rt.frames.onEnvironmentDisconnected(envId)
                    rt.frames.fleetState.markHubDisconnected(envId)
                    rt.frames.notifyPreviewEnvironmentDisconnected(envId)
                    closedActive += 1
                }
                if (active != null || pending != null) {
                    rt.reconnect.onNetworkLostForHost(envId, NETWORK_LOST_CLOSE_CODE, reason, nowMs)
                } else {
                    rt.reconnect.cancelPendingTimer(envId)
                    rt.reconnect.unregisterKeepaliveMonitor(envId)
                    rt.reconnect.legs.release(envId)
                }
                // Fail stalled in-flight writes/RPCs fast instead of hanging 15-45s.
                rt.rpc.failPendingRpcsForEnvironment(envId, "Network connection lost.", isHostGone = true)
            }
        }
        rt.subscribedThreads.clear()
        rt.threadSubIdsByScopedId.clear()
        rt.workspaceFlow.update {
            it.copy(connectionState = CoreConnectionState.Disconnected, isOffline = true)
        }
        for (flow in rt.threadFlows.values) {
            flow.update { cur -> if (cur == null || cur.isOffline) cur else cur.copy(isOffline = true) }
        }
        rt.rebuildHostList()
        GoatCoreLog.w("Total network loss handled reason=$reason closedActive=$closedActive cancelledPending=$cancelledPending")
    }
}
