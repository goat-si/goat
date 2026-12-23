package si.goat.mobile.features.liveview.devicepreview

import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.features.liveview.RustLiveViewAccessMode
import si.goat.mobile.features.liveview.RustLiveViewFrameTelemetryInput
import si.goat.mobile.features.liveview.RustLiveViewSessionStatus
import si.goat.mobile.features.liveview.RustLiveViewStoreAdapter
import si.goat.mobile.features.liveview.RustLiveViewTargetKind
import si.goat.mobile.features.liveview.overlay.Wave11FText

/**
 * Device preview state. Frame bytes are compared with contentEquals because a JPEG is not a data-class value.
 */
class DevicePreviewUiState(
    val previews: List<DevicePreview> = emptyList(),
    val selectedKey: DevicePreviewKey? = null,
    val streamGeneration: Long = 0,
    val reloadAttempt: Long = 0,
    val liveAccess: DeviceLiveAccess = DeviceLiveAccess.CONTROL,
    val isFocused: Boolean = true,
    val isForeground: Boolean = true,
    val frame: ByteArray? = null,
    val frameWidth: Int = 0,
    val frameHeight: Int = 0,
    val inputConnected: Boolean = false,
    val orientation: DeviceOrientation = DeviceOrientation.PORTRAIT,
    val consecutiveErrors: Int = 0,
    val errorMessage: Wave11FText? = null,
    val errorIsActionNotice: Boolean = false,
    val loadError: String? = null,
    val shuttingDown: Boolean = false,
    /** False once the computer said that a phone cannot take a device out of a thread. */
    val canRemoveFromThread: Boolean = true,
    val removing: Boolean = false,
    val controlsVisible: Boolean = true,
    val screenWidth: Int = 0,
    val screenHeight: Int = 0,
    val hostState: DevicePreviewHostState = DevicePreviewHostState(),
    val showToolVersionsDialog: Boolean = false,
) {
    val selected: DevicePreview?
        get() = selectDevicePreview(previews, selectedKey)

    val blockReason: Wave11FText?
        get() = if (liveAccess == DeviceLiveAccess.OFF) deviceLiveAccessMessage(DeviceLiveAccess.OFF) else null

    val isStreamMounted: Boolean
        get() = selected != null && isFocused && isForeground && blockReason == null

    val isViewOnly: Boolean
        get() = liveAccess == DeviceLiveAccess.VIEW

    val canControl: Boolean
        get() = isStreamMounted && inputConnected && !isViewOnly

    /** RN DevicePreviewRouteScreen.tsx:220 (`disabled: !preview || shuttingDown`). */
    val canReloadStream: Boolean
        get() = selected != null && !shuttingDown

    /** RN DevicePreviewRouteScreen.tsx:168-172: failed hosts when `supportsHostRetry` is true. */
    val failedHostsToRetry: List<DeviceHostSummary>
        get() = if (!hostState.supportsHostRetry) {
            emptyList()
        } else {
            hostState.hosts.filter { host ->
                hostState.hostStatuses[host.id]?.status == DeviceHostStatus.FAILED
            }
        }

    /** RN DevicePreviewRouteScreen.tsx:181 (`state.data?.supportsToolInspection`). */
    val canCheckDeviceToolVersions: Boolean
        get() = hostState.supportsToolInspection

    /** RN DevicePreviewRouteScreen.tsx:198-214: inspection report for the selected device's host. */
    val toolVersionsReport: DeviceToolVersionsReport
        get() = buildDeviceToolVersionsReport(hostState, selected?.hostId)

    fun copy(
        previews: List<DevicePreview> = this.previews,
        selectedKey: DevicePreviewKey? = this.selectedKey,
        streamGeneration: Long = this.streamGeneration,
        reloadAttempt: Long = this.reloadAttempt,
        liveAccess: DeviceLiveAccess = this.liveAccess,
        isFocused: Boolean = this.isFocused,
        isForeground: Boolean = this.isForeground,
        frame: ByteArray? = this.frame,
        frameWidth: Int = this.frameWidth,
        frameHeight: Int = this.frameHeight,
        inputConnected: Boolean = this.inputConnected,
        orientation: DeviceOrientation = this.orientation,
        consecutiveErrors: Int = this.consecutiveErrors,
        errorMessage: Wave11FText? = this.errorMessage,
        errorIsActionNotice: Boolean = this.errorIsActionNotice,
        loadError: String? = this.loadError,
        shuttingDown: Boolean = this.shuttingDown,
        canRemoveFromThread: Boolean = this.canRemoveFromThread,
        removing: Boolean = this.removing,
        controlsVisible: Boolean = this.controlsVisible,
        screenWidth: Int = this.screenWidth,
        screenHeight: Int = this.screenHeight,
        hostState: DevicePreviewHostState = this.hostState,
        showToolVersionsDialog: Boolean = this.showToolVersionsDialog,
    ): DevicePreviewUiState = DevicePreviewUiState(
        previews = previews,
        selectedKey = selectedKey,
        streamGeneration = streamGeneration,
        reloadAttempt = reloadAttempt,
        liveAccess = liveAccess,
        isFocused = isFocused,
        isForeground = isForeground,
        frame = frame,
        frameWidth = frameWidth,
        frameHeight = frameHeight,
        inputConnected = inputConnected,
        orientation = orientation,
        consecutiveErrors = consecutiveErrors,
        errorMessage = errorMessage,
        errorIsActionNotice = errorIsActionNotice,
        loadError = loadError,
        shuttingDown = shuttingDown,
        canRemoveFromThread = canRemoveFromThread,
        removing = removing,
        controlsVisible = controlsVisible,
        screenWidth = screenWidth,
        screenHeight = screenHeight,
        hostState = hostState,
        showToolVersionsDialog = showToolVersionsDialog,
    )

    /** Drop the cached frame whenever the stream is not allowed to stay on screen. */
    fun failClosed(): DevicePreviewUiState {
        if (isStreamMounted) return this
        if (frame == null && frameWidth == 0 && frameHeight == 0 && !inputConnected) return this
        return copy(frame = null, frameWidth = 0, frameHeight = 0, inputConnected = false, controlsVisible = true)
    }

    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is DevicePreviewUiState) return false
        return previews == other.previews &&
            selectedKey == other.selectedKey &&
            streamGeneration == other.streamGeneration &&
            reloadAttempt == other.reloadAttempt &&
            liveAccess == other.liveAccess &&
            isFocused == other.isFocused &&
            isForeground == other.isForeground &&
            framesEqual(frame, other.frame) &&
            frameWidth == other.frameWidth &&
            frameHeight == other.frameHeight &&
            inputConnected == other.inputConnected &&
            orientation == other.orientation &&
            consecutiveErrors == other.consecutiveErrors &&
            errorMessage == other.errorMessage &&
            errorIsActionNotice == other.errorIsActionNotice &&
            loadError == other.loadError &&
            shuttingDown == other.shuttingDown &&
            canRemoveFromThread == other.canRemoveFromThread &&
            removing == other.removing &&
            controlsVisible == other.controlsVisible &&
            screenWidth == other.screenWidth &&
            screenHeight == other.screenHeight &&
            hostState == other.hostState &&
            showToolVersionsDialog == other.showToolVersionsDialog
    }

    override fun hashCode(): Int {
        var result = previews.hashCode()
        result = 31 * result + (selectedKey?.hashCode() ?: 0)
        result = 31 * result + streamGeneration.hashCode()
        result = 31 * result + reloadAttempt.hashCode()
        result = 31 * result + liveAccess.hashCode()
        result = 31 * result + isFocused.hashCode()
        result = 31 * result + isForeground.hashCode()
        result = 31 * result + (frame?.contentHashCode() ?: 0)
        result = 31 * result + frameWidth
        result = 31 * result + frameHeight
        result = 31 * result + inputConnected.hashCode()
        result = 31 * result + orientation.hashCode()
        result = 31 * result + consecutiveErrors
        result = 31 * result + (errorMessage?.hashCode() ?: 0)
        result = 31 * result + errorIsActionNotice.hashCode()
        result = 31 * result + (loadError?.hashCode() ?: 0)
        result = 31 * result + shuttingDown.hashCode()
        result = 31 * result + canRemoveFromThread.hashCode()
        result = 31 * result + removing.hashCode()
        result = 31 * result + controlsVisible.hashCode()
        result = 31 * result + screenWidth
        result = 31 * result + screenHeight
        result = 31 * result + hostState.hashCode()
        result = 31 * result + showToolVersionsDialog.hashCode()
        return result
    }

    private companion object {
        fun framesEqual(left: ByteArray?, right: ByteArray?): Boolean = when {
            left == null && right == null -> true
            left == null || right == null -> false
            else -> left.contentEquals(right)
        }
    }
}

