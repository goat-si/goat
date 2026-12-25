package si.goat.mobile.features.pairing.flow

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.channels.ReceiveChannel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.pairing.pairing.ConnectHubIntent
import si.goat.mobile.features.pairing.pairing.HubConnectResult
import si.goat.mobile.features.pairing.pairing.NotificationStatus
import si.goat.mobile.features.pairing.pairing.PairingConnectionsSnapshot
import si.goat.mobile.features.pairing.pairing.PairingHost
import si.goat.mobile.features.pairing.pairing.PenIdentityOutcome
import si.goat.mobile.features.pairing.pairing.PenIdentityState
import si.goat.mobile.features.pairing.pairing.PenMachine
import si.goat.mobile.features.pairing.pairing.PenPairingOutcome
import si.goat.mobile.features.pairing.pairing.PenPairingRequest
import si.goat.mobile.features.pairing.pairing.PenPairingView
import si.goat.mobile.features.pairing.pairing.SavedEnvironment

/** RN `readClipboardTextSafely` result (usePairingLifecycleGuards.ts). */
sealed interface ClipboardRead {
    data class Text(val text: String) : ClipboardRead
    data object NotPasted : ClipboardRead
    data object Failed : ClipboardRead
}

private enum class InputSource { QR, PASTE, PEN_FIELD }

/**
 * The state machine of RN `ConnectionsNewRouteScreen` (routes Pair, ConnectionsNew and SettingsEnvironmentNew):
 * scan first, paste, Advanced (Pen link), the Pen verification flow, the hub choice and the
 * approval QR hand-off. Comments name the RN lines each step follows.
 */
