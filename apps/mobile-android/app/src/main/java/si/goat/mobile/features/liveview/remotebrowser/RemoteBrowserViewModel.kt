package si.goat.mobile.features.liveview.remotebrowser

import androidx.annotation.StringRes
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlin.math.hypot
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import si.goat.mobile.R
import si.goat.mobile.features.liveview.RustControlLease
import si.goat.mobile.features.liveview.RustControlLeaseHolder
import si.goat.mobile.features.liveview.RustLiveViewAccessMode
import si.goat.mobile.features.liveview.RustLiveViewFrameTelemetryInput
import si.goat.mobile.features.liveview.RustLiveViewSessionStatus
import si.goat.mobile.features.liveview.RustLiveViewStoreAdapter
import si.goat.mobile.features.liveview.RustLiveViewTargetKind
import si.goat.mobile.features.liveview.overlay.Wave11FText

class RemoteBrowserViewModel(
    internal val client: RemoteBrowserClient,
    initialControl: RemoteBrowserControlState,
    private val releaseScope: CoroutineScope = RemoteBrowserControlQueue.scope,
    internal val controlQueue: RemoteBrowserControlQueue = RemoteBrowserControlQueue.shared,
    /** A watching surface (the thread's browser card): it never claims or releases the phone's control lease. */
    private val viewOnly: Boolean = false,
    private val nowMs: () -> Long = { System.currentTimeMillis() },
) : ViewModel() {
    private val liveViewStore: RustLiveViewStoreAdapter = RustLiveViewStoreAdapter.create()

    /** The thread's browser card shows one tab and goes with it. The full view moves on to the next one. */
    internal val followsTabs: Boolean get() = !viewOnly
    private val _uiState = MutableStateFlow(
        RemoteBrowserUiState(control = initialControl, selectedTabId = initialControl.tabId),
    )
    val uiState: StateFlow<RemoteBrowserUiState> = _uiState.asStateFlow()
    private val storeSessionId: String = "${initialControl.threadId}:${initialControl.surface.name}"
    private var frameSeq = 0L

    private fun toRustAccess(access: RemoteBrowserLiveAccess): RustLiveViewAccessMode = when (access) {
        RemoteBrowserLiveAccess.OFF -> RustLiveViewAccessMode.OFF
        RemoteBrowserLiveAccess.VIEW -> RustLiveViewAccessMode.VIEW_ONLY
        RemoteBrowserLiveAccess.CONTROL -> RustLiveViewAccessMode.CONTROL
    }

    private fun toRustLease(state: RemoteBrowserControlState): RustControlLease {
        val holder = when {
            state.controller == RemoteBrowserController.YOU && state.canOperate -> RustControlLeaseHolder.LOCAL_OPERATOR
            state.controller == RemoteBrowserController.AGENT -> RustControlLeaseHolder.AGENT
            state.controller == RemoteBrowserController.ANOTHER_VIEWER -> RustControlLeaseHolder.REMOTE_VIEWER
            else -> RustControlLeaseHolder.NONE
        }
        val granted = nowMs()
        return RustControlLease(
            holder = holder,
            leaseId = state.tabId ?: state.threadId,
            grantedAtMs = granted,
            expiresAtMs = if (holder == RustControlLeaseHolder.LOCAL_OPERATOR) granted + 60_000L else 0L,
        )
    }

    private inline fun withLiveStoreSession(block: () -> Unit) {
        if (liveViewStore.session(storeSessionId) != null) block()
    }

    /** Keys and text reach the page in the order they were typed. */
    private val typing = Mutex()
    private var controlEpoch = 0
    private var releaseGeneration = 0
    private var requestedTabId: String? = initialControl.tabId
    private var activeLeaseToken: Long? = null
    private var pendingOpenedControl: RemoteBrowserControlState? = null
    /** Ownership token taken when the open request that produced [pendingOpenedControl] began. */
    private var pendingOpenedToken: Long = 0L
    private val pendingReleaseTabs = mutableMapOf<String, Int>()
    private val closedTabIds = mutableSetOf<String>()
    @Volatile private var disconnected = false

    init {
        liveViewStore.openSession(
            sessionId = storeSessionId,
            targetKind = if (initialControl.surface == RemoteBrowserSurface.DESKTOP) RustLiveViewTargetKind.DESKTOP_APP else RustLiveViewTargetKind.BROWSER_TAB,
            targetId = initialControl.tabId ?: initialControl.threadId,
            accessMode = toRustAccess(_uiState.value.liveAccess),
        )
        liveViewStore.applyControlLease(storeSessionId, toRustLease(initialControl))
        if (initialControl.controller == RemoteBrowserController.YOU && initialControl.canOperate) {
            activeLeaseToken = controlQueue.claimOwnership(targetOf(initialControl), initialControl.tabId)
        }
    }

    /**
     * Synchronously invalidates any pending take/open and routes any held lease through the
     * process-wide per-target control queue (RN useGoat2LiveView.ts:193-208,622-653).
     */
    fun cancelAndReleaseControl() {
        val snap = _uiState.value
        invalidateControlEpoch(releasePendingOpened = true)
        if (snap.hasControlLease) startRelease(snap.control)
    }

    override fun onCleared() {
        cancelAndReleaseControl()
        liveViewStore.closeSession(storeSessionId)
        super.onCleared()
    }

    fun onStreamStarts() = _uiState.update { it.atStreamStart() }

    /** [isFor] says whether the frame belongs to the tab that is selected at the moment it is shown. */
    fun onFrame(frame: RemoteBrowserFrame, isFor: (selectedTabId: String?) -> Boolean = { true }) {
        if (!isFor(_uiState.value.selectedTabId)) return
        when (frame) {
            is RemoteBrowserFrame.Unavailable -> {
                disconnected = frame.reason == "disconnected"
                if (_uiState.value.liveAccess == RemoteBrowserLiveAccess.OFF) return
                withLiveStoreSession { liveViewStore.setSessionStatus(storeSessionId, RustLiveViewSessionStatus.PAUSED) }
                _uiState.update { if (isFor(it.selectedTabId)) it.copy(frame = null, streamUnavailableReason = frame.reason) else it }
            }
            is RemoteBrowserFrame.Image -> {
                disconnected = false
                val state = _uiState.value
                if (state.liveAccess == RemoteBrowserLiveAccess.OFF || state.selectedTabId in closedTabIds) return
                if (state.isStoppedFor(frame)) return
                withLiveStoreSession {
                    liveViewStore.setSessionStatus(storeSessionId, RustLiveViewSessionStatus.STREAMING)
                    liveViewStore.ingestFrameTelemetry(
                        storeSessionId,
                        RustLiveViewFrameTelemetryInput(frame.width, frame.height, frame.width, frame.height, ++frameSeq, nowMs(), false),
                    )
                }
                _uiState.update { if (isFor(it.selectedTabId)) it.showing(frame) else it }
            }
        }
    }

    fun onControlState(state: RemoteBrowserControlState) {
        disconnected = false
        if (viewOnly) {
            _uiState.update { it.copy(control = state.copy(canOperate = false)) }
            return
        }
        val target = targetOf(state)
        val tabId = state.tabId ?: _uiState.value.selectedTabId
        if (state.controller == RemoteBrowserController.YOU && state.canOperate) {
            if ((pendingReleaseTabs[tabId.orEmpty()] ?: 0) == 0) {
                activeLeaseToken = controlQueue.claimOwnership(target, tabId)
            }
        } else {
            activeLeaseToken = null
            controlQueue.clearUnresolved(target, tabId)
        }
        withLiveStoreSession { liveViewStore.applyControlLease(storeSessionId, toRustLease(state)) }
        _uiState.update { it.copy(control = state) }
    }

    fun onTabs(tabs: List<RemoteBrowserTab>, ownersReady: Boolean) {
        val snap = _uiState.value
        // The tab a person asked for comes first, also when it is listed late. Else the one on screen stays.
        val wanted = requestedTabId?.takeIf { id -> !ownersReady || tabs.any { it.tabId == id } } ?: snap.selectedTabId
        val selection = selectRemoteBrowserTabs(tabs, ownersReady, wanted)
        val changed = selection.selectedTabId != snap.selectedTabId
        var adoptedControl: RemoteBrowserControlState? = null
        if (changed) {
            val matchingPending = pendingOpenedControl?.takeIf {
                selection.selectedTabId != null && (it.tabId == null || it.tabId == selection.selectedTabId)
            }
            if (matchingPending != null) {
                pendingOpenedControl = null
                adoptedControl = matchingPending.copy(tabId = selection.selectedTabId)
            }
            invalidateControlEpoch(releasePendingOpened = false)
            if (snap.hasControlLease && snap.control.tabId != selection.selectedTabId) startRelease(snap.control)
            if (adoptedControl != null && adoptedControl.controller == RemoteBrowserController.YOU && adoptedControl.canOperate) {
                activeLeaseToken = controlQueue.claimOwnership(targetOf(adoptedControl), selection.selectedTabId)
            }
        }
        _uiState.update { state ->
            // The person can have picked another tab since [snap]. That one stays.
            val selected = if (state.selectedTabId == snap.selectedTabId) selection.selectedTabId else state.selectedTabId
            val isOther = selected != state.selectedTabId
            state.copy(
                tabs = selection.tabs,
                ownersReady = ownersReady,
                selectedTabId = selected,
                frame = if (isOther) null else state.frame,
                streamUnavailableReason = if (isOther) null else state.streamUnavailableReason,
                control = adoptedControl ?: state.control,
            )
        }
    }

    fun selectTab(tabId: String) {
        val snap = _uiState.value
        if (snap.tabs.none { it.tabId == tabId } || snap.selectedTabId == tabId) return
        requestedTabId = tabId
        invalidateControlEpoch(releasePendingOpened = true)
        if (snap.hasControlLease) startRelease(snap.control)
        _uiState.update { it.copy(selectedTabId = tabId, frame = null, streamUnavailableReason = null) }
    }

    /**
     * Closes the real tab on its host (web hostBrowserTabClose.ts:98-129). The host ends a takeover of the tab itself
     * (live_control/close.rs:148) and says so in its control state, so the phone sends no release of its own.
     */
    fun closeTab(tabId: String) {
        val snap = _uiState.value
        val listed = snap.tabs.any { it.tabId == tabId }
        val closability = snap.closabilityFor(tabId)
        val matchesKnownTab = listed || (!snap.ownersReady && !snap.selectedTabId.isNullOrBlank() && tabId == snap.selectedTabId)
        if (!closability.isClosable || !matchesKnownTab || snap.closingTabId != null) return
        _uiState.update { it.copy(closingTabId = tabId, errorMessage = null) }
        viewModelScope.launch {
            var failure: Throwable? = null
            try {
                client.closeTab(snap.control.threadId, tabId)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                failure = error
            }
            val now = _uiState.value
            val reportedClosed = if (tabId == now.selectedTabId) {
                now.unavailableReason == "windowGone"
            } else {
                now.tabs.none { it.tabId == tabId }
            }
            _uiState.update {
                it.copy(
                    closingTabId = null,
                    errorMessage = failure?.takeUnless { reportedClosed }?.let { e -> userMessage(e, R.string.b21_a14_close_tab_failed) }
                        ?: it.errorMessage,
                )
            }
            if (failure == null) {
                onTabClosed(tabId)
                if (_uiState.value.tabs.isEmpty()) _uiState.update { it.copy(leaveRequested = true) }
            }
        }
    }

    /** Closes all agent-owned tabs sequentially, skipping personal PC tabs and reporting honest partial failures. */
    fun closeAllAgentTabs() {
        val snap = _uiState.value
        if (snap.control.surface != RemoteBrowserSurface.BROWSER || snap.closingTabId != null ||
            !snap.phoneMayOperate || !snap.hostAdvertisesControl || snap.liveAccess != RemoteBrowserLiveAccess.CONTROL ||
            snap.unavailableReason == "disconnected"
        ) return
        val targets = snap.agentTabs.map { it.tabId }
        if (targets.isEmpty()) return
        _uiState.update { it.copy(closingTabId = targets.first(), errorMessage = null) }
        viewModelScope.launch {
            var lastFailure: Throwable? = null
            var failedCount = 0
            for (tabId in targets) {
                _uiState.update { it.copy(closingTabId = tabId) }
                try {
                    client.closeTab(snap.control.threadId, tabId)
                    onTabClosed(tabId)
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (error: Exception) {
                    failedCount += 1
                    lastFailure = error
                }
            }
            _uiState.update {
                it.copy(
                    closingTabId = null,
                    errorMessage = lastFailure?.let { e -> userMessage(e, R.string.b21_a14_close_tab_failed) } ?: it.errorMessage,
                    leaveRequested = it.tabs.isEmpty() && failedCount == 0,
                )
            }
        }
    }

    fun consumeLeave() = _uiState.update { it.copy(leaveRequested = false) }

    fun setAgentStepRunning(running: Boolean) = _uiState.update { state ->
        val nextUrls = if (running != state.agentStepRunning && state.selectedTabId != null) {
            state.knownUrlsByTabId - state.selectedTabId
        } else {
            state.knownUrlsByTabId
        }
        state.copy(agentStepRunning = running, knownUrlsByTabId = nextUrls)
    }

    /** Resuming on the computer ends the stop this phone asked for, too. */
    fun setEmergencyStopped(stopped: Boolean?) = _uiState.update {
        val resumed = it.emergencyStopped == true && stopped == false
        it.copy(emergencyStopped = stopped, desktopStopped = it.desktopStopped && !resumed, browserStopped = it.browserStopped && !resumed)
    }

    private fun onTabClosed(tabId: String) {
        closedTabIds += tabId
        val snap = _uiState.value
        if (snap.hasControlLease && (snap.control.tabId ?: snap.selectedTabId) == tabId) {
            invalidateControlEpoch(releasePendingOpened = true)
            activeLeaseToken = null
            controlQueue.clearUnresolved(targetOf(snap.control), tabId)
            _uiState.update { it.copy(control = it.control.copy(controller = RemoteBrowserController.NONE, canOperate = false)) }
        }
        if (snap.tabs.any { it.tabId == tabId }) onTabs(snap.tabs.filterNot { it.tabId == tabId }, snap.ownersReady)
        _uiState.update { it.copy(knownUrlsByTabId = it.knownUrlsByTabId - tabId) }
        if (_uiState.value.selectedTabId == tabId) {
            _uiState.update { it.copy(frame = null, streamUnavailableReason = "windowGone") }
        }
    }

    fun setLiveAccess(access: RemoteBrowserLiveAccess) {
        val snap = _uiState.value
        val losingControl = snap.liveAccess == RemoteBrowserLiveAccess.CONTROL && access != RemoteBrowserLiveAccess.CONTROL
        if (losingControl) invalidateControlEpoch(releasePendingOpened = true)
        val release = losingControl && snap.hasControlLease
        withLiveStoreSession { liveViewStore.setAccessMode(storeSessionId, toRustAccess(access)) }
        _uiState.update { state ->
            when {
                access == RemoteBrowserLiveAccess.OFF -> state.copy(liveAccess = access, frame = null, streamUnavailableReason = null)
                state.liveAccess == RemoteBrowserLiveAccess.OFF -> state.copy(liveAccess = access, streamUnavailableReason = null)
                else -> state.copy(liveAccess = access)
            }
        }
        if (release) startRelease(snap.control)
    }

    fun setCapabilities(phoneMayOperate: Boolean, hostAdvertisesControl: Boolean, hostAdvertisesStop: Boolean) {
        val snap = _uiState.value
        val revoking = (!phoneMayOperate || !hostAdvertisesControl) && (snap.phoneMayOperate && snap.hostAdvertisesControl)
        if (revoking) invalidateControlEpoch(releasePendingOpened = true)
        val revoke = snap.hasControlLease && (!phoneMayOperate || !hostAdvertisesControl)
        _uiState.update {
            it.copy(
                phoneMayOperate = phoneMayOperate,
                hostAdvertisesControl = hostAdvertisesControl,
                hostAdvertisesStop = hostAdvertisesStop,
            )
        }
        if (revoke) startRelease(snap.control)
    }

    fun setRemoteMachineName(name: String?) = _uiState.update { it.copy(remoteMachineName = name) }

    internal fun setHandingBack(isHandingBack: Boolean) = _uiState.update { it.copy(isHandingBack = isHandingBack) }

    fun takeControl() {
        val snap = _uiState.value
        if (!snap.canTakeControl) return
        val control = snap.control
        val target = targetOf(control)
        val tabId = snap.selectedTabId ?: control.tabId
        val epoch = controlEpoch
        _uiState.update { it.copy(takeInFlight = true, errorMessage = null) }
        controlQueue.enqueue(target, releaseScope) {
            if (epoch != controlEpoch) return@enqueue
            if (controlQueue.hasUnresolved(target)) {
                val reconciled = controlQueue.reconcileInLockedSlot(target, overrideClient = client)
                if (reconciled is RemoteBrowserReconcileOutcome.Failed) {
                    controlQueue.ensureRetryScheduled(target, releaseScope)
                    if (epoch == controlEpoch) {
                        _uiState.update {
                            it.copy(
                                takeInFlight = false,
                                errorMessage = userMessage(reconciled.error, R.string.w11f_remote_could_not_release_control),
                            )
                        }
                    }
                    return@enqueue
                }
                if (epoch != controlEpoch) return@enqueue
            }
            // Taken before the call: a viewer that claims the tab while this request is in flight holds a newer
            // token, so a stale grant released below never releases that viewer's lease.
            val requestToken = controlQueue.allocateToken()
            try {
                val result = client.takeControl(control.threadId, control.surface, tabId)
                val resolvedTabId = result.tabId ?: tabId
                if (epoch != controlEpoch) {
                    if (result.controller == RemoteBrowserController.YOU) {
                        controlQueue.releaseInLockedSlot(
                            target, resolvedTabId, requestToken, client, releaseScope,
                            isDisconnected = { disconnected },
                        )
                    }
                } else {
                    if (result.controller == RemoteBrowserController.YOU && result.canOperate) {
                        activeLeaseToken = controlQueue.claimOwnership(target, resolvedTabId)
                    } else {
                        activeLeaseToken = null
                        controlQueue.clearUnresolved(target, resolvedTabId)
                    }
                    _uiState.update { it.copy(control = result, takeInFlight = false, browserStopped = false) }
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                if (epoch == controlEpoch) {
                    _uiState.update {
                        it.copy(
                            takeInFlight = false,
                            errorMessage = userMessage(error, R.string.w11f_remote_could_not_take_control),
                        )
                    }
                }
            }
        }
    }

    fun releaseControl() {
        invalidateControlEpoch(releasePendingOpened = true)
        startRelease(_uiState.value.control)
    }

    fun onDisconnected() {
        disconnected = true
        pendingOpenedControl = null
        activeLeaseToken = null
        pendingReleaseTabs.clear()
        releaseGeneration++
        invalidateControlEpoch(releasePendingOpened = false)
        if (!viewOnly) controlQueue.clearAll(targetOf(_uiState.value.control))
        _uiState.update {
            it.copy(
                control = it.control.copy(controller = RemoteBrowserController.NONE, canOperate = false),
                frame = null,
                streamUnavailableReason = "disconnected",
                pendingReleaseCount = 0,
            )
        }
    }

    fun tap(layoutWidth: Double, layoutHeight: Double, x: Double, y: Double): List<RemoteBrowserInput> {
        val snap = _uiState.value
        val frame = snap.frame
        if (!snap.canInteract || frame == null) return emptyList()
        val viewport = resolveRemoteBrowserViewport(snap.control, frame) ?: return emptyList()
        val (mediaWidth, mediaHeight) = mediaSize(frame)
        val normalized = mapRemoteBrowserTouch(layoutWidth, layoutHeight, mediaWidth, mediaHeight, x, y) ?: return emptyList()
        val point = toViewportPoint(normalized, viewport.first, viewport.second) ?: return emptyList()
        val events = remoteBrowserTapEvents(point)
        invalidateKnownUrl(snap.selectedTabId)
        dispatch(events)
        return events
    }

    /**
     * Browser pan-to-wheel. Null on desktop, without a lease, without a frame, or until the
     * finger has moved 8 px from the gesture start. Deltas use the previous point, not the start.
     */
    fun scroll(
        layoutWidth: Double,
        layoutHeight: Double,
        startX: Double,
        startY: Double,
        previousX: Double,
        previousY: Double,
        currentX: Double,
        currentY: Double,
    ): RemoteBrowserInput.Wheel? {
        val snap = _uiState.value
        val frame = snap.frame
        if (snap.control.surface != RemoteBrowserSurface.BROWSER || !snap.canInteract || frame == null) return null
        val viewport = resolveRemoteBrowserViewport(snap.control, frame) ?: return null
        if (!startX.isFinite() || !startY.isFinite() || !currentX.isFinite() || !currentY.isFinite()) return null
        if (hypot(currentX - startX, currentY - startY) < REMOTE_BROWSER_TAP_SLOP_PX) return null
        val (mediaWidth, mediaHeight) = mediaSize(frame)
        val fitted = containFit(layoutWidth, layoutHeight, mediaWidth, mediaHeight) ?: return null
        if (fitted.width <= 0.0 || !fitted.width.isFinite()) return null
        val normalized = mapRemoteBrowserTouch(layoutWidth, layoutHeight, mediaWidth, mediaHeight, currentX, currentY) ?: return null
        val point = toViewportPoint(normalized, viewport.first, viewport.second) ?: return null
        val (deltaX, deltaY) = panToWheelDelta(previousX, previousY, currentX, currentY, fitted, viewport.first)
        val wheel = RemoteBrowserInput.Wheel(point.x, point.y, deltaX, deltaY)
        dispatch(listOf(wheel))
        return wheel
    }

    fun goBack() {
        invalidateKnownUrl(_uiState.value.selectedTabId)
        dispatchCommand(RemoteBrowserInput.HistoryBack)
    }

    fun goForward() {
        invalidateKnownUrl(_uiState.value.selectedTabId)
        dispatchCommand(RemoteBrowserInput.HistoryForward)
    }

    fun reload() = dispatchCommand(RemoteBrowserInput.Reload)

    private fun invalidateKnownUrl(tabId: String?) {
        if (tabId == null) return
        _uiState.update { state ->
            if (tabId in state.knownUrlsByTabId) state.copy(knownUrlsByTabId = state.knownUrlsByTabId - tabId) else state
        }
    }

    private fun recordKnownUrl(tabId: String?, url: String) {
        if (tabId.isNullOrBlank()) return
        _uiState.update { it.copy(knownUrlsByTabId = it.knownUrlsByTabId + (tabId to url)) }
    }

    fun updateAddress(text: String) {
        _uiState.update { it.copy(addressText = text, addressError = null) }
    }

    fun submitAddress() {
        val snap = _uiState.value
        if (!snap.canInteract || snap.addressOpening || snap.addressText.trim().isEmpty()) return
        when (val parsed = parseRemoteBrowserAddress(snap.addressText)) {
            is RemoteBrowserAddressResult.Rejected -> _uiState.update { it.copy(addressError = parsed.error.message) }
            is RemoteBrowserAddressResult.Ok -> {
                val tabId = snap.selectedTabId ?: snap.control.tabId
                _uiState.update { it.copy(addressOpening = true, addressError = null, addressText = parsed.url) }
                open(tabId, navigatedUrl = parsed.url) { client.openAddress(snap.control.threadId, tabId, parsed.url) }
            }
        }
    }

    fun requestNewTab() {
        if (_uiState.value.canOpenPage) _uiState.update { it.copy(askingForNewTab = true, pageAddress = "", pageError = null, errorMessage = null) }
    }

    fun dismissNewTab() = _uiState.update { it.copy(askingForNewTab = false, pageAddress = "", pageError = null) }

    fun updatePageAddress(text: String) = _uiState.update { it.copy(pageAddress = text, pageError = null, errorMessage = null) }

    /** Opens the typed address in a new tab. The host needs no control for that; the person takes it on the new page. */
    fun openPage() {
        val snap = _uiState.value
        if (!snap.canSubmitPage) return
        when (val parsed = parseRemoteBrowserAddress(snap.pageAddress)) {
            is RemoteBrowserAddressResult.Rejected -> _uiState.update { it.copy(pageError = parsed.error.message) }
            is RemoteBrowserAddressResult.Ok -> {
                _uiState.update { it.copy(addressOpening = true, pageError = null, errorMessage = null) }
                open(tabId = null, onOpened = ::dismissNewTab, navigatedUrl = parsed.url) { client.openNewTab(snap.control.threadId, parsed.url) }
            }
        }
    }

    private fun open(tabId: String?, onOpened: () -> Unit = {}, navigatedUrl: String? = null, request: suspend () -> RemoteBrowserOpenResult) {
        val epoch = controlEpoch
        // See takeControl: the token predates any claim made while the open is in flight (RN
        // useGoat2LiveView.ts:523-537 drops stale navigations).
        val requestToken = controlQueue.allocateToken()
        releaseScope.launch {
            try {
                val result = request()
                if (epoch != controlEpoch) {
                    if (result.control.controller == RemoteBrowserController.YOU) {
                        enqueueUnownedRelease(
                            result.control.copy(tabId = result.control.tabId ?: result.openedTabId ?: tabId),
                            requestToken,
                        )
                    }
                    return@launch
                }
                onOpened()
                applyOpenResult(result, requestToken)
                navigatedUrl?.let { recordKnownUrl(result.openedTabId ?: result.control.tabId ?: tabId, it) }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                if (epoch == controlEpoch) {
                    _uiState.update {
                        it.copy(
                            addressOpening = false,
                            errorMessage = userMessage(error, R.string.w11f_remote_could_not_open_address),
                        )
                    }
                }
            }
        }
    }

    fun updateTextDraft(text: String) {
        _uiState.update { it.copy(textDraft = text) }
    }

    fun sendTextDraft() {
        val snap = _uiState.value
        if (!snap.canInteract || snap.textDraft.isEmpty()) return
        type(snap, key = null)
    }

    /** Presses a key on the page. Text that still waits in the field was typed before it, so it goes first. */
    fun pressKey(key: RemoteBrowserKey) {
        val snap = _uiState.value
        if (snap.canInteract) type(snap, key)
    }

    private fun type(snap: RemoteBrowserUiState, key: RemoteBrowserKey?) {
        val text = snap.textDraft
        val control = snap.control
        _uiState.update { it.copy(textDraft = "") }
        viewModelScope.launch {
            var unsent = text
            try {
                typing.withLock {
                    if (text.isNotEmpty()) client.sendInput(control.threadId, control.surface, control.tabId, control.generation, RemoteBrowserInput.Text(text))
                    unsent = ""
                    if (key != null) client.pressKey(control.threadId, control.surface, control.tabId, control.generation, key)
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                val message = error.message?.trim().orEmpty()
                _uiState.update {
                    it.copy(
                        textDraft = unsent + it.textDraft,
                        errorMessage = if (message.isNotEmpty()) Wave11FText.Raw(message) else it.errorMessage,
                    )
                }
            }
        }
    }

    fun emergencyStop() {
        val snap = _uiState.value
        if (!snap.canStop || snap.stopInFlight) return
        val control = snap.control
        val surface = control.surface
        val reason = if (surface == RemoteBrowserSurface.DESKTOP) "Emergency stop requested from mobile live view" else "Browser control stop requested from mobile live view"
        invalidateControlEpoch(releasePendingOpened = true)
        _uiState.update {
            it.copy(
                stopInFlight = true,
                errorMessage = null,
                control = it.control.copy(controller = RemoteBrowserController.NONE, canOperate = false),
            )
        }
        val releaseOutcome: Deferred<RemoteBrowserReleaseOutcome>? = if (snap.hasControlLease) startRelease(control) else null
        viewModelScope.launch {
            var stopError: Throwable? = null
            try {
                client.emergencyStop(control.threadId, surface, reason)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                stopError = error
            }
            _uiState.update { state ->
                val idle = state.copy(stopInFlight = false)
                when {
                    stopError != null -> idle.copy(
                        errorMessage = Wave11FText.Res(
                            if (surface == RemoteBrowserSurface.DESKTOP) {
                                R.string.w11f_remote_could_not_stop_computer_use
                            } else {
                                R.string.w11f_remote_could_not_stop_browser_control
                            },
                        ),
                    )
                    surface == RemoteBrowserSurface.DESKTOP ->
                        idle.copy(desktopStopped = true, frame = null, stopAckAtMs = nowMs(), errorMessage = null)
                    else -> idle.copy(browserStopped = true, errorMessage = null)
                }
            }
            if (stopError == null && releaseOutcome != null) {
                val outcome = runCatching { releaseOutcome.await() }.onFailure { if (it is CancellationException) throw it }.getOrNull()
                if (outcome is RemoteBrowserReleaseOutcome.FailedRetrying) {
                    _uiState.update { state ->
                        val stopped = if (surface == RemoteBrowserSurface.DESKTOP) state.desktopStopped else state.browserStopped
                        if (stopped) {
                            state.copy(errorMessage = Wave11FText.Res(R.string.w11f_remote_stopped_control_may_be_held))
                        } else {
                            state
                        }
                    }
                }
            }
        }
    }

    private fun applyOpenResult(result: RemoteBrowserOpenResult, requestToken: Long) {
        val openedTabId = result.openedTabId
        if (openedTabId != null) {
            requestedTabId = openedTabId
            val snap = _uiState.value
            val resolved = selectRemoteBrowserTabs(snap.tabs, snap.ownersReady, openedTabId).selectedTabId
            if (resolved != snap.selectedTabId) {
                val previousPending = pendingOpenedControl
                pendingOpenedControl = null
                if (previousPending != null && previousPending.controller == RemoteBrowserController.YOU && previousPending.tabId != resolved) {
                    enqueueUnownedRelease(previousPending, pendingOpenedToken)
                }
                invalidateControlEpoch(releasePendingOpened = false)
                if (snap.hasControlLease && snap.control.tabId != resolved) startRelease(snap.control)
                _uiState.update { it.copy(selectedTabId = resolved, frame = null, streamUnavailableReason = null) }
            }
        }
        val activeTabId = _uiState.value.selectedTabId
        val controlTabId = result.control.tabId ?: activeTabId
        if (openedTabId != null && openedTabId != activeTabId) {
            if (result.control.tabId == openedTabId) {
                val previousPending = pendingOpenedControl
                if (previousPending != null && previousPending.controller == RemoteBrowserController.YOU && previousPending.tabId != openedTabId) {
                    enqueueUnownedRelease(previousPending, pendingOpenedToken)
                }
                pendingOpenedControl = result.control
                pendingOpenedToken = requestToken
            } else if (controlTabId == activeTabId) {
                onControlState(result.control)
            }
        } else if (controlTabId == activeTabId) {
            onControlState(result.control)
        }
        _uiState.update { it.copy(addressOpening = false, addressError = null) }
    }

    private fun invalidateControlEpoch(releasePendingOpened: Boolean) {
        controlEpoch++
        if (releasePendingOpened) {
            val pending = pendingOpenedControl
            pendingOpenedControl = null
            if (pending != null && pending.controller == RemoteBrowserController.YOU && !disconnected) {
                enqueueUnownedRelease(pending, pendingOpenedToken)
            }
        }
        _uiState.update { state ->
            if (state.takeInFlight || state.addressOpening) state.copy(takeInFlight = false, addressOpening = false) else state
        }
    }

    private fun dispatchCommand(input: RemoteBrowserInput) {
        if (_uiState.value.canInteract) dispatch(listOf(input))
    }

    private fun dispatch(inputs: List<RemoteBrowserInput>) {
        if (inputs.isEmpty()) return
        val control = _uiState.value.control
        viewModelScope.launch {
            try {
                for (input in inputs) client.sendInput(control.threadId, control.surface, control.tabId, control.generation, input)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (error: Exception) {
                error.message?.trim()?.takeIf { it.isNotEmpty() }?.let { msg ->
                    _uiState.update { it.copy(errorMessage = Wave11FText.Raw(msg)) }
                }
            }
        }
    }

    private fun startRelease(control: RemoteBrowserControlState): Deferred<RemoteBrowserReleaseOutcome> {
        val generation = releaseGeneration
        val token = activeLeaseToken ?: controlQueue.allocateToken()
        activeLeaseToken = null
        val tabKey = control.tabId.orEmpty()
        pendingReleaseTabs[tabKey] = (pendingReleaseTabs[tabKey] ?: 0) + 1
        _uiState.update { state ->
            val current = if (state.control == control) {
                state.control.copy(controller = RemoteBrowserController.NONE, canOperate = false)
            } else {
                state.control
            }
            state.copy(control = current, pendingReleaseCount = state.pendingReleaseCount + 1)
        }
        var settled = false
        val onSettled = {
            if (!settled) {
                settled = true
                if (generation == releaseGeneration) {
                    val remaining = (pendingReleaseTabs[tabKey] ?: 1) - 1
                    if (remaining <= 0) pendingReleaseTabs.remove(tabKey) else pendingReleaseTabs[tabKey] = remaining
                    _uiState.update { it.copy(pendingReleaseCount = (it.pendingReleaseCount - 1).coerceAtLeast(0)) }
                }
            }
        }
        return controlQueue.enqueueRelease(
            targetOf(control), control.tabId, token, client, releaseScope,
            isDisconnected = { disconnected }, onSettled = onSettled,
        )
    }

    /** [token] must be the one taken when the request that granted [control] began, never a fresh one. */
    private fun enqueueUnownedRelease(control: RemoteBrowserControlState, token: Long) {
        controlQueue.enqueueRelease(
            targetOf(control), control.tabId, token, client, releaseScope,
            isDisconnected = { disconnected },
        )
    }

    private fun targetOf(control: RemoteBrowserControlState) = RemoteBrowserControlTarget(control.threadId, control.surface)

    private fun mediaSize(frame: RemoteBrowserFrame.Image): Pair<Double?, Double?> =
        frame.width.toDouble().takeIf { frame.width > 0 } to frame.height.toDouble().takeIf { frame.height > 0 }

    private fun userMessage(error: Throwable, @StringRes fallback: Int): Wave11FText {
        if (error is LiveViewProblemException) return error.text
        if (error is RemoteBrowserSessionClosedException) return Wave11FText.Res(R.string.b26_live_unreachable)
        val message = error.message?.trim().orEmpty()
        return if (message.isNotEmpty()) Wave11FText.Raw(message) else Wave11FText.Res(fallback)
    }
}
