package si.goat.mobile.features.threads.newtask

import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.core.transport.SupervisorHostState

/**
 * RN EnvironmentConnectionPhase of a paired machine. The first dial is CONNECTING and the one after a single failure is
 * RECONNECTING; a machine that failed twice is OFFLINE, so nothing waits for one that is switched off. With more machines
 * than sockets the phone dials only the selected one by itself, and the others are OFFLINE until someone asks for them.
 */
internal fun newTaskHostPhase(runtime: LiveGoatCoreClientRuntime, host: PersistedPairedHost): NewTaskConnectionPhase {
    val id = host.environmentId
    val pending = runtime.hasPendingSocket(id)
    return when {
        runtime.isDirectlyConnected(id) -> NewTaskConnectionPhase.CONNECTED
        runtime.reconnect.isRevoked(id) -> NewTaskConnectionPhase.ERROR
        !host.isEnabled || runtime.reconnect.isUserDisconnected(id) -> NewTaskConnectionPhase.OFFLINE
        !pending && !runtime.dialsByItself(id) -> NewTaskConnectionPhase.OFFLINE
        else -> when (val state = runtime.connectionStateFor(id)) {
            // Without a socket this attempt failed already and the next one is not scheduled yet.
            is SupervisorHostState.Connecting -> afterFailures(if (pending) state.attempt - 1 else state.attempt)
            is SupervisorHostState.Backoff -> afterFailures(state.attempt)
            // The app is in the background and dials again when it returns.
            is SupervisorHostState.Suspended -> NewTaskConnectionPhase.RECONNECTING
            is SupervisorHostState.CircuitOpen -> NewTaskConnectionPhase.OFFLINE
            is SupervisorHostState.Connected, SupervisorHostState.Disconnected ->
                // A machine read from storage that was not dialed yet is about to be.
                if (pending || id !in runtime.managedHosts) NewTaskConnectionPhase.CONNECTING else NewTaskConnectionPhase.OFFLINE
        }
    }
}

private fun afterFailures(count: Int): NewTaskConnectionPhase = when {
    count <= 0 -> NewTaskConnectionPhase.CONNECTING
    count == 1 -> NewTaskConnectionPhase.RECONNECTING
    else -> NewTaskConnectionPhase.OFFLINE
}

private fun LiveGoatCoreClientRuntime.dialsByItself(id: String): Boolean =
    id == activeEnvironmentId || id == reconnect.currentHomeHostId() ||
        allHostsProvider().size <= LiveGoatCoreClientReconnect.MAX_ACTIVE_MOBILE_SOCKETS
