package si.goat.mobile.features.diagnostics

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.features.settings.M4CResult

class DiagnosticsViewModel(
    private val service: DiagnosticsService,
    private val scope: CoroutineScope,
    private val copyToClipboard: (String) -> Unit = {},
) {
    private val _uiState = MutableStateFlow(DiagnosticsUiState())
    val uiState: StateFlow<DiagnosticsUiState> = _uiState.asStateFlow()

    private var loadGeneration = 0L

    fun load(preserveBanner: Boolean = false) {
        val gen = ++loadGeneration
        _uiState.update {
            it.copy(
                loadState = DiagnosticsLoadState.Loading,
                actionErrorMessage = null,
                statusBannerMessage = if (preserveBanner) it.statusBannerMessage else null,
            )
        }
        scope.launch {
            when (val res = service.loadDiagnostics()) {
                is M4CResult.Failure -> {
                    if (gen != loadGeneration) return@launch
                    _uiState.update { it.copy(loadState = DiagnosticsLoadState.Failed(res.error.message)) }
                }
                is M4CResult.Success -> {
                    if (gen != loadGeneration) return@launch
                    _uiState.update { it.copy(loadState = DiagnosticsLoadState.Loaded(res.value)) }
                }
            }
        }
    }

    fun copyRedactedBundle() {
        if (_uiState.value.isPerformingAction) return
        _uiState.update { it.copy(isPerformingAction = true, actionErrorMessage = null) }
        scope.launch {
            when (val exported = service.buildRedactedExport()) {
                is M4CResult.Failure -> _uiState.update {
                    it.copy(isPerformingAction = false, actionErrorMessage = exported.error.message)
                }
                is M4CResult.Success -> {
                    when (val verified = DiagnosticsRedactor.safeRedactedExport(exported.value.payload)) {
                        is M4CResult.Failure -> _uiState.update {
                            it.copy(isPerformingAction = false, actionErrorMessage = verified.error.message)
                        }
                        is M4CResult.Success -> {
                            val safeBundle = RedactedDiagnosticsExport(
                                filename = exported.value.filename,
                                payload = verified.value,
                            )
                            copyToClipboard(safeBundle.payload)
                            _uiState.update {
                                it.copy(
                                    isPerformingAction = false,
                                    lastExportedBundle = safeBundle,
                                    statusBannerMessage = "Copied redacted bundle (${safeBundle.lineCount} lines; secrets scrubbed).",
                                )
                            }
                        }
                    }
                }
            }
        }
    }

    fun exportRedactedBundle(onExportReady: ((RedactedDiagnosticsExport) -> Unit)? = null) {
        if (_uiState.value.isPerformingAction) return
        _uiState.update { it.copy(isPerformingAction = true, actionErrorMessage = null) }
        scope.launch {
            when (val exported = service.buildRedactedExport()) {
                is M4CResult.Failure -> _uiState.update {
                    it.copy(isPerformingAction = false, actionErrorMessage = exported.error.message)
                }
                is M4CResult.Success -> {
                    when (val verified = DiagnosticsRedactor.safeRedactedExport(exported.value.payload)) {
                        is M4CResult.Failure -> _uiState.update {
                            it.copy(isPerformingAction = false, actionErrorMessage = verified.error.message)
                        }
                        is M4CResult.Success -> {
                            val safeBundle = RedactedDiagnosticsExport(
                                filename = exported.value.filename,
                                payload = verified.value,
                            )
                            _uiState.update {
                                it.copy(
                                    isPerformingAction = false,
                                    lastExportedBundle = safeBundle,
                                    statusBannerMessage = "Prepared redacted export ${safeBundle.filename}.",
                                )
                            }
                            onExportReady?.invoke(safeBundle)
                        }
                    }
                }
            }
        }
    }

    fun requestClearVolatileCacheConfirmation() {
        val storage = _uiState.value.snapshot?.storage ?: return
        _uiState.update {
            it.copy(
                pendingConfirmation = PendingDiagnosticsConfirmation.ClearVolatileCache(
                    volatileFormattedSize = storage.formattedTotalVolatile,
                    preservedCredentialsCount = storage.pairedMachineCredentialsCount,
                ),
            )
        }
    }

    fun cancelConfirmation() {
        _uiState.update { it.copy(pendingConfirmation = null) }
    }

    fun confirmClearVolatileCache() {
        if (_uiState.value.pendingConfirmation == null || _uiState.value.isPerformingAction) return
        _uiState.update { it.copy(pendingConfirmation = null, isPerformingAction = true, actionErrorMessage = null) }
        scope.launch {
            when (val res = service.clearVolatileCache()) {
                is M4CResult.Failure -> _uiState.update {
                    it.copy(isPerformingAction = false, actionErrorMessage = res.error.message)
                }
                is M4CResult.Success -> _uiState.update { state ->
                    val updatedLoad = (state.loadState as? DiagnosticsLoadState.Loaded)?.let { loaded ->
                        DiagnosticsLoadState.Loaded(loaded.snapshot.copy(storage = res.value))
                    } ?: state.loadState
                    state.copy(
                        isPerformingAction = false,
                        loadState = updatedLoad,
                        statusBannerMessage = "Cleared volatile cache. Preserved ${res.value.pairedMachineCredentialsCount} paired host credential(s).",
                    )
                }
            }
        }
    }
}
