package si.goat.mobile.features.machines

import si.goat.mobile.core.ConnectionRouteKind
import si.goat.mobile.features.settings.M4CCutoverGateProvider
import si.goat.mobile.features.settings.M4CCutoverGateStatus
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError

interface MachinesService {
    suspend fun loadMachines(): M4CResult<MachinesSnapshot>
    suspend fun selectMachine(id: String): M4CResult<MachinesSnapshot>
    suspend fun setHomeMachine(id: String): M4CResult<MachinesSnapshot>
    suspend fun reconnectMachine(id: String): M4CResult<MachinesSnapshot>
    suspend fun forgetMachine(id: String): M4CResult<MachinesSnapshot>
    suspend fun reAddMachine(id: String): M4CResult<MachinesSnapshot>
}

class UnconfiguredMachinesService : MachinesService {
    override suspend fun loadMachines(): M4CResult<MachinesSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("loadMachines"))

    override suspend fun selectMachine(id: String): M4CResult<MachinesSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("selectMachine($id)"))

    override suspend fun setHomeMachine(id: String): M4CResult<MachinesSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("setHomeMachine($id)"))

    override suspend fun reconnectMachine(id: String): M4CResult<MachinesSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("reconnectMachine($id)"))

    override suspend fun forgetMachine(id: String): M4CResult<MachinesSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("forgetMachine($id)"))

    override suspend fun reAddMachine(id: String): M4CResult<MachinesSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("reAddMachine($id)"))
}

class CutoverGatedMachinesService(
    private val underlying: MachinesService,
    private val cutoverGate: M4CCutoverGateProvider,
) : MachinesService {
    private suspend inline fun <T> guarded(
        operation: String,
        block: () -> M4CResult<T>,
    ): M4CResult<T> = when (val gate = cutoverGate.evaluate(operation)) {
        M4CCutoverGateStatus.Allowed -> block()
        is M4CCutoverGateStatus.Blocked -> M4CResult.Failure(M4CServiceError.CutoverBlocked(gate.reason))
    }

    override suspend fun loadMachines(): M4CResult<MachinesSnapshot> =
        guarded("loading machines") { underlying.loadMachines() }

    override suspend fun selectMachine(id: String): M4CResult<MachinesSnapshot> =
        guarded("selecting machine") { underlying.selectMachine(id) }

    override suspend fun setHomeMachine(id: String): M4CResult<MachinesSnapshot> =
        guarded("setting home machine") { underlying.setHomeMachine(id) }

    override suspend fun reconnectMachine(id: String): M4CResult<MachinesSnapshot> =
        guarded("reconnecting machine") { underlying.reconnectMachine(id) }

    override suspend fun forgetMachine(id: String): M4CResult<MachinesSnapshot> =
        guarded("forgetting machine") { underlying.forgetMachine(id) }

    override suspend fun reAddMachine(id: String): M4CResult<MachinesSnapshot> =
        guarded("re-adding machine") { underlying.reAddMachine(id) }
}

