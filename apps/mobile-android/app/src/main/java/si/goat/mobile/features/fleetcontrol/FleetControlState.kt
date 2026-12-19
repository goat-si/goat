package si.goat.mobile.features.fleetcontrol

import androidx.compose.runtime.Immutable

enum class FleetAgentStatus(val label: String) {
    RUNNING("Running"),
    PAUSED("Paused"),
    NEEDS_ATTENTION("Needs Attention"),
    IDLE("Idle"),
    OFFLINE("Offline"),
}

enum class FleetRoutineStatus(val label: String) {
    ACTIVE("Active"),
    PAUSED("Paused"),
    FAILED("Failed"),
}

@Immutable
data class FleetAgentItem(
    val id: String,
    val name: String,
    val roleSummary: String,
    val machineName: String,
    val ownerLabel: String,
    val isMyAgent: Boolean,
    val status: FleetAgentStatus,
    val activeRunsCount: Int,
    val modelLabel: String,
    val lastActivityLabel: String,
) {
    val isPaused: Boolean
        get() = status == FleetAgentStatus.PAUSED
}

@Immutable
data class ScheduledRoutineItem(
    val id: String,
    val name: String,
    val botId: String,
    val botName: String,
    val machineName: String,
    val cadenceLabel: String,
    val nextRunLabel: String,
    val lastOutcomeLabel: String,
    val status: FleetRoutineStatus,
    val isMyAgent: Boolean,
) {
    val isPaused: Boolean
        get() = status == FleetRoutineStatus.PAUSED
}

@Immutable
data class FleetControlSnapshot(
    val agents: List<FleetAgentItem>,
    val routines: List<ScheduledRoutineItem>,
    val isOffline: Boolean = false,
) {
    val runningAgentCount: Int
        get() = agents.count { it.status == FleetAgentStatus.RUNNING }

    val pausedAgentCount: Int
        get() = agents.count { it.status == FleetAgentStatus.PAUSED }

    val activeRoutineCount: Int
        get() = routines.count { it.status == FleetRoutineStatus.ACTIVE }
}

enum class FleetStatusFilterOption(val label: String) {
    ALL("All"),
    RUNNING("Running"),
    PAUSED("Paused"),
    ATTENTION("Attention"),
}

@Immutable
sealed interface FleetControlLoadState {
    data object Idle : FleetControlLoadState
    data object Loading : FleetControlLoadState
    @Immutable
    data class Loaded(val snapshot: FleetControlSnapshot) : FleetControlLoadState
    @Immutable
    data class Failed(val message: String) : FleetControlLoadState
}

@Immutable
sealed interface PendingFleetConfirmation {
    val title: String
    val message: String
    val confirmButtonTitle: String
    val isDestructive: Boolean

    @Immutable
    data class TriggerRoutineNow(
        val routineId: String,
        val routineName: String,
        val botName: String,
        val machineName: String,
    ) : PendingFleetConfirmation {
        override val title: String = "Run $routineName now?"
        override val message: String =
            "This triggers $botName on $machineName immediately outside its normal schedule. You can pause the schedule at any time."
        override val confirmButtonTitle: String = "Run Now"
        override val isDestructive: Boolean = false
    }

    @Immutable
    data class PauseActiveAgent(
        val agentId: String,
        val agentName: String,
        val machineName: String,
        val activeRunsCount: Int,
    ) : PendingFleetConfirmation {
        override val title: String = "Pause $agentName?"
        override val message: String =
            "$agentName currently has $activeRunsCount active run(s) on $machineName. Pausing drains active dispatch until you resume it."
        override val confirmButtonTitle: String = "Pause Agent"
        override val isDestructive: Boolean = true
    }
}

@Immutable
data class FleetControlUiState(
    val onlyMyAgents: Boolean = false,
    val statusFilter: FleetStatusFilterOption = FleetStatusFilterOption.ALL,
    val searchQuery: String = "",
    val loadState: FleetControlLoadState = FleetControlLoadState.Idle,
    val pendingConfirmation: PendingFleetConfirmation? = null,
    val busyItemId: String? = null,
    val statusBannerMessage: String? = null,
    val actionErrorMessage: String? = null,
) {
    val snapshot: FleetControlSnapshot?
        get() = (loadState as? FleetControlLoadState.Loaded)?.snapshot

    val filteredAgents: List<FleetAgentItem>
        get() {
            val agents = snapshot?.agents ?: return emptyList()
            val query = searchQuery.trim().lowercase()
            return agents.filter { agent ->
                if (onlyMyAgents && !agent.isMyAgent) return@filter false
                val matchesStatus = when (statusFilter) {
                    FleetStatusFilterOption.ALL -> true
                    FleetStatusFilterOption.RUNNING -> agent.status == FleetAgentStatus.RUNNING
                    FleetStatusFilterOption.PAUSED -> agent.status == FleetAgentStatus.PAUSED
                    FleetStatusFilterOption.ATTENTION -> agent.status == FleetAgentStatus.NEEDS_ATTENTION
                }
                if (!matchesStatus) return@filter false
                if (query.isEmpty()) return@filter true
                agent.name.lowercase().contains(query) ||
                    agent.roleSummary.lowercase().contains(query) ||
                    agent.machineName.lowercase().contains(query)
            }
        }

    val filteredRoutines: List<ScheduledRoutineItem>
        get() {
            val routines = snapshot?.routines ?: return emptyList()
            val query = searchQuery.trim().lowercase()
            return routines.filter { routine ->
                if (onlyMyAgents && !routine.isMyAgent) return@filter false
                val matchesStatus = when (statusFilter) {
                    FleetStatusFilterOption.ALL -> true
                    FleetStatusFilterOption.RUNNING -> routine.status == FleetRoutineStatus.ACTIVE
                    FleetStatusFilterOption.PAUSED -> routine.status == FleetRoutineStatus.PAUSED
                    FleetStatusFilterOption.ATTENTION -> routine.status == FleetRoutineStatus.FAILED
                }
                if (!matchesStatus) return@filter false
                if (query.isEmpty()) return@filter true
                routine.name.lowercase().contains(query) ||
                    routine.botName.lowercase().contains(query) ||
                    routine.machineName.lowercase().contains(query)
            }
        }
}
