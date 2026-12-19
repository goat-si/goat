package si.goat.mobile.features.usage

import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.viewModelScope
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/**
 * Lifecycle-aware [ViewModel] for the Native Android Usage Tokens & Cost screen.
 *
 * Uses [viewModelScope] and strictly cancels in-flight ledger requests whenever the user
 * switches range (`7d`/`30d`/`All`), changes machine scope, or refreshes, backed by a
 * monotonic [requestSequence] guard so late/non-cooperative responses can never overwrite
 * newer state. Snapshots are preserved only across same-scope refreshes so a failed range or
 * machine switch never displays mismatched totals under the new selection.
 */
class UsageViewModel(
    private val repository: UsageLedgerRepository,
    initialRange: UsageRange = UsageRange.DAYS_7,
    autoLoad: Boolean = true,
) : ViewModel() {

    private val _uiState = MutableStateFlow(UsageUiState(selectedRange = initialRange))
    val uiState: StateFlow<UsageUiState> = _uiState.asStateFlow()

    private val requestSequence = AtomicLong(0L)
    private var activeLoadJob: Job? = null

    init {
        if (autoLoad) {
            load(range = initialRange, machineId = null)
        }
    }

    /** Loads usage for [range] and optional [machineId], cancelling any in-flight request. */
    fun load(
        range: UsageRange = _uiState.value.selectedRange,
        machineId: String? = _uiState.value.selectedMachineId,
        machineLabel: String? = null,
    ) {
        activeLoadJob?.cancel()
        val seq = requestSequence.incrementAndGet()

        val previous = _uiState.value
        val sameScope = previous.selectedRange == range && previous.selectedMachineId == machineId
        val preservedSnapshot = if (sameScope) previous.currentSnapshot else null
        val retainedFleetStatus = previous.currentSnapshot?.fleetStatus ?: previous.fleetStatusFallback
        val resolvedMachineLabel = when {
            machineId == null -> null
            !machineLabel.isNullOrBlank() -> machineLabel
            machineId == previous.selectedMachineId -> previous.activeMachineFilterLabel
            else -> previous.currentSnapshot?.machines
                ?.firstOrNull { it.nodeId == machineId }
                ?.name
                ?.takeIf { it.isNotBlank() }
                ?: machineId
        }

        _uiState.update { current ->
            current.copy(
                selectedRange = range,
                selectedMachineId = machineId,
                selectedMachineLabel = resolvedMachineLabel,
                selectedDayIso = if (sameScope) current.selectedDayIso else null,
                loadState = if (preservedSnapshot == null) {
                    UsageLoadState.Loading
                } else {
                    UsageLoadState.Loaded(preservedSnapshot)
                },
                isRefreshing = preservedSnapshot != null,
                fleetStatusFallback = retainedFleetStatus,
            )
        }

        activeLoadJob = viewModelScope.launch {
            var completedNormally = false
            try {
                val result = try {
                    repository.loadUsage(range = range, machineId = machineId)
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (error: Throwable) {
                    Result.failure(error)
                }

                // Never treat a wrapped CancellationException as a visible UI failure.
                val wrappedException = result.exceptionOrNull()
                if (wrappedException is CancellationException) {
                    throw wrappedException
                }

                // Monotonic guard protects against non-cooperative suspending repositories.
                if (seq != requestSequence.get()) return@launch

                completedNormally = true
                result.fold(
                    onSuccess = { snapshot ->
                        _uiState.update { current ->
                            val keptDay = current.selectedDayIso?.takeIf { iso ->
                                snapshot.chartBuckets.any { it.dayIso == iso }
                            }
                            val refreshedLabel = if (current.selectedMachineId != null) {
                                snapshot.machines.firstOrNull { it.nodeId == current.selectedMachineId }
                                    ?.name
                                    ?.takeIf { it.isNotBlank() }
                                    ?: current.selectedMachineLabel
                            } else {
                                null
                            }
                            current.copy(
                                loadState = UsageLoadState.Loaded(snapshot),
                                isRefreshing = false,
                                selectedDayIso = keptDay,
                                selectedMachineLabel = refreshedLabel,
                                fleetStatusFallback = snapshot.fleetStatus,
                            )
                        }
                    },
                    onFailure = { error ->
                        val message = error.message?.takeIf { it.isNotBlank() }
                            ?: "Could not load usage telemetry."
                        _uiState.update { current ->
                            current.copy(
                                loadState = UsageLoadState.Failed(
                                    message = message,
                                    previousSnapshot = preservedSnapshot,
                                ),
                                isRefreshing = false,
                            )
                        }
                    },
                )
            } finally {
                // If the active request itself was cancelled (not superseded by a newer request),
                // settle into a quiet retryable state when no snapshot exists so the UI never
                // spins indefinitely, and always clear `isRefreshing`.
                if (!completedNormally && seq == requestSequence.get()) {
                    _uiState.update { current ->
                        current.copy(
                            loadState = if (current.loadState is UsageLoadState.Loading) {
                                UsageLoadState.Failed(
                                    message = "Usage refresh was interrupted. Retry to load.",
                                    previousSnapshot = null,
                                )
                            } else {
                                current.loadState
                            },
                            isRefreshing = false,
                        )
                    }
                }
            }
        }
    }

    /** Switches time window (`7d` / `30d` / `All`), cancelling any stale in-flight request. */
    fun selectRange(range: UsageRange) {
        val current = _uiState.value
        val alreadyLoadedForRange = current.selectedRange == range &&
            current.loadState is UsageLoadState.Loaded &&
            !current.isRefreshing
        if (alreadyLoadedForRange) return
        load(
            range = range,
            machineId = current.selectedMachineId,
            machineLabel = current.activeMachineFilterLabel,
        )
    }

    /** Toggles inspected bar on tap (tapping the already-selected day deselects it). */
    fun selectDay(dayIso: String?) {
        _uiState.update { current ->
            val next = if (dayIso == null || current.selectedDayIso == dayIso) null else dayIso
            current.copy(selectedDayIso = next)
        }
    }

    /** Toggles or selects a machine filter from the `By machine` list, cancelling stale loads. */
    fun selectMachineFilter(nodeId: String?, label: String? = null) {
        val current = _uiState.value
        val nextMachine = if (nodeId == null || current.selectedMachineId == nodeId) null else nodeId
        if (nextMachine == current.selectedMachineId && current.loadState is UsageLoadState.Loaded) return
        val nextLabel = if (nextMachine == null) {
            null
        } else {
            label?.takeIf { it.isNotBlank() }
                ?: current.currentSnapshot?.machines
                    ?.firstOrNull { it.nodeId == nextMachine }
                    ?.name
                    ?.takeIf { it.isNotBlank() }
                ?: nextMachine
        }
        load(range = current.selectedRange, machineId = nextMachine, machineLabel = nextLabel)
    }

    /** Re-fetches the active scope while keeping valid same-scope data visible (PHIL-04). */
    fun refresh() {
        val current = _uiState.value
        load(
            range = current.selectedRange,
            machineId = current.selectedMachineId,
            machineLabel = current.activeMachineFilterLabel,
        )
    }

    override fun onCleared() {
        activeLoadJob?.cancel()
        activeLoadJob = null
        super.onCleared()
    }

    class Factory(
        private val repository: UsageLedgerRepository,
        private val initialRange: UsageRange = UsageRange.DAYS_7,
        private val autoLoad: Boolean = true,
    ) : ViewModelProvider.Factory {
        @Suppress("UNCHECKED_CAST")
        override fun <T : ViewModel> create(modelClass: Class<T>): T {
            require(modelClass.isAssignableFrom(UsageViewModel::class.java)) {
                "Unsupported ViewModel class: ${modelClass.name}"
            }
            return UsageViewModel(
                repository = repository,
                initialRange = initialRange,
                autoLoad = autoLoad,
            ) as T
        }
    }
}
