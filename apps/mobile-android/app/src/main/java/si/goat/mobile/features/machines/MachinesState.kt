package si.goat.mobile.features.machines

import si.goat.mobile.core.ConnectionRouteKind

enum class MachineConnectionStatus(val label: String) {
    ONLINE("Online"),
    CONNECTING("Connecting"),
    DEGRADED("Degraded"),
    OFFLINE("Offline"),
    AUTH_EXPIRED("Auth Expired"),
}

data class MachineHostItem(
    val id: String,
    val name: String,
    val hostAddress: String,
    val osLabel: String,
    val routeKind: ConnectionRouteKind,
    val status: MachineConnectionStatus,
    val latencyMillis: Int?,
    val isSelected: Boolean,
    val isHomeHost: Boolean,
    val activeBotCount: Int,
    val activeThreadCount: Int,
    val lastSeenLabel: String,
)

data class MachinesSnapshot(
    val hosts: List<MachineHostItem>,
    val forgottenHosts: List<MachineHostItem> = emptyList(),
    val isOffline: Boolean = false,
) {
    val onlineCount: Int
        get() = hosts.count { it.status == MachineConnectionStatus.ONLINE }

    val homeHost: MachineHostItem?
        get() = hosts.firstOrNull { it.isHomeHost }

    val selectedHost: MachineHostItem?
        get() = hosts.firstOrNull { it.isSelected }
}

enum class MachinesFilterOption(val label: String) {
    ALL("All"),
    ONLINE("Online"),
    DIRECT("Direct"),
    RELAY("Relay"),
}

sealed interface MachinesLoadState {
    data object Idle : MachinesLoadState
    data object Loading : MachinesLoadState
    data class Loaded(val snapshot: MachinesSnapshot) : MachinesLoadState
    data class Failed(val message: String) : MachinesLoadState
}

sealed interface PendingMachineConfirmation {
    val title: String
    val message: String
    val confirmButtonTitle: String

    data class ForgetHost(
        val id: String,
        val name: String,
        val isHomeHost: Boolean,
    ) : PendingMachineConfirmation {
        override val title: String = "Forget $name?"
        override val message: String = buildString {
            append("Local pairing state for $name will be detached from active connections.")
            if (isHomeHost) {
                append(" Home host designation will move to the next available machine.")
            }
            append(" You can re-add it from Recently Forgotten or pair again.")
        }
        override val confirmButtonTitle: String = "Forget Machine"
    }
}

data class MachinesUiState(
    val filter: MachinesFilterOption = MachinesFilterOption.ALL,
    val searchQuery: String = "",
    val loadState: MachinesLoadState = MachinesLoadState.Idle,
    val pendingConfirmation: PendingMachineConfirmation? = null,
    val busyHostId: String? = null,
    val statusBannerMessage: String? = null,
    val actionErrorMessage: String? = null,
) {
    val snapshot: MachinesSnapshot?
        get() = (loadState as? MachinesLoadState.Loaded)?.snapshot

    val filteredHosts: List<MachineHostItem>
        get() {
            val hosts = snapshot?.hosts ?: return emptyList()
            val query = searchQuery.trim().lowercase()
            return hosts.filter { host ->
                val matchesFilter = when (filter) {
                    MachinesFilterOption.ALL -> true
                    MachinesFilterOption.ONLINE -> host.status == MachineConnectionStatus.ONLINE
                    MachinesFilterOption.DIRECT ->
                        host.routeKind == ConnectionRouteKind.DIRECT_LAN ||
                            host.routeKind == ConnectionRouteKind.TAILSCALE
                    MachinesFilterOption.RELAY -> host.routeKind == ConnectionRouteKind.PEN_RELAY
                }
                if (!matchesFilter) return@filter false
                if (query.isEmpty()) return@filter true
                host.name.lowercase().contains(query) ||
                    host.hostAddress.lowercase().contains(query) ||
                    host.routeKind.label.lowercase().contains(query)
            }
        }
}
