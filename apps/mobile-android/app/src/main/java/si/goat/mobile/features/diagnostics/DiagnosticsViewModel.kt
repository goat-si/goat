package si.goat.mobile.features.diagnostics

import java.util.concurrent.atomic.AtomicLong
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

    private val loadGeneration = AtomicLong(0L)

    @Volatile
    private var lastLoadedSnapshot: DiagnosticsBundleSnapshot? = null

    private fun tryAcquireActionLock(clearPendingConfirmation: Boolean = false): Boolean {
        var acquired = false
        _uiState.update { state ->
            acquired = false
            if (state.isPerformingAction) {
                state
            } else if (clearPendingConfirmation && state.pendingConfirmation == null) {
                state
            } else {
                acquired = true
                state.copy(
                    isPerformingAction = true,
                    actionErrorMessage = null,
                    pendingConfirmation = if (clearPendingConfirmation) null else state.pendingConfirmation,
                )
            }
        }
        return acquired
    }

    fun load(preserveBanner: Boolean = false) {
        val gen = loadGeneration.incrementAndGet()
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
                    if (gen != loadGeneration.get()) return@launch
                    _uiState.update {
                        it.copy(loadState = DiagnosticsLoadState.Failed(DiagnosticsRedactor.redact(res.error.message)))
                    }
                }
                is M4CResult.Success -> {
                    if (gen != loadGeneration.get()) return@launch
                    val sanitized = res.value.sanitized()
                    lastLoadedSnapshot = sanitized
                    _uiState.update { it.copy(loadState = DiagnosticsLoadState.Loaded(sanitized)) }
                }
            }
        }
    }

    fun copyRedactedBundle() {
        if (!tryAcquireActionLock()) return
        scope.launch {
            try {
                when (val exported = service.buildRedactedExport()) {
                    is M4CResult.Failure -> _uiState.update {
                        it.copy(actionErrorMessage = DiagnosticsRedactor.redact(exported.error.message))
                    }
                    is M4CResult.Success -> {
                        when (
                            val verified = RedactedDiagnosticsExport.createVerified(
                                filename = exported.value.safeFilename,
                                rawPayload = exported.value.payload,
                            )
                        ) {
                            is M4CResult.Failure -> _uiState.update {
                                it.copy(actionErrorMessage = DiagnosticsRedactor.redact(verified.error.message))
                            }
                            is M4CResult.Success -> {
                                val safeBundle = verified.value
                                val copyResult = runCatching { copyToClipboard(safeBundle.payload) }
                                if (copyResult.isFailure) {
                                    val detail = copyResult.exceptionOrNull()?.message ?: "clipboard unavailable"
                                    _uiState.update {
                                        it.copy(
                                            actionErrorMessage = DiagnosticsRedactor.redact(
                                                "Could not copy diagnostics bundle: $detail",
                                            ),
                                        )
                                    }
                                } else {
                                    _uiState.update {
                                        it.copy(
                                            lastExportedBundle = safeBundle,
                                            statusBannerMessage = "Copied redacted bundle (${safeBundle.lineCount} lines; secrets scrubbed).",
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            } finally {
                _uiState.update { it.copy(isPerformingAction = false) }
            }
        }
    }

    fun exportRedactedBundle(onExportReady: ((RedactedDiagnosticsExport) -> Unit)? = null) {
        if (!tryAcquireActionLock()) return
        scope.launch {
            try {
                when (val exported = service.buildRedactedExport()) {
                    is M4CResult.Failure -> _uiState.update {
                        it.copy(actionErrorMessage = DiagnosticsRedactor.redact(exported.error.message))
                    }
                    is M4CResult.Success -> {
                        when (
                            val verified = RedactedDiagnosticsExport.createVerified(
                                filename = exported.value.safeFilename,
                                rawPayload = exported.value.payload,
                            )
                        ) {
                            is M4CResult.Failure -> _uiState.update {
                                it.copy(actionErrorMessage = DiagnosticsRedactor.redact(verified.error.message))
                            }
                            is M4CResult.Success -> {
                                val safeBundle = verified.value
                                _uiState.update {
                                    it.copy(
                                        lastExportedBundle = safeBundle,
                                        statusBannerMessage = "Prepared redacted export ${safeBundle.safeFilename}.",
                                    )
                                }
                                onExportReady?.invoke(safeBundle)
                            }
                        }
                    }
                }
            } finally {
                _uiState.update { it.copy(isPerformingAction = false) }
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
        if (!tryAcquireActionLock(clearPendingConfirmation = true)) return
        scope.launch {
            try {
                when (val res = service.clearVolatileCache()) {
                    is M4CResult.Failure -> _uiState.update {
                        it.copy(actionErrorMessage = DiagnosticsRedactor.redact(res.error.message))
                    }
                    is M4CResult.Success -> {
                        val sanitizedStorage = res.value.sanitized()
                        _uiState.update { state ->
                            val baseSnapshot = (state.loadState as? DiagnosticsLoadState.Loaded)?.snapshot
                                ?: lastLoadedSnapshot
                            val nextLoadState = if (baseSnapshot != null) {
                                loadGeneration.incrementAndGet()
                                val updated = baseSnapshot.copy(storage = sanitizedStorage).sanitized()
                                lastLoadedSnapshot = updated
                                DiagnosticsLoadState.Loaded(updated)
                            } else {
                                state.loadState
                            }
                            state.copy(
                                loadState = nextLoadState,
                                statusBannerMessage = "Cleared volatile cache. Preserved ${sanitizedStorage.pairedMachineCredentialsCount} paired host credential(s).",
                            )
                        }
                    }
                }
            } finally {
                _uiState.update { it.copy(isPerformingAction = false) }
            }
        }
    }
}
