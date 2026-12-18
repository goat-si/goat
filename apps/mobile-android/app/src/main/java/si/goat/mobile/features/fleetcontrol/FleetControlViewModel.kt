package si.goat.mobile.features.fleetcontrol

import java.util.concurrent.atomic.AtomicLong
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

    private val loadGeneration = AtomicLong(0L)

    private fun tryAcquireBusy(itemId: String): Boolean {
        var acquired = false
        _uiState.update { state ->
            acquired = false
            if (state.busyItemId != null) {
                state
            } else {
                acquired = true
                state.copy(busyItemId = itemId, actionErrorMessage = null)
            }
        }
        return acquired
    }

    fun load(preserveBanner: Boolean = false) {
        val gen = loadGeneration.incrementAndGet()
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
                    if (gen != loadGeneration.get()) return@launch
                    _uiState.update { it.copy(loadState = FleetControlLoadState.Failed(res.error.message)) }
                }
                is M4CResult.Success -> {
                    if (gen != loadGeneration.get()) return@launch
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
        val agent = _uiState.value.snapshot?.agents?.firstOrNull { it.id == agentId } ?: return
        if (!tryAcquireBusy(agentId)) return
        val nextPaused = !agent.isPaused
        loadGeneration.incrementAndGet()
        scope.launch {
            try {
                when (val res = service.setAgentPaused(agentId, nextPaused)) {
                    is M4CResult.Failure -> _uiState.update {
                        it.copy(actionErrorMessage = res.error.message)
                    }
                    is M4CResult.Success -> {
                        loadGeneration.incrementAndGet()
                        _uiState.update {
                            it.copy(
                                loadState = FleetControlLoadState.Loaded(res.value),
                                statusBannerMessage = if (nextPaused) "Paused ${agent.name}." else "Resumed ${agent.name}.",
                            )
                        }
                    }
                }
            } finally {
                _uiState.update { it.copy(busyItemId = null) }
            }
        }
    }

    fun toggleRoutinePaused(routineId: String) {
        val routine = _uiState.value.snapshot?.routines?.firstOrNull { it.id == routineId } ?: return
        if (!tryAcquireBusy(routineId)) return
        val nextPaused = !routine.isPaused
        loadGeneration.incrementAndGet()
        scope.launch {
            try {
                when (val res = service.setRoutinePaused(routineId, nextPaused)) {
                    is M4CResult.Failure -> _uiState.update {
                        it.copy(actionErrorMessage = res.error.message)
                    }
                    is M4CResult.Success -> {
                        loadGeneration.incrementAndGet()
                        _uiState.update {
                            it.copy(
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
            } finally {
                _uiState.update { it.copy(busyItemId = null) }
            }
        }
    }

    fun triggerRoutineNow(routineId: String) {
        val routine = _uiState.value.snapshot?.routines?.firstOrNull { it.id == routineId } ?: return
        if (!tryAcquireBusy(routineId)) return
        loadGeneration.incrementAndGet()
        scope.launch {
            try {
                when (val res = service.triggerRoutineNow(routineId)) {
                    is M4CResult.Failure -> _uiState.update {
                        it.copy(actionErrorMessage = res.error.message)
                    }
                    is M4CResult.Success -> {
                        loadGeneration.incrementAndGet()
                        _uiState.update {
                            it.copy(
                                loadState = FleetControlLoadState.Loaded(res.value),
                                statusBannerMessage = "Triggered ${routine.name} now.",
                            )
                        }
                    }
                }
            } finally {
                _uiState.update { it.copy(busyItemId = null) }
            }
        }
    }
}
