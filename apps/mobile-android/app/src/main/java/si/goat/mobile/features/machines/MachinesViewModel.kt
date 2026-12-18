package si.goat.mobile.features.machines

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.features.settings.M4CResult

class MachinesViewModel(
    private val service: MachinesService,
    private val scope: CoroutineScope,
) {
    private val _uiState = MutableStateFlow(MachinesUiState())
    val uiState: StateFlow<MachinesUiState> = _uiState.asStateFlow()

    private var loadGeneration = 0L

    fun load(preserveBanner: Boolean = false) {
        val gen = ++loadGeneration
        _uiState.update {
            it.copy(
                loadState = MachinesLoadState.Loading,
                actionErrorMessage = null,
                statusBannerMessage = if (preserveBanner) it.statusBannerMessage else null,
            )
        }
        scope.launch {
            when (val res = service.loadMachines()) {
                is M4CResult.Failure -> {
                    if (gen != loadGeneration) return@launch
                    _uiState.update { it.copy(loadState = MachinesLoadState.Failed(res.error.message)) }
                }
                is M4CResult.Success -> {
                    if (gen != loadGeneration) return@launch
                    _uiState.update { it.copy(loadState = MachinesLoadState.Loaded(res.value)) }
                }
            }
        }
    }

    fun selectFilter(option: MachinesFilterOption) {
        _uiState.update { it.copy(filter = option) }
    }

    fun updateSearchQuery(query: String) {
        _uiState.update { it.copy(searchQuery = query) }
    }

    fun resetFilters() {
        _uiState.update { it.copy(filter = MachinesFilterOption.ALL, searchQuery = "") }
    }

    fun selectMachine(id: String) {
        if (_uiState.value.busyHostId != null) return
        _uiState.update { it.copy(busyHostId = id, actionErrorMessage = null) }
        scope.launch {
            when (val res = service.selectMachine(id)) {
                is M4CResult.Failure -> _uiState.update {
                    it.copy(busyHostId = null, actionErrorMessage = res.error.message)
                }
                is M4CResult.Success -> _uiState.update {
                    it.copy(
                        busyHostId = null,
                        loadState = MachinesLoadState.Loaded(res.value),
                        statusBannerMessage = res.value.selectedHost?.let { host ->
                            "Active machine switched to ${host.name}."
                        },
                    )
                }
            }
        }
    }

    fun setHomeMachine(id: String) {
        if (_uiState.value.busyHostId != null) return
        _uiState.update { it.copy(busyHostId = id, actionErrorMessage = null) }
        scope.launch {
            when (val res = service.setHomeMachine(id)) {
                is M4CResult.Failure -> _uiState.update {
                    it.copy(busyHostId = null, actionErrorMessage = res.error.message)
                }
                is M4CResult.Success -> _uiState.update {
                    it.copy(
                        busyHostId = null,
                        loadState = MachinesLoadState.Loaded(res.value),
                        statusBannerMessage = res.value.homeHost?.let { host ->
                            "${host.name} set as Home host."
                        },
                    )
                }
            }
        }
    }

    fun reconnectMachine(id: String) {
        if (_uiState.value.busyHostId != null) return
        _uiState.update { it.copy(busyHostId = id, actionErrorMessage = null) }
        scope.launch {
            when (val res = service.reconnectMachine(id)) {
                is M4CResult.Failure -> _uiState.update {
                    it.copy(busyHostId = null, actionErrorMessage = res.error.message)
                }
                is M4CResult.Success -> _uiState.update {
                    val hostName = res.value.hosts.firstOrNull { host -> host.id == id }?.name
                    it.copy(
                        busyHostId = null,
                        loadState = MachinesLoadState.Loaded(res.value),
                        statusBannerMessage = hostName?.let { name -> "Reconnected to $name." },
                    )
                }
            }
        }
    }

    fun requestForgetConfirmation(host: MachineHostItem) {
        _uiState.update {
            it.copy(
                pendingConfirmation = PendingMachineConfirmation.ForgetHost(
                    id = host.id,
                    name = host.name,
                    isHomeHost = host.isHomeHost,
                ),
            )
        }
    }

    fun cancelConfirmation() {
        _uiState.update { it.copy(pendingConfirmation = null) }
    }

    fun confirmForgetMachine() {
        val pending = _uiState.value.pendingConfirmation as? PendingMachineConfirmation.ForgetHost ?: return
        if (_uiState.value.busyHostId != null) return
        _uiState.update { it.copy(pendingConfirmation = null, busyHostId = pending.id, actionErrorMessage = null) }
        scope.launch {
            when (val res = service.forgetMachine(pending.id)) {
                is M4CResult.Failure -> _uiState.update {
                    it.copy(busyHostId = null, actionErrorMessage = res.error.message)
                }
                is M4CResult.Success -> _uiState.update {
                    it.copy(
                        busyHostId = null,
                        loadState = MachinesLoadState.Loaded(res.value),
                        statusBannerMessage = "Forgot ${pending.name}. You can re-add it below.",
                    )
                }
            }
        }
    }

    fun reAddMachine(id: String) {
        if (_uiState.value.busyHostId != null) return
        _uiState.update { it.copy(busyHostId = id, actionErrorMessage = null) }
        scope.launch {
            when (val res = service.reAddMachine(id)) {
                is M4CResult.Failure -> _uiState.update {
                    it.copy(busyHostId = null, actionErrorMessage = res.error.message)
                }
                is M4CResult.Success -> _uiState.update {
                    val restored = res.value.hosts.firstOrNull { host -> host.id == id }
                    it.copy(
                        busyHostId = null,
                        loadState = MachinesLoadState.Loaded(res.value),
                        statusBannerMessage = restored?.let { host ->
                            "Re-added ${host.name} to connected machines."
                        },
                    )
                }
            }
        }
    }
}
