package si.goat.mobile.features.settingssuite

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import si.goat.mobile.features.settings.M4CResult

internal fun launchSettingsSnapshotOp(
    scope: CoroutineScope,
    writeMutex: Mutex,
    state: MutableStateFlow<SettingsSuiteUiState>,
    bumpLoadGeneration: () -> Unit,
    reconcile: (SettingsSuiteUiState) -> SettingsSuiteUiState,
    before: (SettingsSuiteUiState) -> SettingsSuiteUiState,
    after: (SettingsSuiteUiState) -> SettingsSuiteUiState,
    call: suspend () -> M4CResult<SettingsSuiteSnapshot>,
    onSuccess: (SettingsSuiteUiState, SettingsSuiteSnapshot) -> SettingsSuiteUiState,
    onFailure: (SettingsSuiteUiState, String) -> SettingsSuiteUiState,
) {
    state.update { before(it).copy(activeMutations = it.activeMutations + 1) }
    scope.launch {
        try {
            writeMutex.withLock {
                when (val result = call()) {
                    is M4CResult.Success -> {
                        bumpLoadGeneration()
                        state.update { reconcile(onSuccess(it, result.value)) }
                    }
                    is M4CResult.Failure -> state.update { onFailure(it, result.error.message) }
                }
            }
        } finally {
            state.update { after(it).copy(activeMutations = it.activeMutations - 1) }
        }
    }
}

internal fun launchSettingsMemoryUndoOp(
    scope: CoroutineScope,
    writeMutex: Mutex,
    state: MutableStateFlow<SettingsSuiteUiState>,
    bumpLoadGeneration: () -> Unit,
    op: suspend (SettingsSuiteUiState) -> SettingsSuiteUiState,
) {
    state.update { it.copy(activeMutations = it.activeMutations + 1) }
    scope.launch {
        try {
            writeMutex.withLock {
                val next = op(state.value)
                if (next.loadState !== state.value.loadState) bumpLoadGeneration()
                state.value = next
            }
        } finally {
            state.update { it.copy(activeMutations = it.activeMutations - 1) }
        }
    }
}
