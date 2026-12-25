package si.goat.mobile.features.pairing.flow

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.pairing.pairing.PairingDiagnosis
import si.goat.mobile.features.pairing.pairing.PairingHost
import si.goat.mobile.features.pairing.pairing.PenIdentityOutcome
import si.goat.mobile.features.pairing.pairing.PenIdentityState
import si.goat.mobile.features.pairing.pairing.PenMachine
import si.goat.mobile.features.pairing.pairing.PenPairingOutcome
import si.goat.mobile.features.pairing.pairing.PenPairingRequest
import si.goat.mobile.features.pairing.pairing.PenPairingView

/**
 * The Pen pairing part of RN `ConnectionsNewRouteScreen`: `startPenPairing` (lines 343-498),
 * `resetPenPairingAndScanAgain` (500-521), the paired-machines list (`usePairedPenMachines`) and the hub choice
 * after a Pen pairing (`selectPairedPenHub`, penHubPairing.ts:70-92).
 */
internal class PairingPenFlow(
    private val host: PairingHost,
    private val penChannel: PenChannel,
    private val scope: CoroutineScope,
    private val cleanupScope: CoroutineScope,
    private val state: MutableStateFlow<PairingRouteUiState>,
    private val emit: (PairingEffect) -> Unit,
    private val routeFor: () -> String?,
    private val isCleared: () -> Boolean,
    private val clearHubAttempt: () -> Unit,
    private val completeHubPairing: suspend (environmentId: String, isCurrent: () -> Boolean) -> Boolean,
    private val confirmNewKeys: suspend (machine: String) -> Boolean = { false },
) {
    private var attempt = 0
    private var heldLink: String? = null
    private var running = false
    private var resuming = false

    /**
     * RN `pendingCancelRef`: cancellations and discards run one after another, and a new pairing starts only
     * after they finished, so a late discard can never drop the attempt that replaced it. The queue runs on
     * [cleanupScope], so leaving the page while a cancel or discard is pending still finishes it.
     */
    private var pendingCancel: Job? = null

    /** Ends the current attempt: its late results are dropped and the same invite may start again. */
    fun invalidate() {
        attempt += 1
        heldLink = null
    }

    fun onCleared() {
        attempt += 1
        if (running) {
            running = false
            val discard = !resuming
            enqueueCleanup { runCatching { host.cancelPenPairing(discard) } }
        }
    }

    /** RN `cancelRunningPenController`: queues the cancel behind earlier ones and waits for all of them. */
    suspend fun cancelRunning(discardPending: Boolean? = null) {
        if (running) {
            running = false
            val discard = discardPending ?: !resuming
            enqueueCleanup { runCatching { host.cancelPenPairing(discard) } }
        }
        pendingCancel?.join()
    }

    private fun enqueueCleanup(work: suspend () -> Unit) {
        val previous = pendingCancel
        pendingCancel = cleanupScope.launch {
            previous?.join()
            work()
        }
    }

    /** RN `startPenPairing(input, pastedText, confirmedMachine)`. [scanned] is true only for a code that the camera read. */
    fun start(input: String?, resumeNodeId: String?, pastedText: String?, confirmedMachine: String?, scanned: Boolean = false) {
        val trimmed = input?.trim().orEmpty()
        if (trimmed.isEmpty() && resumeNodeId == null) return
        val classified = if (resumeNodeId != null) null else PairingInput.classify(trimmed, penChannel)
        if (classified is ClassifiedPairingInput.PenLink && classified.channelMismatch != null) {
            emit(PairingEffect.Haptic(success = false))
            state.update { it.copy(penView = null, diagnosis = null, penError = formatPenChannelMismatch(classified.channelMismatch)) }
            emit(PairingEffect.RevealTop)
            return
        }
        val payload = (classified as? ClassifiedPairingInput.PenLink)?.payload ?: trimmed
        val invite = resumeNodeId ?: penPairingInviteKey(payload)
        if (heldLink == invite) {
            emit(PairingEffect.RevealTop)
            return
        }
        heldLink = invite
        val mine = ++attempt
        val isCurrent = { attempt == mine && !isCleared() }
        val release = { if (attempt == mine) heldLink = null }

        clearHubAttempt()
        state.update {
            it.copy(
                scanComplete = true,
                penError = null,
                diagnosis = null,
                penCodeInput = "",
                lastPairingCode = null,
                networkPathNotice = null,
                penIdentityState = PenIdentityState.IDLE,
                confirmedPenMachine = confirmedMachine,
                penView = PenPairingView.Dialling(replacing = false),
            )
        }
        emit(PairingEffect.RevealTop)

        scope.launch {
            cancelRunning()
            if (!isCurrent()) return@launch
            val route = routeFor()
            if (route != null) {
                val error = runCatching { host.verifyPenRoute(route, payload.takeIf { resumeNodeId == null }, resumeNodeId) }
                    .getOrElse { if (it is kotlinx.coroutines.CancellationException) throw it else it.message ?: PEN_FAILED_COPY }
                if (error != null) {
                    release()
                    if (!isCurrent()) return@launch
                    fail(error)
                    return@launch
                }
            }
            if (!isCurrent()) return@launch
            running = true
            resuming = resumeNodeId != null
            val request = resumeNodeId?.let { PenPairingRequest.Resume(it) } ?: PenPairingRequest.Payload(payload)
            val outcome = runCatching {
                host.runPenPairing(request, scanned, { machine -> isCurrent() && confirmNewKeys(machine) }) { view -> if (isCurrent()) showRunningView(view) }
            }.getOrElse {
                if (it is kotlinx.coroutines.CancellationException) throw it
                PenPairingOutcome.Failed(it.message ?: PEN_FAILED_COPY)
            }
            if (attempt == mine) running = false
            when (outcome) {
                is PenPairingOutcome.Failed -> {
                    release()
                    if (isCurrent()) fail(outcome.message, outcome.diagnosis)
                }
                is PenPairingOutcome.Finished -> finish(outcome.view, resumeNodeId, pastedText, isCurrent, release)
            }
        }
    }

    private fun showRunningView(view: PenPairingView) {
        if (view == PenPairingView.Superseded) return
        state.update {
            when (view) {
                is PenPairingView.Code -> it.copy(penView = view, lastPairingCode = view.code, penCodeInput = "")
                is PenPairingView.Checking -> it.copy(penView = view)
                else -> it.copy(penView = view, lastPairingCode = null)
            }
        }
    }

    private fun fail(message: String, diagnosis: PairingDiagnosis? = null) {
        emit(PairingEffect.Haptic(success = false))
        state.update { it.copy(penView = null, lastPairingCode = null, penError = message, diagnosis = diagnosis) }
    }

    private suspend fun finish(
        view: PenPairingView?,
        resumeNodeId: String?,
        pastedText: String?,
        isCurrent: () -> Boolean,
        release: () -> Unit,
    ) {
        if (view == null) {
            release()
            if (!isCurrent()) return
            state.update { it.copy(penView = null) }
            refreshMachines()
            return
        }
        if (view !is PenPairingView.Paired) release()
        if (!isCurrent()) return
        if (view != PenPairingView.Superseded) state.update { it.copy(penView = pairingViewAfterAttempt(view, resumeNodeId)) }
        if (view !is PenPairingView.Paired) {
            if (resumeNodeId != null) refreshMachines()
            if (view is PenPairingView.Refused || view is PenPairingView.NotPaired) {
                state.update { it.copy(lastPairingCode = null) }
                emit(PairingEffect.Haptic(success = false))
            }
            return
        }
        state.update { it.copy(lastPairingCode = null) }
        emit(PairingEffect.Haptic(success = true))
        // The invite is used up: a second paste of it could only be refused (#5667).
        if (pastedText != null) emit(PairingEffect.ClearClipboardIfText(pastedText))
        state.update { it.copy(penIdentityState = PenIdentityState.IDENTIFYING) }
        refreshMachines()
        if (!isCurrent()) return
        val outcome = runCatching { host.awaitPenIdentity() }.getOrDefault(PenIdentityOutcome.PENDING)
        if (!isCurrent()) return
        val machines = refreshMachines()
        if (state.value.selectingHub) {
            val saveError = selectPairedHub(outcome, view.machineNodeId, machines, isCurrent)
            if (saveError != null) state.update { it.copy(completionError = saveError) }
        }
        if (isCurrent()) {
            state.update {
                it.copy(
                    penIdentityState = when (outcome) {
                        PenIdentityOutcome.COMPLETED -> PenIdentityState.COMPLETED
                        PenIdentityOutcome.PENDING -> PenIdentityState.PENDING
                        PenIdentityOutcome.REFUSED -> PenIdentityState.REFUSED
                    },
                )
            }
        }
    }

    /** RN `selectPairedPenHub`: a completed identity becomes the hub; returns the error to show, else null. */
    private suspend fun selectPairedHub(
        outcome: PenIdentityOutcome,
        nodeId: String?,
        machines: List<PenMachine>?,
        isCurrent: () -> Boolean,
    ): String? {
        if (outcome != PenIdentityOutcome.COMPLETED || nodeId == null) return null
        return try {
            val list = machines ?: (host.listPenMachines() as? CoreValueResult.Success)?.value?.machines.orEmpty()
            val paired = list.firstOrNull { it.nodeId == nodeId }
            val environmentId = paired?.environmentId
            if (environmentId == null || paired.refusedAtEpochMs != null) return null
            if (completeHubPairing(environmentId, isCurrent)) scope.launch { refreshMachines() }
            null
        } catch (error: Exception) {
            if (error is kotlinx.coroutines.CancellationException) throw error
            if (isCurrent()) error.message ?: SAVE_HUB_FAILED_COPY else null
        }
    }

    /** RN `resetPenPairingAndScanAgain`: Scan again keeps a stuck attempt; Cancel and Discard drop it. */
    fun scanAgain(discardStuck: Boolean) {
        val pendingNodeId = (state.value.displayedPenView as? PenPairingView.PendingUnresolved)?.nodeId
        val wasRunning = running
        running = false
        invalidate()
        state.update {
            it.copy(
                penView = null,
                penError = null,
                diagnosis = null,
                penIdentityState = PenIdentityState.IDLE,
                penCodeInput = "",
                lastPairingCode = null,
                networkPathNotice = null,
                scanComplete = false,
            )
        }
        enqueueCleanup {
            if (wasRunning) runCatching { host.cancelPenPairing(discardStuck) }
            if (discardStuck) {
                runCatching { host.discardPendingPen(pendingNodeId) }
                refreshMachines()
            }
        }
    }

    /** RN `refreshPenMachines`: the machines, or null when the list could not be read. */
    suspend fun refreshMachines(): List<PenMachine>? {
        state.update { it.copy(penMachinesLoading = true) }
        val result = runCatching { host.listPenMachines() }.getOrElse { CoreValueResult.Failure(it.message ?: LOAD_MACHINES_FAILED_COPY) }
        return when (result) {
            is CoreValueResult.Success -> {
                state.update {
                    it.copy(
                        penMachines = result.value.machines,
                        pendingPenNodeIds = result.value.pendingNodeIds,
                        penMachinesLoading = false,
                        penMachinesError = null,
                    )
                }
                result.value.machines
            }
            is CoreValueResult.Failure -> {
                state.update { it.copy(penMachinesLoading = false, penMachinesError = result.message) }
                null
            }
        }
    }

    /** RN `handleRetryPenIdentity` → `recoverMachineIdentities`. */
    fun retryIdentity() {
        if (state.value.penRetryingIdentity) return
        state.update { it.copy(penRetryingIdentity = true, penMachinesError = null) }
        scope.launch {
            try {
                when (val result = host.recoverPenIdentities()) {
                    CoreActionResult.Accepted -> refreshMachines()
                    is CoreActionResult.Rejected -> state.update { it.copy(penMachinesError = result.message) }
                    is CoreActionResult.Unavailable -> state.update { it.copy(penMachinesError = result.reason) }
                    is CoreActionResult.QueuedOffline -> state.update { it.copy(penMachinesError = result.message) }
                }
            } finally {
                state.update { it.copy(penRetryingIdentity = false) }
            }
        }
    }
}

internal const val PEN_FAILED_COPY = "Failed to pair with this machine."
internal const val SAVE_HUB_FAILED_COPY = "Couldn't save the new computer."
internal const val LOAD_MACHINES_FAILED_COPY = "Could not load paired machines."
internal const val SCAN_RELOCK_MILLIS = 600L
internal const val PASTE_NOT_PASTED_COPY =
    "GOAT could not read a link from the clipboard. Copy the pairing link again, or paste it manually under Advanced."
internal const val PASTE_FAILED_COPY = "Could not read the clipboard. Paste the link manually under Advanced."
