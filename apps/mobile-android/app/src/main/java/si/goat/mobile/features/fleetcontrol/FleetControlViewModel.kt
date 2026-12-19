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

    private fun tryConsumePendingConfirmation(): PendingFleetConfirmation? {
        var consumed: PendingFleetConfirmation? = null
        _uiState.update { state ->
            consumed = null
            val pending = state.pendingConfirmation
            if (pending == null || state.busyItemId != null) {
                state
            } else {
                val targetId = when (pending) {
                    is PendingFleetConfirmation.TriggerRoutineNow -> pending.routineId
                    is PendingFleetConfirmation.PauseActiveAgent -> pending.agentId
                }
                consumed = pending
                state.copy(
                    pendingConfirmation = null,
                    busyItemId = targetId,
                    actionErrorMessage = null,
                )
            }
        }
        return consumed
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

    /**
     * UI entry point for pausing/resuming an agent:
     * - Pausing an agent with active runs opens an explicit confirmation dialog (drain guard).
     * - Resuming or pausing an idle agent executes immediately.
     */
    fun requestAgentPauseToggle(agentId: String) {
        val agent = _uiState.value.snapshot?.agents?.firstOrNull { it.id == agentId } ?: return
        if (!agent.isPaused && agent.activeRunsCount > 0) {
            _uiState.update {
                it.copy(
                    actionErrorMessage = null,
                    pendingConfirmation = PendingFleetConfirmation.PauseActiveAgent(
                        agentId = agent.id,
                        agentName = agent.name,
                        machineName = agent.machineName,
                        activeRunsCount = agent.activeRunsCount,
                    ),
                )
            }
            return
        }
        toggleAgentPaused(agentId)
    }

    /**
     * UI entry point for high-impact immediate routine runs: requires explicit confirmation
     * before dispatching [FleetControlService.triggerRoutineNow].
     */
    fun requestTriggerRoutineNowConfirmation(routineId: String) {
        val routine = _uiState.value.snapshot?.routines?.firstOrNull { it.id == routineId } ?: return
        if (routine.isPaused) {
            _uiState.update {
                it.copy(
                    pendingConfirmation = null,
                    actionErrorMessage = "Resume ${routine.name} before triggering an immediate run.",
                )
            }
            return
        }
        _uiState.update {
            it.copy(
                actionErrorMessage = null,
                pendingConfirmation = PendingFleetConfirmation.TriggerRoutineNow(
                    routineId = routine.id,
                    routineName = routine.name,
                    botName = routine.botName,
                    machineName = routine.machineName,
                ),
            )
        }
    }

    fun cancelConfirmation() {
        _uiState.update { it.copy(pendingConfirmation = null) }
    }

    fun confirmPendingAction() {
        val pending = tryConsumePendingConfirmation() ?: return
        loadGeneration.incrementAndGet()
        scope.launch {
            try {
                when (pending) {
                    is PendingFleetConfirmation.TriggerRoutineNow -> {
                        when (val res = service.triggerRoutineNow(pending.routineId)) {
                            is M4CResult.Failure -> _uiState.update {
                                it.copy(actionErrorMessage = res.error.message)
                            }
                            is M4CResult.Success -> {
                                loadGeneration.incrementAndGet()
                                _uiState.update {
                                    it.copy(
                                        loadState = FleetControlLoadState.Loaded(res.value),
                                        statusBannerMessage = "Triggered ${pending.routineName} now.",
                                    )
                                }
                            }
                        }
                    }
                    is PendingFleetConfirmation.PauseActiveAgent -> {
                        when (val res = service.setAgentPaused(pending.agentId, true)) {
                            is M4CResult.Failure -> _uiState.update {
                                it.copy(actionErrorMessage = res.error.message)
                            }
                            is M4CResult.Success -> {
                                loadGeneration.incrementAndGet()
                                _uiState.update {
                                    it.copy(
                                        loadState = FleetControlLoadState.Loaded(res.value),
                                        statusBannerMessage = "Paused ${pending.agentName}. Resume anytime to restart dispatch.",
                                    )
                                }
                            }
                        }
                    }
                }
            } finally {
                _uiState.update { it.copy(busyItemId = null) }
            }
        }
    }

    /**
     * Legacy direct pause/resume entry point kept strictly for backward compatibility with
     * existing unit test contracts outside Wave 7F ownership (`M4CFleetAndNotificationsTest`).
     * All UI surfaces MUST call [requestAgentPauseToggle] + [confirmPendingAction].
     */
    @Deprecated(
        message = "Use requestAgentPauseToggle + confirmPendingAction so pausing active agents requires confirmation.",
        replaceWith = ReplaceWith("requestAgentPauseToggle(agentId)"),
    )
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

    /**
     * Legacy direct routine trigger entry point kept strictly for backward compatibility with
     * existing unit test contracts outside Wave 7F ownership (`M4CFleetAndNotificationsTest`).
     * All UI surfaces MUST call [requestTriggerRoutineNowConfirmation] + [confirmPendingAction].
     */
    @Deprecated(
        message = "Use requestTriggerRoutineNowConfirmation + confirmPendingAction so Run Now requires confirmation.",
        replaceWith = ReplaceWith("requestTriggerRoutineNowConfirmation(routineId)"),
    )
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