class PairingRouteViewModel(
    private val host: PairingHost,
    private val penChannel: PenChannel,
    params: PairingRouteParams,
    /** RN `__DEV__`: route `pairingUrl` prefill and `autoConnect` exist for development builds only. */
    private val allowDevPrefill: Boolean,
    private val scope: CoroutineScope,
    /** Outlives [scope], so leaving the page can still cancel a running pairing. */
    private val cleanupScope: CoroutineScope,
) {
    private val _state = MutableStateFlow(PairingRouteUiState())
    val state: StateFlow<PairingRouteUiState> = _state.asStateFlow()

    private val _effects = Channel<PairingEffect>(Channel.UNLIMITED)
    val effects: ReceiveChannel<PairingEffect> get() = _effects

    /** The approval sheet entry ([LocalQrApprovalLauncher]); null while no sheet is provided. */
    var qrApprovalLauncher: QrApprovalLauncher? = null

    private var params = params
    private var openedIntent: ConnectHubIntent? = null

    /** The computer that "Change machine" replaces, chosen with [openedIntent]: once paired, the new computer is the one in use. */
    private var replaceTarget: SavedEnvironment? = null
    private var connections = PairingConnectionsSnapshot(loaded = false)
    private var hubAttempt = 0
    private var submitting = false
    private var scannerLocked = false
    private var approvalScanParked = false
    private var dismissedPenLinkKey: String? = null
    private var autoConnectedIdentity: List<String?>? = null
    private var pendingRemoval: CompletableDeferred<Boolean>? = null
    private var pendingNewKeys: CompletableDeferred<Boolean>? = null
    private var cleared = false
    private var knowsPenMachines = false

    private val penFlow = PairingPenFlow(
        host = host,
        penChannel = penChannel,
        scope = scope,
        cleanupScope = cleanupScope,
        state = _state,
        emit = ::emit,
        routeFor = { this.params.routeFor },
        isCleared = { cleared },
        clearHubAttempt = ::clearAttempt,
        completeHubPairing = ::completeHubPairing,
        confirmNewKeys = ::askAboutNewKeys,
    )

    private val routePairingUrl: String get() = if (allowDevPrefill) params.pairingUrl?.trim().orEmpty() else ""
    private val penLinkKey: String get() = (params.identity + params.linkDelivery).toString()

    fun start() {
        resetForRoute()
        scope.launch { host.connections.collect(::onConnections) }
        scope.launch { refreshPenMachines() }
    }

    /** A link retargeted the open page (GoatDeepLink pairing delivery); a new route identity starts over. */
    fun onRouteParams(next: PairingRouteParams) {
        if (next == params) return
        val identityChanged = next.identity != params.identity
        params = next
        if (identityChanged) {
            // RN: a replaced route invalidates pending attempts and discards an active Pen pairing (lines 274-284).
            hubAttempt += 1
            penFlow.invalidate()
            submitting = false
            openedIntent = null
            replaceTarget = null
            scope.launch { cancelRunningPen() }
            resetForRoute()
            onConnections(connections)
            scope.launch { refreshPenMachines() }
        } else {
            updateIncomingLink()
        }
    }

    fun onCleared() {
        cleared = true
        hubAttempt += 1
        penFlow.onCleared()
    }

    // Catalog

    private fun onConnections(snapshot: PairingConnectionsSnapshot) {
        connections = snapshot
        val resolved = resolveConnectHubIntent(params.intent, params.routeFor, snapshot.environments.size)
        // Fixed once the saved environments are known (lines 96-104).
        if (snapshot.loaded && openedIntent == null) {
            openedIntent = resolved
            replaceTarget = if (resolved == ConnectHubIntent.CHANGE_HUB) replaceTargetIn(snapshot) else null
        }
        val intent = openedIntent ?: resolved
        _state.update {
            it.copy(
                intent = intent,
                copy = screenCopy(intent, it.isFirstConnection),
                pairingReady = snapshot.loaded,
                hostAttached = snapshot.attached,
                hasAccount = snapshot.hasAccount,
                networkOffline = snapshot.networkOffline,
                // Without a pairing host the page says so once, where RN shows the saved hub's error.
                hubError = if (snapshot.attached) snapshot.hubError else PairingHost.NOT_ATTACHED,
            )
        }
        decideFirstConnection()
        maybeAutoConnect()
    }

    /** The computer the page was opened for, else the one in use. An id that is not saved here names nothing to remove. */
    private fun replaceTargetIn(snapshot: PairingConnectionsSnapshot): SavedEnvironment? {
        val id = params.replaceEnvironmentId ?: selectHubEnvironmentId(snapshot.environments, snapshot.storedHubId)
        return snapshot.environments.firstOrNull { it.environmentId == id }
    }

    /** Once for the page: the face of a first connection stays while the machine it greets is being paired. */
    private fun decideFirstConnection() {
        if (_state.value.isFirstConnection != null || !connections.loaded || !knowsPenMachines) return
        _state.update {
            val isFirst = params.routeFor == null && connections.environments.isEmpty() &&
                it.penMachines.isEmpty() && it.pendingPenNodeIds.isEmpty()
            it.copy(isFirstConnection = isFirst, copy = screenCopy(it.intent, isFirst))
        }
    }

    /** A link always comes to add a machine. Without one on this phone there is no other, also while the first is paired. */
    private fun screenCopy(intent: ConnectHubIntent, isFirstConnection: Boolean?): PairingScreenCopy {
        val hasNoMachine = isFirstConnection ?: (connections.loaded && connections.environments.isEmpty())
        return pairingScreenCopy(if (hasNoMachine && intent == ConnectHubIntent.ADD_SERVER) ConnectHubIntent.HUB else intent)
    }

    private fun resetForRoute() {
        _state.update {
            it.copy(
                isSubmitting = false,
                pairingConnectionError = null,
                diagnosis = null,
                completionError = null,
                penView = null,
                confirmedPenMachine = null,
                penError = null,
                penIdentityState = PenIdentityState.IDLE,
                penCodeInput = "",
                lastPairingCode = null,
                networkPathNotice = null,
                penLinkInput = routePairingUrl,
                advancedExpanded = it.advancedExpanded || params.routeFor != null || routePairingUrl.isNotEmpty(),
                scanComplete = false,
            )
        }
        dismissedPenLinkKey = null
        updateIncomingLink()
    }

    private fun maybeAutoConnect() {
        val auto = params.autoConnect == "1" || params.autoConnect == "true"
        if (!connections.loaded || !auto || routePairingUrl.isEmpty() || autoConnectedIdentity == params.identity) return
        autoConnectedIdentity = params.identity
        scope.launch { connectAndClose(routePairingUrl) }
    }

    // Incoming goat2://pair?pen= link (IncomingPenLinkCard)

    private fun updateIncomingLink() {
        val link = resolvePenPairingDeepLink(params.pen, penChannel)
        if (link == null || dismissedPenLinkKey == penLinkKey) {
            _state.update { it.copy(incomingPenLink = null) }
            return
        }
        when (link) {
            PenPairingDeepLink.Invalid -> _state.update { it.copy(incomingPenLink = IncomingPenLinkState(link, inspecting = false, machine = null)) }
            is PenPairingDeepLink.Valid -> {
                _state.update { it.copy(incomingPenLink = IncomingPenLinkState(link, inspecting = true, machine = null)) }
                val key = penLinkKey
                scope.launch {
                    val machine = runCatching { host.inspectPenInvite(link.payload) }.getOrNull()
                    if (key == penLinkKey) _state.update { it.copy(incomingPenLink = it.incomingPenLink?.copy(inspecting = false, machine = machine)) }
                }
            }
        }
    }

    fun onIncomingPenConfirm() {
        val incoming = _state.value.incomingPenLink ?: return
        val payload = (incoming.link as? PenPairingDeepLink.Valid)?.payload ?: return
        val machine = incoming.machine ?: return
        dismissIncomingLink()
        startPenPairing(payload, pastedText = null, confirmedMachine = machine)
    }

    fun onIncomingPenCancel() = dismissIncomingLink()

    private fun dismissIncomingLink() {
        dismissedPenLinkKey = penLinkKey
        _state.update { it.copy(incomingPenLink = null) }
    }

    // Scan and paste

    /** RN `handleScanPress` (lines 641-657): the screen asks for the camera, then calls [onCameraPermissionResult]. */
    fun onScanPress() {
        if (submitting || !connections.loaded) return
        clearAttempt()
        emit(PairingEffect.RequestCameraPermission)
    }

    fun onCameraPermissionResult(granted: Boolean, canAskAgain: Boolean) {
        when {
            granted -> {
                approvalScanParked = false
                _state.update { it.copy(scanComplete = false) }
            }
            !canAskAgain -> _state.update { it.copy(dialog = PairingDialog.CameraAccessNeeded) }
        }
    }

    /** RN `onCameraGrantedOnResume`: access granted in Settings starts the camera again. */
    fun onCameraGrantedOnResume() {
        if (!approvalScanParked) _state.update { it.copy(scanComplete = false) }
    }

    fun onCancelScan() = _state.update { it.copy(scanComplete = true) }

    /** RN `handleQrScan` (lines 659-673). */
    fun onQrScanned(raw: String) {
        val current = _state.value
        if (approvalScanParked || scannerLocked || current.scanComplete || submitting || !current.pairingReady || current.penPairingActive) return
        scannerLocked = true
        if (handleClassifiedInput(raw, InputSource.QR)) {
            scannerLocked = false
        } else {
            scope.launch {
                delay(SCAN_RELOCK_MILLIS)
                scannerLocked = false
            }
        }
    }

    /** RN `handlePastePairingLink` (lines 590-617). */
    fun onPasteRequested(read: suspend () -> ClipboardRead) {
        val current = _state.value
        if (current.pastingClipboard || current.isSubmitting || current.penPairingActive || !current.pairingReady) return
        _state.update { it.copy(pastingClipboard = true) }
        scope.launch {
            try {
                when (val result = runCatching { read() }.getOrDefault(ClipboardRead.Failed)) {
                    is ClipboardRead.Text -> handleClassifiedInput(result.text, InputSource.PASTE)
                    else -> {
                        _state.update {
                            it.copy(
                                penView = null,
                                penError = if (result == ClipboardRead.NotPasted) PASTE_NOT_PASTED_COPY else PASTE_FAILED_COPY,
                                advancedExpanded = true,
                            )
                        }
                        emit(PairingEffect.RevealTop)
                    }
                }
            } finally {
                _state.update { it.copy(pastingClipboard = false) }
            }
        }
    }

    /** RN `handleClassifiedInput` (lines 549-588). True when the input was acted on. */
    private fun handleClassifiedInput(raw: String, source: InputSource): Boolean {
        val classified = PairingInput.classify(raw, penChannel)
        return when (classified) {
            is ClassifiedPairingInput.ApprovalQr -> {
                val launch = qrApprovalLauncher?.open(classified.raw)
                    ?: QrApprovalLaunch.Rejected(ClassifiedPairingInput.ApproveQrInvalid)
                when (launch) {
                    QrApprovalLaunch.Opened -> {
                        // Late frames from the camera are ignored until the person starts another scan.
                        approvalScanParked = true
                        scannerLocked = false
                        _state.update { it.copy(penError = null, diagnosis = null, scanComplete = true) }
                        true
                    }
                    is QrApprovalLaunch.Rejected -> reject(launch.rejection)
                }
            }
            is ClassifiedPairingInput.PenLink -> {
                val mismatch = classified.channelMismatch
                if (mismatch != null) {
                    emit(PairingEffect.Haptic(success = false))
                    _state.update { it.copy(penView = null, diagnosis = null, penError = formatPenChannelMismatch(mismatch)) }
                    emit(PairingEffect.RevealTop)
                } else {
                    _state.update { it.copy(penLinkInput = classified.payload) }
                    startPenPairing(classified.payload, pastedText = raw.takeIf { source == InputSource.PASTE }, scanned = source == InputSource.QR)
                }
                true
            }
            is ClassifiedPairingInput.HubLink -> {
                scannerLocked = false
                _state.update { it.copy(scanComplete = true) }
                scope.launch { connectAndClose(classified.pairingUrl) }
                true
            }
            else -> reject(classified)
        }
    }

    private fun reject(classified: ClassifiedPairingInput): Boolean {
        emit(PairingEffect.Haptic(success = false))
        _state.update { it.copy(penView = null, diagnosis = null, penError = formatRejectedPairingInput(classified)) }
        emit(PairingEffect.RevealTop)
        return false
    }

    // Advanced

    fun onToggleAdvanced() = _state.update { it.copy(advancedExpanded = !it.advancedExpanded) }

    fun onEnterManual() {
        _state.update { it.copy(advancedExpanded = true) }
        emit(PairingEffect.RevealManual)
    }

    /** RN `handlePenLinkChange`: a complete Pen link starts pairing as soon as it is typed or pasted. */
    fun onPenLinkChange(value: String) {
        _state.update { it.copy(penLinkInput = value, penError = null, pairingConnectionError = null, diagnosis = null) }
        val classified = PairingInput.classify(value, penChannel)
        if (classified is ClassifiedPairingInput.PenLink && classified.channelMismatch == null) {
            startPenPairing(classified.payload, pastedText = null)
        }
    }

    fun onPenLinkSubmit() {
        val trimmed = _state.value.penLinkInput.trim()
        if (trimmed.isNotEmpty()) handleClassifiedInput(trimmed, InputSource.PEN_FIELD)
    }

    private fun clearAttempt() {
        hubAttempt += 1
        submitting = false
        _state.update { it.copy(isSubmitting = false, pairingConnectionError = null, diagnosis = null, completionError = null) }
    }

    // A GOAT 1 hub link that was scanned or pasted. The host answers why it cannot pair.

    /** RN `connectAndClose` (lines 675-770). */
    private suspend fun connectAndClose(pairingUrl: String) {
        if (submitting || !connections.loaded) return
        val attempt = ++hubAttempt
        val isCurrent = { hubAttempt == attempt && !cleared }
        submitting = true
        _state.update { it.copy(isSubmitting = true, pairingConnectionError = null, diagnosis = null, completionError = null) }
        try {
            val result = host.connectHub(pairingUrl, params.routeFor, params.preferRoute)
            if (!isCurrent()) return
            when (result) {
                is HubConnectResult.Unsupported -> _state.update { it.copy(dialog = PairingDialog.ClientNotSupported(result.message)) }
                is HubConnectResult.Failed -> {
                    _state.update {
                        it.copy(
                            pairingConnectionError = result.message,
                            diagnosis = result.diagnosis,
                        )
                    }
                    emit(PairingEffect.Haptic(success = false))
                }
                is HubConnectResult.Connected -> {
                    if (!completeHubPairing(result.environmentId, isCurrent)) return
                    emit(PairingEffect.Haptic(success = true))
                    emit(PairingEffect.Leave)
                }
            }
        } catch (error: Exception) {
            if (error is kotlinx.coroutines.CancellationException) throw error
            if (!isCurrent()) return
            _state.update {
                it.copy(completionError = error.message ?: SAVE_HUB_FAILED_COPY)
            }
        } finally {
            if (isCurrent()) {
                submitting = false
                _state.update { it.copy(isSubmitting = false) }
            }
        }
    }

    /** RN `completeHubPairing` → `rememberAndReplaceHub` → `finishHubPairing` (penHubPairing.ts, connectHubIntent.ts). */
    private suspend fun completeHubPairing(pairedId: String, isCurrent: () -> Boolean): Boolean {
        if (!isCurrent()) return false
        val intent = _state.value.intent
        val replaced = replaceTarget
        // RN `remember` rejects when the hub could not be saved; nothing is replaced then (penHubPairing.ts:56-60).
        when (val saved = host.rememberHub(intent, pairedId)) {
            CoreActionResult.Accepted -> Unit
            is CoreActionResult.Rejected -> throw IllegalStateException(saved.message)
            is CoreActionResult.Unavailable -> throw IllegalStateException(saved.reason)
            is CoreActionResult.QueuedOffline -> throw IllegalStateException(saved.message)
        }
        if (!isCurrent()) return false
        if (intent != ConnectHubIntent.CHANGE_HUB || replaced == null || replaced.environmentId == pairedId) return true
        if (connections.environments.none { it.environmentId == replaced.environmentId }) return true
        val replacedLabel = replaced.label.ifBlank { replaced.environmentId }
        val removalFailed = try {
            // Its drafts, unsent messages and tasks go with it, so only the person can decide, also when no other computer depends on it.
            val confirmed = askRemoval(replacedLabel, host.hubDependentsNotice(replaced.environmentId, replacedLabel))
            if (!confirmed || !isCurrent()) {
                false
            } else {
                host.removeEnvironment(replaced.environmentId) !is CoreActionResult.Accepted
            }
        } catch (error: Exception) {
            if (error is kotlinx.coroutines.CancellationException) throw error
            true
        }
        if (!isCurrent()) return false
        if (!removalFailed) return true
        _state.update { it.copy(completionError = "Connected to the new computer, but couldn't remove $replacedLabel. Remove it from Environments.") }
        emit(PairingEffect.Haptic(success = false))
        return false
    }

    private suspend fun askRemoval(label: String, notice: String?): Boolean {
        val answer = CompletableDeferred<Boolean>()
        pendingRemoval = answer
        _state.update { it.copy(dialog = PairingDialog.RemoveOldHub(label, notice)) }
        return answer.await()
    }

    fun onConfirmRemoveOldHub(remove: Boolean) {
        _state.update { it.copy(dialog = null) }
        pendingRemoval?.complete(remove)
        pendingRemoval = null
    }

    fun onDialogDismiss() {
        when (_state.value.dialog) {
            is PairingDialog.RemoveOldHub -> onConfirmRemoveOldHub(false)
            is PairingDialog.ConfirmedMachineChanged -> onConfirmNewKeys(false)
            else -> _state.update { it.copy(dialog = null) }
        }
    }

    /** Without a clear yes the saved computer keeps its keys. */
    private suspend fun askAboutNewKeys(machine: String): Boolean {
        val answer = CompletableDeferred<Boolean>()
        pendingNewKeys?.complete(false)
        pendingNewKeys = answer
        _state.update { it.copy(dialog = PairingDialog.ConfirmedMachineChanged(machine)) }
        return answer.await()
    }

    fun onConfirmNewKeys(replace: Boolean) {
        _state.update { it.copy(dialog = null) }
        pendingNewKeys?.complete(replace)
        pendingNewKeys = null
    }

    // Pen pairing card

    private fun startPenPairing(input: String, pastedText: String?, confirmedMachine: String? = null, scanned: Boolean = false) =
        penFlow.start(input, resumeNodeId = null, pastedText = pastedText, confirmedMachine = confirmedMachine, scanned = scanned)

    private suspend fun cancelRunningPen() = penFlow.cancelRunning()

    private suspend fun refreshPenMachines() {
        if (!connections.attached || penFlow.refreshMachines() == null) return
        knowsPenMachines = true
        decideFirstConnection()
    }

    fun onPenCodeInput(value: String) = _state.update { it.copy(penCodeInput = value) }

    fun onPenScanAgain() {
        approvalScanParked = false
        scannerLocked = false
        penFlow.scanAgain(discardStuck = false)
    }

    fun onPenCancel() {
        approvalScanParked = false
        scannerLocked = false
        penFlow.scanAgain(discardStuck = true)
    }

    fun onPenDiscardPending() = onPenCancel()

    fun onPenResume() {
        val nodeId = _state.value.pendingPenNodeId ?: return
        penFlow.start(input = null, resumeNodeId = nodeId, pastedText = null, confirmedMachine = null)
    }

    /** RN `handlePenDone`: back to where the page was opened from. */
    fun onPenDone() = emit(PairingEffect.Leave)

    fun onRetryPenIdentity() = penFlow.retryIdentity()

    // Leaving, network, notifications and foreground (usePairingLifecycleGuards.ts)

    /** Back or a swipe away: true when the page asks first because a Pen pairing is running. */
    fun requestLeave(): Boolean {
        val current = _state.value
        if (!current.penPairingActive) return false
        if (current.dialog == null) {
            val tag = current.penView
            _state.update { it.copy(dialog = PairingDialog.CancelPairing(tag is PenPairingView.Code || tag is PenPairingView.Checking)) }
        }
        return true
    }

    /** "Cancel pairing" in that dialog: the attempt and its pending keys are dropped, then the page closes. */
    fun onConfirmCancelPairing() {
        _state.update { it.copy(dialog = null) }
        penFlow.invalidate()
        scope.launch {
            penFlow.cancelRunning(discardPending = true)
            emit(PairingEffect.Leave)
        }
    }

    /** A network path change while pairing runs (subscribePenNetworkPath). */
    fun onNetworkPath(satisfied: Boolean) {
        if (!_state.value.penPairingActive) {
            _state.update { it.copy(networkPathNotice = null) }
            return
        }
        _state.update {
            it.copy(
                networkPathNotice = if (satisfied) {
                    "Network switched. Checking connection with GOAT Desktop…"
                } else {
                    "This phone is offline. Reconnect to Wi-Fi or cellular to finish pairing."
                },
            )
        }
    }

    fun onNotificationStatus(status: NotificationStatus) = _state.update { it.copy(notificationStatus = status) }

    /** The app came back to the front: the machine list may have changed. */
    fun onForeground() {
        scope.launch { refreshPenMachines() }
    }

    private fun emit(effect: PairingEffect) {
        _effects.trySend(effect)
    }
}