class DevicePreviewViewModel(
    private val client: DevicePreviewClient,
    private val threadId: String,
    initialDeviceKey: String? = null,
    private val liveViewStore: RustLiveViewStoreAdapter = RustLiveViewStoreAdapter.create(),
) : ViewModel() {
    private val _uiState = MutableStateFlow(
        DevicePreviewUiState(selectedKey = DevicePreviewKey.parse(initialDeviceKey)),
    )
    val uiState: StateFlow<DevicePreviewUiState> = _uiState.asStateFlow()
    private var frameSeq = 0L

    private fun toRustAccess(access: DeviceLiveAccess): RustLiveViewAccessMode = when (access) {
        DeviceLiveAccess.OFF -> RustLiveViewAccessMode.OFF
        DeviceLiveAccess.VIEW -> RustLiveViewAccessMode.VIEW_ONLY
        DeviceLiveAccess.CONTROL -> RustLiveViewAccessMode.CONTROL
    }

    private fun syncStoreSession(key: DevicePreviewKey?, access: DeviceLiveAccess) {
        val sid = key?.toString() ?: return
        if (liveViewStore.session(sid) == null) {
            liveViewStore.openSession(sid, RustLiveViewTargetKind.PHONE_DEVICE, key.deviceId, toRustAccess(access))
        } else {
            liveViewStore.setAccessMode(sid, toRustAccess(access))
        }
    }

    fun setLoadError(message: String?) {
        _uiState.update { it.copy(loadError = message?.trim()?.ifEmpty { null }) }
    }

    fun setHostState(hostState: DevicePreviewHostState) {
        _uiState.update { it.copy(hostState = hostState) }
    }

    fun setDevices(all: List<DevicePreview>) {
        _uiState.update { state ->
            val previews = threadDevicePreviews(all, threadId)
            val resolved = selectDevicePreview(previews, state.selectedKey)
            val changed = resolved?.key != state.selected?.key
            val next = state.copy(previews = previews, selectedKey = resolved?.key, loadError = null)
            if (changed) {
                next.copy(
                    streamGeneration = state.streamGeneration + 1,
                    frame = null,
                    frameWidth = 0,
                    frameHeight = 0,
                    inputConnected = false,
                    errorMessage = null,
                    errorIsActionNotice = false,
                    controlsVisible = true,
                ).failClosed()
            } else {
                next.failClosed()
            }
        }
    }

    fun selectDevice(key: DevicePreviewKey) {
        var previousKeyToRelease: DevicePreviewKey? = null
        _uiState.update { state ->
            if (state.previews.none { it.key == key } || state.selectedKey == key) return@update state
            if (state.selected?.capabilities?.usesHubStream == true) {
                previousKeyToRelease = state.selectedKey
            }
            state.copy(
                selectedKey = key,
                streamGeneration = state.streamGeneration + 1,
                frame = null,
                frameWidth = 0,
                frameHeight = 0,
                inputConnected = false,
                errorMessage = null,
                errorIsActionNotice = false,
                controlsVisible = true,
            ).failClosed()
        }
        previousKeyToRelease?.let { cancelTouch(it) }
    }

    fun setLiveAccess(access: DeviceLiveAccess) {
        _uiState.update { it.copy(liveAccess = access, streamGeneration = it.streamGeneration + if ((it.liveAccess == DeviceLiveAccess.OFF) != (access == DeviceLiveAccess.OFF)) 1 else 0).failClosed() }
        syncStoreSession(_uiState.value.selectedKey, access)
    }

    fun setFocused(focused: Boolean) {
        _uiState.update { it.copy(isFocused = focused, streamGeneration = it.streamGeneration + if (it.isFocused != focused) 1 else 0).failClosed() }
    }

    fun setForeground(foreground: Boolean) {
        _uiState.update { it.copy(isForeground = foreground, streamGeneration = it.streamGeneration + if (it.isForeground != foreground) 1 else 0).failClosed() }
    }

    fun onFrame(bytes: ByteArray, width: Int, height: Int) = onFrame(_uiState.value.selectedKey, _uiState.value.streamGeneration, bytes, width, height)

    fun onFrame(key: DevicePreviewKey?, generation: Long, bytes: ByteArray, width: Int, height: Int) {
        var acceptedAccess: DeviceLiveAccess? = null
        _uiState.update { state ->
            if (!state.isStreamMounted || key != state.selectedKey || generation != state.streamGeneration) {
                acceptedAccess = null
                return@update state
            }
            acceptedAccess = state.liveAccess
            state.copy(
                frame = bytes.copyOf(),
                frameWidth = width,
                frameHeight = height,
                inputConnected = true,
                consecutiveErrors = 0,
                // Clear transient stream errors on healthy frame, but keep action/input notices
                // visible until a subsequent input succeeds, device changes, or stream reloads.
                errorMessage = if (state.errorIsActionNotice) state.errorMessage else null,
            )
        }
        val access = acceptedAccess ?: return
        syncStoreSession(key, access)
        key?.toString()?.let { sid ->
            liveViewStore.setSessionStatus(sid, RustLiveViewSessionStatus.STREAMING)
            liveViewStore.ingestFrameTelemetry(
                sid,
                RustLiveViewFrameTelemetryInput(width, height, width, height, ++frameSeq, System.currentTimeMillis(), false),
            )
        }
    }

    fun onStreamError(message: String) = onStreamError(_uiState.value.selectedKey, _uiState.value.streamGeneration, message)

    fun onStreamError(key: DevicePreviewKey?, generation: Long, message: String) = onStreamError(key, generation, Wave11FText.Raw(message))

    fun onStreamError(key: DevicePreviewKey?, generation: Long, message: Wave11FText) {
        _uiState.update { state ->
            if (!state.isStreamMounted || key != state.selectedKey || generation != state.streamGeneration) return@update state
            state.copy(
                inputConnected = false,
                controlsVisible = true,
                consecutiveErrors = state.consecutiveErrors + 1,
                errorMessage = message,
                errorIsActionNotice = false,
            )
        }
    }

    fun onActionNotice(message: String) {
        val clean = message.trim()
        if (clean.isNotEmpty()) onActionNotice(Wave11FText.Raw(clean))
    }

    fun onActionNotice(message: Wave11FText) = _uiState.update { it.copy(errorMessage = message, errorIsActionNotice = true) }

    fun clearActionNotice() {
        _uiState.update { state ->
            if (!state.errorIsActionNotice && state.errorMessage == null) state
            else state.copy(errorMessage = null, errorIsActionNotice = false)
        }
    }

    fun onOrientation(orientation: DeviceOrientation) {
        _uiState.update { it.copy(orientation = orientation) }
    }

    fun onScreenSize(width: Int, height: Int) {
        _uiState.update { it.copy(screenWidth = width, screenHeight = height) }
    }

    fun touch(
        phase: DeviceTouchPhase,
        originX: Double,
        originY: Double,
        frameWidth: Double,
        frameHeight: Double,
        clientX: Double,
        clientY: Double,
    ): DeviceInput? {
        val state = _uiState.value
        val selected = state.selected ?: return null
        if (!selected.capabilities.usesHubStream || !state.canControl) return null
        val normalized = normalizeDeviceFramePoint(
            originX,
            originY,
            frameWidth,
            frameHeight,
            clientX,
            clientY,
        ) ?: return null
        val point = if (selected.kind == DevicePreviewKind.IOS_SIMULATOR) {
            val portraitFramebuffer = state.screenWidth > 0 &&
                state.screenHeight > 0 &&
                state.screenWidth <= state.screenHeight
            remapIosTouch(normalized, state.orientation, portraitFramebuffer)
        } else {
            normalized
        }
        val input = DeviceInput.Touch(phase, point.x, point.y)
        dispatch(selected.key, input)
        return input
    }

    fun tapPhysical(layoutWidth: Double, layoutHeight: Double, x: Double, y: Double): DeviceInput? {
        val state = _uiState.value
        val selected = state.selected ?: return null
        if (selected.kind != DevicePreviewKind.IOS_PHYSICAL || !state.canControl) return null
        val imageWidth = state.frameWidth.takeIf { it > 0 }?.toDouble()
        val imageHeight = state.frameHeight.takeIf { it > 0 }?.toDouble()
        val point = mapPhysicalIosTap(layoutWidth, layoutHeight, imageWidth, imageHeight, x, y) ?: return null
        val input = DeviceInput.Tap(point.x, point.y)
        dispatch(selected.key, input)
        return input
    }

    fun pressButton(button: DeviceHardwareButton): DeviceInput? {
        val state = _uiState.value
        val selected = state.selected ?: return null
        if (!state.canControl) return null
        val input = deviceHardwareInput(selected.kind, button) ?: return null
        dispatch(selected.key, input)
        return input
    }

    fun pressKey(domKey: String, isDown: Boolean = true): Boolean {
        val state = _uiState.value
        val selected = state.selected ?: return false
        if (!selected.capabilities.usesHubStream || !state.canControl) return false
        val normalized = DevicePreviewLiveInput.normalizeRelayKey(domKey) ?: return false
        viewModelScope.launch {
            try {
                client.sendKey(selected.key, normalized, isDown)
            } catch (error: CancellationException) {
                throw error
            } catch (error: Exception) {
                reportActionError(error)
            }
        }
        return true
    }

    fun sendText(text: String): Boolean {
        val state = _uiState.value
        val selected = state.selected ?: return false
        if (!selected.capabilities.usesHubStream || !state.canControl || text.isEmpty()) return false
        viewModelScope.launch {
            try {
                client.sendText(selected.key, text)
            } catch (error: CancellationException) {
                throw error
            } catch (error: Exception) {
                reportActionError(error)
            }
        }
        return true
    }

    fun cancelTouch(key: DevicePreviewKey? = _uiState.value.selectedKey) {
        val targetKey = key ?: return
        val targetDevice = _uiState.value.previews.firstOrNull { it.key == targetKey }
            ?: _uiState.value.selected?.takeIf { it.key == targetKey }
        if (targetDevice != null && !targetDevice.capabilities.usesHubStream) return
        viewModelScope.launch {
            try {
                client.releaseHid(targetKey)
            } catch (error: CancellationException) {
                throw error
            } catch (_: Exception) {
                // Best-effort HID release on pointer cancel.
            }
        }
    }

    fun shutdown() {
        val state = _uiState.value
        val selected = state.selected ?: return
        if (!selected.capabilities.canShutdown || state.isViewOnly || state.blockReason != null || state.shuttingDown) {
            return
        }
        val key = selected.key
        _uiState.update { it.copy(shuttingDown = true) }
        viewModelScope.launch {
            try {
                client.shutdown(key)
            } catch (error: CancellationException) {
                throw error
            } catch (_: Exception) {
                _uiState.update {
                    it.copy(
                        errorMessage = Wave11FText.Res(R.string.w11f_device_could_not_shut_down),
                        errorIsActionNotice = true,
                    )
                }
            } finally {
                _uiState.update { it.copy(shuttingDown = false) }
            }
        }
    }

    /** Takes the device out of this thread. It keeps running, and other threads keep it. */
    fun removeFromThread() {
        val state = _uiState.value
        val key = state.selected?.key ?: return
        if (!state.canRemoveFromThread || state.isViewOnly || state.blockReason != null || state.removing) return
        _uiState.update { it.copy(removing = true) }
        viewModelScope.launch {
            try {
                if (!client.removeFromThread(key, threadId)) {
                    val notice = Wave11FText.Res(R.string.b26_device_remove_unsupported)
                    _uiState.update { it.copy(canRemoveFromThread = false, errorMessage = notice, errorIsActionNotice = true) }
                }
            } catch (error: CancellationException) {
                throw error
            } catch (_: Exception) {
                val notice = Wave11FText.Res(R.string.b26_device_remove_failed)
                _uiState.update { it.copy(errorMessage = notice, errorIsActionNotice = true) }
            } finally {
                _uiState.update { it.copy(removing = false) }
            }
        }
    }

    fun toggleControls() {
        _uiState.update { it.copy(controlsVisible = !it.controlsVisible) }
    }

    /** RN DevicePreviewRouteScreen.tsx:216-225: reset input connection and remount the stream. */
    fun reloadStream() {
        _uiState.update { state ->
            if (!state.canReloadStream) return@update state
            state.copy(
                streamGeneration = state.streamGeneration + 1,
                reloadAttempt = state.reloadAttempt + 1,
                frame = null,
                frameWidth = 0,
                frameHeight = 0,
                inputConnected = false,
                consecutiveErrors = 0,
                errorMessage = null,
                errorIsActionNotice = false,
                controlsVisible = true,
            ).failClosed()
        }
    }

    /** RN DevicePreviewRouteScreen.tsx:168-180: retry a failed device host when supported. */
    fun retryHost(hostId: String) {
        val state = _uiState.value
        if (state.failedHostsToRetry.none { it.id == hostId }) return
        viewModelScope.launch {
            try {
                client.retryHost(hostId)
            } catch (error: CancellationException) {
                throw error
            } catch (error: Exception) {
                val detail = error.message?.trim()?.ifEmpty { null }
                _uiState.update {
                    it.copy(
                        errorMessage = if (detail != null) {
                            Wave11FText.Raw(detail)
                        } else {
                            Wave11FText.Res(R.string.w11f_device_could_not_send_action)
                        },
                    )
                }
            }
        }
    }

    /** RN DevicePreviewRouteScreen.tsx:181-192: inspect host device tool versions when supported. */
    fun checkDeviceToolVersions() {
        if (!_uiState.value.canCheckDeviceToolVersions) return
        viewModelScope.launch {
            try {
                client.inspectDeviceTools()
            } catch (error: CancellationException) {
                throw error
            } catch (error: Exception) {
                val detail = error.message?.trim()?.ifEmpty { null }
                _uiState.update {
                    it.copy(
                        errorMessage = if (detail != null) {
                            Wave11FText.Raw(detail)
                        } else {
                            Wave11FText.Res(R.string.w11f_device_could_not_send_action)
                        },
                    )
                }
            }
        }
    }

    /** RN DevicePreviewRouteScreen.tsx:193-215: open the Device tool versions inspection dialog. */
    fun openToolVersions() {
        _uiState.update { it.copy(showToolVersionsDialog = true) }
    }

    fun dismissToolVersions() {
        _uiState.update { it.copy(showToolVersionsDialog = false) }
    }

    private fun reportActionError(error: Exception) {
        val detail = error.message?.trim()?.ifEmpty { null }
        _uiState.update {
            it.copy(
                errorMessage = if (detail != null) {
                    Wave11FText.Raw(detail)
                } else {
                    Wave11FText.Res(R.string.w11f_device_could_not_send_action)
                },
                errorIsActionNotice = true,
            )
        }
    }

    private fun dispatch(key: DevicePreviewKey, input: DeviceInput) {
        viewModelScope.launch {
            try {
                client.sendInput(key, input)
            } catch (error: CancellationException) {
                throw error
            } catch (error: Exception) {
                reportActionError(error)
            }
        }
    }
}
