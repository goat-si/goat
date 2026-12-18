package si.goat.mobile.features.fleetcontrol

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.features.settings.M4CResult

class FleetControlViewModel(
    private val service: FleetControlService,
    private val scope: CoroutineScope,
) {
    private val _uiState = MutableStateFlow(FleetControlUiState())
    val uiState: StateFlow<FleetControlUiState> = _uiState.asStateFlow()

    private var loadGeneration = 0L

    fun load(preserveBanner: Boolean = false) {
        val gen = ++loadGeneration
        _uiState.update {
            it.copy(
                loadState = FleetControlLoadState.Loading,
                actionErrorMessage = null,
                statusBannerMessage = if (preserveBanner) it.statusBannerMessage else null,
            )
        }
        scope.launch {
            when (val res = service.loadFleetSnapshot()) {
                is M4CResult.Failure -> {
                    if (gen != loadGeneration) return@launch
                    _uiState.update { it.copy(loadState = FleetControlLoadState.Failed(res.error.message)) }
                }
                is M4CResult.Success -> {
                    if (gen != loadGeneration) return@launch
                    _uiState.update { it.copy(loadState = FleetControlLoadState.Loaded(res.value)) }
                }
            }
        }
    }

    fun toggleOnlyMyAgents() {
        _uiState.update { it.copy(onlyMyAgents = !it.onlyMyAgents) }
    }

    fun selectStatusFilter(option: FleetStatusFilterOption) {
        _uiState.update { it.copy(statusFilter = option) }
    }

    fun updateSearchQuery(query: String) {
        _uiState.update { it.copy(searchQuery = query) }
    }

    fun resetFilters() {
        _uiState.update {
            it.copy(
                onlyMyAgents = false,
                statusFilter = FleetStatusFilterOption.ALL,
                searchQuery = "",
            )
        }
    }

    fun toggleAgentPaused(agentId: String) {
        val state = _uiState.value
        if (state.busyItemId != null) return
        val agent = state.snapshot?.agents?.firstOrNull { it.id == agentId } ?: return
        val nextPaused = !agent.isPaused
        _uiState.update { it.copy(busyItemId = agentId, actionErrorMessage = null) }
        scope.launch {
            when (val res = service.setAgentPaused(agentId, nextPaused)) {
                is M4CResult.Failure -> _uiState.update {
                    it.copy(busyItemId = null, actionErrorMessage = res.error.message)
                }
                is M4CResult.Success -> _uiState.update {
                    it.copy(
                        busyItemId = null,
                        loadState = FleetControlLoadState.Loaded(res.value),
                        statusBannerMessage = if (nextPaused) "Paused ${agent.name}." else "Resumed ${agent.name}.",
                    )
                }
            }
        }
    }

    fun toggleRoutinePaused(routineId: String) {
        val state = _uiState.value
        if (state.busyItemId != null) return
        val routine = state.snapshot?.routines?.firstOrNull { it.id == routineId } ?: return
        val nextPaused = !routine.isPaused
        _uiState.update { it.copy(busyItemId = routineId, actionErrorMessage = null) }
        scope.launch {
            when (val res = service.setRoutinePaused(routineId, nextPaused)) {
                is M4CResult.Failure -> _uiState.update {
                    it.copy(busyItemId = null, actionErrorMessage = res.error.message)
                }
                is M4CResult.Success -> _uiState.update {
                    it.copy(
                        busyItemId = null,
                        loadState = FleetControlLoadState.Loaded(res.value),
                        statusBannerMessage = if (nextPaused) {
                            "Paused schedule ${routine.name}."
                        } else {
                            "Resumed schedule ${routine.name}."
                        },
                    )
                }
            }
        }
    }

    fun triggerRoutineNow(routineId: String) {
        val state = _uiState.value
        if (state.busyItemId != null) return
        val routine = state.snapshot?.routines?.firstOrNull { it.id == routineId } ?: return
        _uiState.update { it.copy(busyItemId = routineId, actionErrorMessage = null) }
        scope.launch {
            when (val res = service.triggerRoutineNow(routineId)) {
                is M4CResult.Failure -> _uiState.update {
                    it.copy(busyItemId = null, actionErrorMessage = res.error.message)
                }
                is M4CResult.Success -> _uiState.update {
                    it.copy(
                        busyItemId = null,
                        loadState = FleetControlLoadState.Loaded(res.value),
                        statusBannerMessage = "Triggered ${routine.name} now.",
                    )
                }
            }
        }
    }
}
