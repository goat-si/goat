package si.goat.mobile.features.machines

import java.util.concurrent.atomic.AtomicLong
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

    private val loadGeneration = AtomicLong(0L)

    private fun tryAcquireBusy(hostId: String): Boolean {
        var acquired = false
        _uiState.update { state ->
            acquired = false
            if (state.busyHostId != null) {
                state
            } else {
                acquired = true
                state.copy(busyHostId = hostId, actionErrorMessage = null)
            }
        }
        return acquired
    }

    fun load(preserveBanner: Boolean = false) {
        val gen = loadGeneration.incrementAndGet()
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
                    if (gen != loadGeneration.get()) return@launch
                    _uiState.update { it.copy(loadState = MachinesLoadState.Failed(res.error.message)) }
                }
                is M4CResult.Success -> {
                    if (gen != loadGeneration.get()) return@launch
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
        if (!tryAcquireBusy(id)) return
        loadGeneration.incrementAndGet()
        scope.launch {
            try {
                when (val res = service.selectMachine(id)) {
                    is M4CResult.Failure -> _uiState.update {
                        it.copy(actionErrorMessage = res.error.message)
                    }
                    is M4CResult.Success -> {
                        loadGeneration.incrementAndGet()
                        _uiState.update {
                            it.copy(
                                loadState = MachinesLoadState.Loaded(res.value),
                                statusBannerMessage = res.value.selectedHost?.let { host ->
                                    "Active machine switched to ${host.name}."
                                },
                            )
                        }
                    }
                }
            } finally {
                _uiState.update { it.copy(busyHostId = null) }
            }
        }
    }

    fun setHomeMachine(id: String) {
        if (!tryAcquireBusy(id)) return
        loadGeneration.incrementAndGet()
        scope.launch {
            try {
                when (val res = service.setHomeMachine(id)) {
                    is M4CResult.Failure -> _uiState.update {
                        it.copy(actionErrorMessage = res.error.message)
                    }
                    is M4CResult.Success -> {
                        loadGeneration.incrementAndGet()
                        _uiState.update {
                            it.copy(
                                loadState = MachinesLoadState.Loaded(res.value),
                                statusBannerMessage = res.value.homeHost?.let { host ->
                                    "${host.name} set as Home host."
                                },
                            )
                        }
                    }
                }
            } finally {
                _uiState.update { it.copy(busyHostId = null) }
            }
        }
    }

    fun reconnectMachine(id: String) {
        if (!tryAcquireBusy(id)) return
        loadGeneration.incrementAndGet()
        scope.launch {
            try {
                when (val res = service.reconnectMachine(id)) {
                    is M4CResult.Failure -> _uiState.update {
                        it.copy(actionErrorMessage = res.error.message)
                    }
                    is M4CResult.Success -> {
                        loadGeneration.incrementAndGet()
                        _uiState.update {
                            val hostName = res.value.hosts.firstOrNull { host -> host.id == id }?.name
                            it.copy(
                                loadState = MachinesLoadState.Loaded(res.value),
                                statusBannerMessage = hostName?.let { name -> "Reconnected to $name." },
                            )
                        }
                    }
                }
            } finally {
                _uiState.update { it.copy(busyHostId = null) }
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
        var confirmed: PendingMachineConfirmation.ForgetHost? = null
        _uiState.update { state ->
            confirmed = null
            val pending = state.pendingConfirmation as? PendingMachineConfirmation.ForgetHost
            if (pending == null || state.busyHostId != null) {
                state
            } else {
                confirmed = pending
                state.copy(pendingConfirmation = null, busyHostId = pending.id, actionErrorMessage = null)
            }
        }
        val pending = confirmed ?: return
        loadGeneration.incrementAndGet()
        scope.launch {
            try {
                when (val res = service.forgetMachine(pending.id)) {
                    is M4CResult.Failure -> _uiState.update {
                        it.copy(actionErrorMessage = res.error.message)
                    }
                    is M4CResult.Success -> {
                        loadGeneration.incrementAndGet()
                        _uiState.update {
                            it.copy(
                                loadState = MachinesLoadState.Loaded(res.value),
                                statusBannerMessage = "Forgot ${pending.name}. You can re-add it below.",
                            )
                        }
                    }
                }
            } finally {
                _uiState.update { it.copy(busyHostId = null) }
            }
        }
    }

    fun reAddMachine(id: String) {
        if (!tryAcquireBusy(id)) return
        loadGeneration.incrementAndGet()
        scope.launch {
            try {
                when (val res = service.reAddMachine(id)) {
                    is M4CResult.Failure -> _uiState.update {
                        it.copy(actionErrorMessage = res.error.message)
                    }
                    is M4CResult.Success -> {
                        loadGeneration.incrementAndGet()
                        _uiState.update {
                            val restored = res.value.hosts.firstOrNull { host -> host.id == id }
                            it.copy(
                                loadState = MachinesLoadState.Loaded(res.value),
                                statusBannerMessage = restored?.let { host ->
                                    "Re-added ${host.name} to connected machines."
                                },
                            )
                        }
                    }
                }
            } finally {
                _uiState.update { it.copy(busyHostId = null) }
            }
        }
    }
}