class PreviewMachinesService(
    initialSnapshot: MachinesSnapshot = defaultSnapshot(),
) : MachinesService {
    private val lock = Any()
    private var snapshot: MachinesSnapshot = initialSnapshot

    @Volatile
    var forcedError: M4CServiceError? = null

    private inline fun mutate(transform: (MachinesSnapshot) -> M4CResult<MachinesSnapshot>): M4CResult<MachinesSnapshot> {
        forcedError?.let { return M4CResult.Failure(it) }
        return synchronized(lock) {
            val res = transform(snapshot)
            if (res is M4CResult.Success) {
                snapshot = res.value
            }
            res
        }
    }

    override suspend fun loadMachines(): M4CResult<MachinesSnapshot> = mutate { M4CResult.Success(it) }

    override suspend fun selectMachine(id: String): M4CResult<MachinesSnapshot> = mutate { current ->
        if (current.hosts.none { it.id == id }) {
            return@mutate M4CResult.Failure(M4CServiceError.NotFound("Machine $id"))
        }
        val updated = current.hosts.map { it.copy(isSelected = it.id == id) }
        M4CResult.Success(current.copy(hosts = updated))
    }

    override suspend fun setHomeMachine(id: String): M4CResult<MachinesSnapshot> = mutate { current ->
        if (current.hosts.none { it.id == id }) {
            return@mutate M4CResult.Failure(M4CServiceError.NotFound("Machine $id"))
        }
        val updated = current.hosts.map { it.copy(isHomeHost = it.id == id) }
        M4CResult.Success(current.copy(hosts = updated))
    }

    override suspend fun reconnectMachine(id: String): M4CResult<MachinesSnapshot> = mutate { current ->
        if (current.hosts.none { it.id == id }) {
            return@mutate M4CResult.Failure(M4CServiceError.NotFound("Machine $id"))
        }
        val updated = current.hosts.map { host ->
            if (host.id != id) {
                host
            } else {
                val nextLatency = when (host.routeKind) {
                    ConnectionRouteKind.DIRECT_LAN -> 9
                    ConnectionRouteKind.TAILSCALE -> 26
                    ConnectionRouteKind.PEN_RELAY, ConnectionRouteKind.OFFLINE -> 54
                }
                host.copy(
                    status = MachineConnectionStatus.ONLINE,
                    latencyMillis = nextLatency,
                    lastSeenLabel = "Just now",
                )
            }
        }
        M4CResult.Success(current.copy(hosts = updated, isOffline = false))
    }

    override suspend fun forgetMachine(id: String): M4CResult<MachinesSnapshot> = mutate { current ->
        val removed = current.hosts.firstOrNull { it.id == id }
            ?: return@mutate M4CResult.Failure(M4CServiceError.NotFound("Machine $id"))
        var remaining = current.hosts.filter { it.id != id }
        if (removed.isSelected && remaining.isNotEmpty()) {
            val firstId = remaining.first().id
            remaining = remaining.map { it.copy(isSelected = it.id == firstId) }
        }
        if (removed.isHomeHost && remaining.isNotEmpty()) {
            val firstId = remaining.first().id
            remaining = remaining.map { it.copy(isHomeHost = it.id == firstId) }
        }
        val detached = removed.copy(
            status = MachineConnectionStatus.OFFLINE,
            latencyMillis = null,
            isSelected = false,
            isHomeHost = false,
            lastSeenLabel = "Forgotten",
        )
        val nextForgotten = listOf(detached) + current.forgottenHosts.filter { it.id != id }
        M4CResult.Success(current.copy(hosts = remaining, forgottenHosts = nextForgotten))
    }

    override suspend fun reAddMachine(id: String): M4CResult<MachinesSnapshot> = mutate { current ->
        val restored = current.forgottenHosts.firstOrNull { it.id == id }
            ?: return@mutate M4CResult.Failure(M4CServiceError.NotFound("Forgotten machine $id"))
        val nextLatency = when (restored.routeKind) {
            ConnectionRouteKind.DIRECT_LAN -> 10
            ConnectionRouteKind.TAILSCALE -> 28
            ConnectionRouteKind.PEN_RELAY, ConnectionRouteKind.OFFLINE -> 58
        }
        val active = restored.copy(
            status = MachineConnectionStatus.ONLINE,
            latencyMillis = nextLatency,
            isSelected = current.hosts.isEmpty(),
            isHomeHost = current.hosts.isEmpty(),
            lastSeenLabel = "Re-added just now",
        )
        M4CResult.Success(
            current.copy(
                hosts = current.hosts + active,
                forgottenHosts = current.forgottenHosts.filter { it.id != id },
            ),
        )
    }

    companion object {
        fun defaultSnapshot(): MachinesSnapshot = MachinesSnapshot(
            hosts = listOf(
                MachineHostItem(
                    id = "host-mac-studio",
                    name = "mac-studio",
                    hostAddress = "192.168.1.42:8443",
                    osLabel = "macOS 15.4 · Apple M2 Ultra",
                    routeKind = ConnectionRouteKind.DIRECT_LAN,
                    status = MachineConnectionStatus.ONLINE,
                    latencyMillis = 8,
                    isSelected = true,
                    isHomeHost = true,
                    activeBotCount = 3,
                    activeThreadCount = 7,
                    lastSeenLabel = "Just now",
                ),
                MachineHostItem(
                    id = "host-cc-05",
                    name = "cc-linux-05",
                    hostAddress = "100.84.12.5:8443",
                    osLabel = "Ubuntu 24.04 · x86_64",
                    routeKind = ConnectionRouteKind.TAILSCALE,
                    status = MachineConnectionStatus.ONLINE,
                    latencyMillis = 24,
                    isSelected = false,
                    isHomeHost = false,
                    activeBotCount = 2,
                    activeThreadCount = 4,
                    lastSeenLabel = "Just now",
                ),
                MachineHostItem(
                    id = "host-gpu-relay",
                    name = "gpu-worker-02",
                    hostAddress = "relay.goat.si/node-gpu02",
                    osLabel = "Ubuntu 24.04 · RTX 4090",
                    routeKind = ConnectionRouteKind.PEN_RELAY,
                    status = MachineConnectionStatus.DEGRADED,
                    latencyMillis = 86,
                    isSelected = false,
                    isHomeHost = false,
                    activeBotCount = 1,
                    activeThreadCount = 2,
                    lastSeenLabel = "1m ago",
                ),
                MachineHostItem(
                    id = "host-mbp-travel",
                    name = "mbp-travel",
                    hostAddress = "100.84.19.11:8443",
                    osLabel = "macOS 15.4 · Apple M4 Max",
                    routeKind = ConnectionRouteKind.TAILSCALE,
                    status = MachineConnectionStatus.OFFLINE,
                    latencyMillis = null,
                    isSelected = false,
                    isHomeHost = false,
                    activeBotCount = 0,
                    activeThreadCount = 1,
                    lastSeenLabel = "3h ago",
                ),
            ),
            forgottenHosts = emptyList(),
            isOffline = false,
        )
    }
}
