package si.goat.mobile.features.wave11f

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.HostScopedThreadId
import si.goat.mobile.core.LiveViewHostRpc
import java.net.URLEncoder
import java.util.Collections
import java.util.UUID
import si.goat.mobile.features.conversationfind.HistoryHitSource
import si.goat.mobile.features.conversationfind.HistorySearchClient
import si.goat.mobile.features.conversationfind.HistorySearchHit
import si.goat.mobile.features.conversationfind.HistorySearchRequest
import si.goat.mobile.features.conversationfind.HistorySearchResult
import si.goat.mobile.features.devicepreview.DeviceHardwareButton
import si.goat.mobile.features.devicepreview.DeviceHostStatus
import si.goat.mobile.features.devicepreview.DeviceHostStatusEntry
import si.goat.mobile.features.devicepreview.DeviceHostSummary
import si.goat.mobile.features.devicepreview.DeviceInput
import si.goat.mobile.features.devicepreview.DevicePlatform
import si.goat.mobile.features.devicepreview.DevicePreview
import si.goat.mobile.features.devicepreview.DevicePreviewClient
import si.goat.mobile.features.devicepreview.DevicePreviewHostState
import si.goat.mobile.features.devicepreview.DevicePreviewKey
import si.goat.mobile.features.devicepreview.DevicePreviewSource
import si.goat.mobile.features.devicepreview.DevicePreviewViewModel
import si.goat.mobile.features.devicepreview.DeviceToolVersion
import si.goat.mobile.features.devicepreview.DeviceToolVersions
import si.goat.mobile.features.devicepreview.DeviceTouchPhase
import si.goat.mobile.features.devicepreview.PHYSICAL_IOS_POLL_INTERVAL_MS
import si.goat.mobile.features.devicepreview.physicalIosRetryDelayMs
import kotlin.math.roundToInt
import si.goat.mobile.features.remotebrowser.AutomationFeedEntry
import si.goat.mobile.features.remotebrowser.ComputerUseStopClient
import si.goat.mobile.features.remotebrowser.RemoteBrowserClient
import si.goat.mobile.features.remotebrowser.RemoteBrowserControlState
import si.goat.mobile.features.remotebrowser.RemoteBrowserController
import si.goat.mobile.features.remotebrowser.RemoteBrowserCursor
import si.goat.mobile.features.remotebrowser.RemoteBrowserFrame
import si.goat.mobile.features.remotebrowser.RemoteBrowserInput
import si.goat.mobile.features.remotebrowser.RemoteBrowserOpenResult
import si.goat.mobile.features.remotebrowser.RemoteBrowserSource
import si.goat.mobile.features.remotebrowser.RemoteBrowserSurface
import si.goat.mobile.features.remotebrowser.RemoteBrowserViewModel
import si.goat.mobile.features.remotebrowser.normalizeRemoteBrowserController
import si.goat.mobile.features.voiceinput.VoiceTranscriber
import java.util.concurrent.ConcurrentHashMap

/**
 * Live [Wave11FServices] backed by [GoatCoreClient] so `LiveGoatCoreClient` and
 * `CutoverGatedGoatCoreClient` expose `ThreadBrowserPreview`, `ThreadDevicePreview`,
 * `HistorySearchClient`, and `ComputerUseStopClient` instead of falling back to
 * [Wave11FServices.None].
 */
internal fun liveWave11FServices(coreClient: GoatCoreClient): Wave11FServices {
    val browserSource = LiveRemoteBrowserSource(coreClient)
    val deviceSource = LiveDevicePreviewSource(coreClient)
    val threadServices = LiveWave11FThreadServices(coreClient)
    return Wave11FServices(
        remoteBrowserSource = browserSource,
        devicePreviewSource = deviceSource,
        thread = threadServices,
    )
}

private class LiveRemoteBrowserSource(
    private val coreClient: GoatCoreClient,
) : RemoteBrowserSource {
    private val liveRpc: LiveViewHostRpc? get() = coreClient as? LiveViewHostRpc

    override val client: RemoteBrowserClient = object : RemoteBrowserClient {
        override suspend fun takeControl(
            threadId: String,
            surface: RemoteBrowserSurface,
            tabId: String?,
        ): RemoteBrowserControlState {
            val parsed = HostScopedThreadId.parse(threadId)
            val params = JSONObject().apply {
                put("threadId", parsed.threadId)
                put("surface", surface.name.lowercase())
                tabId?.takeIf { it.isNotBlank() }?.let { put("tabId", it) }
            }
            val res = liveRpc?.performLiveViewRpc(
                parsed.environmentId.ifBlank { null },
                "live_view_take_control",
                params,
                "crq-${UUID.randomUUID()}",
            ) ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
            if (res is CoreValueResult.Failure) error(res.message)
            return RemoteBrowserControlState(
                threadId = threadId,
                surface = surface,
                tabId = tabId,
                controller = RemoteBrowserController.YOU,
                canOperate = true,
            )
        }

        override suspend fun releaseControl(threadId: String, surface: RemoteBrowserSurface, tabId: String?) {
            val parsed = HostScopedThreadId.parse(threadId)
            val params = JSONObject().apply {
                put("threadId", parsed.threadId)
                put("surface", surface.name.lowercase())
                tabId?.takeIf { it.isNotBlank() }?.let { put("tabId", it) }
            }
            val res = liveRpc?.performLiveViewRpc(
                parsed.environmentId.ifBlank { null },
                "live_view_release_control",
                params,
                "crq-${UUID.randomUUID()}",
            ) ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
            if (res is CoreValueResult.Failure) error(res.message)
        }

        override suspend fun sendInput(
            threadId: String,
            surface: RemoteBrowserSurface,
            tabId: String?,
            generation: Long,
            input: RemoteBrowserInput,
        ) {
            val parsed = HostScopedThreadId.parse(threadId)
            val event = encodeLiveViewInputEvent(input)
            val params = JSONObject().apply {
                put("threadId", parsed.threadId)
                put("surface", surface.name.lowercase())
                put("event", event)
                tabId?.takeIf { it.isNotBlank() }?.let { put("tabId", it) }
            }
            val res = liveRpc?.performLiveViewRpc(
                parsed.environmentId.ifBlank { null },
                "live_view_input",
                params,
                "crq-${UUID.randomUUID()}",
            ) ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
            if (res is CoreValueResult.Failure) error(res.message)
        }

        override suspend fun openAddress(
            threadId: String,
            tabId: String?,
            url: String,
        ): RemoteBrowserOpenResult {
            val parsed = HostScopedThreadId.parse(threadId)
            val params = JSONObject().apply {
                put("threadId", parsed.threadId)
                put("url", url)
                tabId?.takeIf { it.isNotBlank() }?.let { put("tabId", it) }
            }
            val res = liveRpc?.performLiveViewRpc(
                parsed.environmentId.ifBlank { null },
                "live_view_navigate",
                params,
                "crq-${UUID.randomUUID()}",
            ) ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
            if (res is CoreValueResult.Failure) error(res.message)
            return RemoteBrowserOpenResult(
                control = RemoteBrowserControlState(threadId = threadId, surface = RemoteBrowserSurface.BROWSER, tabId = tabId),
                openedTabId = tabId,
            )
        }

        override suspend fun emergencyStop(threadId: String, surface: RemoteBrowserSurface, reason: String) {
            coreClient.stopThreadRun(threadId)
        }
    }

    override fun connect(threadId: String, viewModel: RemoteBrowserViewModel): AutoCloseable {
        val parsed = HostScopedThreadId.parse(threadId)
        val envId = parsed.environmentId.ifBlank { null }
        val surfaceName = viewModel.uiState.value.control.surface.name.lowercase()
        val scopeId = "preview:$surfaceName:${parsed.compositeId}"
        // Never include reserved wire key "subId" in subscribe params; Rust HostRpcClientHandle
        // assigns and returns the canonical subscriptionId on NativeRpcOutboundFrame.
        val assignedSubId = liveRpc?.subscribeLiveViewTopicWithId(
            scopeId = scopeId,
            environmentId = envId,
            topic = "subscribe_preview_frames",
            params = JSONObject()
                .put("threadId", parsed.threadId)
                .put("surface", surfaceName),
        )
        val frameListener = assignedSubId?.let { subId ->
            liveRpc?.registerPreviewFrameListener(subId) { root ->
                val event = root.optJSONObject("event") ?: root
                when (event.optString("type", "").lowercase()) {
                    "frame" -> {
                        val b64 = event.optString("data", "").trim()
                        val bytes = decodeBase64Strict(b64) ?: return@registerPreviewFrameListener
                        val width = event.optInt("width", 0)
                        val height = event.optInt("height", 0)
                        val viewportWidth = if (event.has("viewportWidth") && !event.isNull("viewportWidth")) {
                            event.optInt("viewportWidth", 0).takeIf { it > 0 }
                        } else {
                            null
                        }
                        val viewportHeight = if (event.has("viewportHeight") && !event.isNull("viewportHeight")) {
                            event.optInt("viewportHeight", 0).takeIf { it > 0 }
                        } else {
                            null
                        }
                        val capturedAt = if (event.has("capturedAt") && !event.isNull("capturedAt")) {
                            event.optLong("capturedAt", -1L).takeIf { it >= 0L }
                        } else {
                            null
                        }
                        val cursorObj = event.optJSONObject("cursor")
                        val cursor = cursorObj?.let { c ->
                            // Rust PreviewFrameCursor nests coordinates under `point: { fx, fy }`
                            // (crates/goat2-contracts/src/preview_frames.rs:69-74).
                            val pt = c.optJSONObject("point") ?: c
                            val fx = pt.optDouble("fx", Double.NaN)
                            val fy = pt.optDouble("fy", Double.NaN)
                            if (fx.isFinite() && fy.isFinite()) {
                                RemoteBrowserCursor(
                                    fx = fx,
                                    fy = fy,
                                    phase = c.optString("phase", "").ifBlank { null },
                                )
                            } else {
                                null
                            }
                        }
                        viewModel.onFrame(
                            RemoteBrowserFrame.Image(
                                seq = event.optLong("seq", 0L),
                                width = width,
                                height = height,
                                viewportWidth = viewportWidth,
                                viewportHeight = viewportHeight,
                                mime = event.optString("mime", "image/jpeg").ifBlank { "image/jpeg" },
                                bytes = bytes,
                                capturedAtMs = capturedAt,
                                cursor = cursor,
                            ),
                        )
                    }
                    "unavailable" -> {
                        val reason = event.optString("reason", "unavailable").ifBlank { "unavailable" }
                        if (reason == "disconnected") {
                            viewModel.onDisconnected()
                        } else {
                            viewModel.onFrame(RemoteBrowserFrame.Unavailable(reason))
                        }
                    }
                }
            }
        }
        val controlListener = liveRpc?.registerLiveViewControlListener(parsed.threadId) { controlObj ->
            val current = viewModel.uiState.value.control
            val controller = normalizeRemoteBrowserController(controlObj.optString("controller", ""))
            val canOperate = controlObj.optBoolean("canOperate", controller == RemoteBrowserController.YOU)
            val tabId = controlObj.optString("tabId", "").ifBlank { current.tabId }
            val viewportWidth = if (controlObj.has("viewportWidth") && !controlObj.isNull("viewportWidth")) {
                controlObj.optInt("viewportWidth", 0).takeIf { it > 0 }
            } else {
                current.viewportWidth
            }
            val viewportHeight = if (controlObj.has("viewportHeight") && !controlObj.isNull("viewportHeight")) {
                controlObj.optInt("viewportHeight", 0).takeIf { it > 0 }
            } else {
                current.viewportHeight
            }
            viewModel.onControlState(
                current.copy(
                    tabId = tabId,
                    controller = controller,
                    canOperate = canOperate,
                    generation = controlObj.optLong("generation", current.generation),
                    viewportWidth = viewportWidth,
                    viewportHeight = viewportHeight,
                ),
            )
        }
        if (assignedSubId == null) {
            viewModel.onFrame(RemoteBrowserFrame.Unavailable("disconnected"))
        }
        return AutoCloseable {
            frameListener?.close()
            controlListener?.close()
            if (assignedSubId != null) {
                liveRpc?.unsubscribeLiveViewTopic(envId, assignedSubId)
            }
        }
    }
}

private fun encodeLiveViewInputEvent(input: RemoteBrowserInput): JSONObject = when (input) {
    is RemoteBrowserInput.Mouse -> JSONObject()
        .put("type", "mouse")
        .put("action", input.action.name.lowercase())
        .put("x", input.x.coerceIn(0, 16384))
        .put("y", input.y.coerceIn(0, 16384))
        .put("button", input.button.name.lowercase())
        .put("buttons", input.buttons.coerceIn(0, 7))
        .put("clickCount", input.clickCount.coerceIn(0, 10))
        .put("modifiers", input.modifiers.coerceIn(0, 15))
    is RemoteBrowserInput.Wheel -> JSONObject()
        .put("type", "wheel")
        .put("x", input.x.coerceIn(0, 16384))
        .put("y", input.y.coerceIn(0, 16384))
        .put("deltaX", input.deltaX.roundToInt().coerceIn(-32768, 32768))
        .put("deltaY", input.deltaY.roundToInt().coerceIn(-32768, 32768))
        .put("modifiers", 0)
    is RemoteBrowserInput.Text -> JSONObject()
        .put("type", "text")
        .put("text", input.text)
    RemoteBrowserInput.HistoryBack -> JSONObject()
        .put("type", "history")
        .put("direction", "back")
    RemoteBrowserInput.HistoryForward -> JSONObject()
        .put("type", "history")
        .put("direction", "forward")
    RemoteBrowserInput.Reload -> JSONObject()
        .put("type", "reload")
        .put("ignoreCache", false)
}

private fun encodePhysicalIosActCommand(input: DeviceInput): JSONObject? = when (input) {
    is DeviceInput.Tap -> JSONObject()
        .put("type", "tap")
        .put("x", input.x.coerceIn(0.0, 1.0))
        .put("y", input.y.coerceIn(0.0, 1.0))
    is DeviceInput.Touch -> when (input.phase) {
        DeviceTouchPhase.END -> null
        DeviceTouchPhase.BEGIN, DeviceTouchPhase.MOVE -> JSONObject()
            .put("type", "tap")
            .put("x", input.x.coerceIn(0.0, 1.0))
            .put("y", input.y.coerceIn(0.0, 1.0))
    }
    is DeviceInput.Swipe -> JSONObject()
        .put("type", "swipe")
        .put("x1", input.x1.coerceIn(0.0, 1.0))
        .put("y1", input.y1.coerceIn(0.0, 1.0))
        .put("x2", input.x2.coerceIn(0.0, 1.0))
        .put("y2", input.y2.coerceIn(0.0, 1.0))
        .put("durationMs", input.durationMs.coerceIn(1L, 5_000L))
    is DeviceInput.Button -> when (input.button) {
        DeviceHardwareButton.HOME -> JSONObject().put("type", "button").put("name", "home")
        DeviceHardwareButton.APP_SWITCHER -> JSONObject()
            .put("type", "swipe")
            .put("x1", 0.5)
            .put("y1", 0.98)
            .put("x2", 0.5)
            .put("y2", 0.55)
            .put("durationMs", 450)
        DeviceHardwareButton.BACK -> JSONObject().put("type", "button").put("name", "back")
        DeviceHardwareButton.ROTATE -> null
    }
}

private fun urlEncodeSegment(value: String): String =
    URLEncoder.encode(value, "UTF-8").replace("+", "%20")

/** Natural image size from PNG IHDR or JPEG SOF markers (mirrors RN parsePhysicalIosImageDimensions & iOS imageDimensions). */
internal fun parsePreviewImageDimensions(bytes: ByteArray): Pair<Int, Int>? {
    fun u16(offset: Int): Int =
        if (offset + 1 < bytes.size) ((bytes[offset].toInt() and 0xFF) shl 8) or (bytes[offset + 1].toInt() and 0xFF) else 0
    fun u32(offset: Int): Int = (u16(offset) shl 16) or u16(offset + 2)

    if (bytes.size >= 24 &&
        (bytes[0].toInt() and 0xFF) == 0x89 &&
        bytes[1].toInt() == 0x50 &&
        bytes[2].toInt() == 0x4E &&
        bytes[3].toInt() == 0x47 &&
        bytes[12].toInt() == 0x49 &&
        bytes[13].toInt() == 0x48 &&
        bytes[14].toInt() == 0x44 &&
        bytes[15].toInt() == 0x52
    ) {
        val w = u32(16)
        val h = u32(20)
        return if (w > 0 && h > 0) w to h else null
    }
    if (bytes.size < 4 || (bytes[0].toInt() and 0xFF) != 0xFF || (bytes[1].toInt() and 0xFF) != 0xD8) return null
    var offset = 2
    while (offset + 4 <= bytes.size) {
        if ((bytes[offset].toInt() and 0xFF) != 0xFF) {
            offset += 1
            continue
        }
        val marker = bytes[offset + 1].toInt() and 0xFF
        if (marker == 0xD9 || marker == 0xDA) break
        if (marker == 0x00 || marker == 0x01 || marker in 0xD0..0xD8) {
            offset += 2
            continue
        }
        val length = u16(offset + 2)
        if (length < 2 || offset + 2 + length > bytes.size) break
        val isSof = marker in 0xC0..0xC3 || marker in 0xC5..0xC7 || marker in 0xC9..0xCB || marker in 0xCD..0xCF
        if (isSof) {
            if (length < 7 || offset + 9 > bytes.size) break
            val h = u16(offset + 5)
            val w = u16(offset + 7)
            return if (w > 0 && h > 0) w to h else null
        }
        offset += 2 + length
    }
    return null
}

private val DEVICE_ORIENTATION_CYCLE = listOf(
    "portrait",
    "landscape_left",
    "portrait_upside_down",
    "landscape_right",
)

private class LiveDevicePreviewSource(
    private val coreClient: GoatCoreClient,
) : DevicePreviewSource {
    private val liveRpc: LiveViewHostRpc? get() = coreClient as? LiveViewHostRpc
    private val _devices = MutableStateFlow<List<DevicePreview>?>(emptyList())
    private val _loadError = MutableStateFlow<String?>(null)
    private val _hostState = MutableStateFlow(DevicePreviewHostState())
    private val activeViewModels = Collections.newSetFromMap(ConcurrentHashMap<DevicePreviewViewModel, Boolean>())
    private val environmentByDeviceKey = ConcurrentHashMap<DevicePreviewKey, String>()
    private val orientationByDeviceKey = ConcurrentHashMap<DevicePreviewKey, String>()

    @Volatile
    private var lastConnectedEnvironmentId: String? = null

    override val devices: StateFlow<List<DevicePreview>?> = _devices.asStateFlow()
    override val loadError: StateFlow<String?> = _loadError.asStateFlow()
    override val hostState: StateFlow<DevicePreviewHostState> = _hostState.asStateFlow()

    private fun dispatcher() = liveRpc?.liveViewDispatcher ?: Dispatchers.IO

    private fun resolveEnvironmentIdFor(key: DevicePreviewKey): String? =
        environmentByDeviceKey[key] ?: lastConnectedEnvironmentId

    override val client: DevicePreviewClient = object : DevicePreviewClient {
        override suspend fun sendInput(key: DevicePreviewKey, input: DeviceInput) {
            val selected = _devices.value.orEmpty().firstOrNull { it.key == key }
            val envId = resolveEnvironmentIdFor(key)
            val (path, body) = when {
                selected?.physical == true && selected.platform == DevicePlatform.IOS -> {
                    val cmd = encodePhysicalIosActCommand(input) ?: return
                    "/api/device/physical-ios/${urlEncodeSegment(key.deviceId)}/act" to
                        JSONObject().put("command", cmd).toString()
                }
                input is DeviceInput.Button && input.button == DeviceHardwareButton.ROTATE -> {
                    val current = orientationByDeviceKey[key] ?: DEVICE_ORIENTATION_CYCLE[0]
                    val nextIdx = (DEVICE_ORIENTATION_CYCLE.indexOf(current) + 1) % DEVICE_ORIENTATION_CYCLE.size
                    val nextOrientation = DEVICE_ORIENTATION_CYCLE[nextIdx]
                    orientationByDeviceKey[key] = nextOrientation
                    // Canonical Rust DeviceActionInput::SetOrientation (crates/goat2-host-device/src/device/types.rs:514-519).
                    "/api/device/action" to JSONObject()
                        .put("type", "setOrientation")
                        .put("hostId", key.hostId)
                        .put("deviceId", key.deviceId)
                        .put("value", nextOrientation)
                        .toString()
                }
                else -> {
                    throw UnsupportedOperationException(
                        "Interactive touch and button input for simulators and emulators requires a live device-hub stream.",
                    )
                }
            }
            val res = liveRpc?.performDeviceHttpPost(envId, path, body)
                ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
            if (res is CoreValueResult.Failure) error(res.message)
        }

        override suspend fun shutdown(key: DevicePreviewKey) {
            val selected = _devices.value.orEmpty().firstOrNull { it.key == key }
            val envId = resolveEnvironmentIdFor(key)
            val body = JSONObject().apply {
                put("hostId", key.hostId)
                put("deviceId", key.deviceId)
                selected?.platform?.let { put("platform", it.name.lowercase()) }
            }.toString()
            val res = liveRpc?.performDeviceHttpPost(envId, "/api/device/shutdown", body)
                ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
            if (res is CoreValueResult.Failure) error(res.message)
        }

        override suspend fun retryHost(hostId: String) {
            val envId = lastConnectedEnvironmentId
            val body = JSONObject().apply {
                hostId.takeIf { it.isNotBlank() }?.let { put("retryHostId", it) }
            }.toString()
            val res = liveRpc?.performDeviceHttpPost(envId, "/api/device/list", body)
                ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
            when (res) {
                is CoreValueResult.Failure -> error(res.message)
                is CoreValueResult.Success -> applyStateResponse(res.value, fallbackThreadId = null, environmentId = envId)
            }
        }

        override suspend fun inspectDeviceTools() {
            val envId = lastConnectedEnvironmentId
            val body = JSONObject().put("inspectOnly", true).toString()
            val res = liveRpc?.performDeviceHttpPost(envId, "/api/device/list", body)
                ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
            when (res) {
                is CoreValueResult.Failure -> error(res.message)
                is CoreValueResult.Success -> applyStateResponse(res.value, fallbackThreadId = null, environmentId = envId)
            }
        }
    }

    override fun retryLoad() {
        _loadError.value = null
        val envId = lastConnectedEnvironmentId
        val scope = CoroutineScope(SupervisorJob() + dispatcher())
        scope.launch {
            try {
                refreshDevices(fallbackThreadId = null, environmentId = envId)
            } finally {
                scope.cancel()
            }
        }
    }

    override fun connect(threadId: String, viewModel: DevicePreviewViewModel): AutoCloseable {
        val parsed = HostScopedThreadId.parse(threadId)
        val envId = parsed.environmentId.ifBlank { null }
        if (envId != null) {
            lastConnectedEnvironmentId = envId
        }
        activeViewModels.add(viewModel)
        val connScope = CoroutineScope(SupervisorJob() + dispatcher())
        val pollJob: Job = connScope.launch {
            val tunnelAvailable = refreshDevices(fallbackThreadId = threadId, environmentId = envId)
            if (!tunnelAvailable) {
                // Mirror RN packages/client-runtime/src/goat2/deviceMethods.ts:378-396:
                // when the paired host's phone tunnel does not expose /api/device/* yet,
                // surface the unavailable status cleanly instead of spinning screenshot polls.
                return@launch
            }
            while (isActive) {
                val snap = viewModel.uiState.value
                val selected = snap.selected
                if (snap.isStreamMounted && selected != null) {
                    val gen = snap.streamGeneration
                    val path = screenshotPathFor(selected)
                    val targetEnvId = resolveEnvironmentIdFor(selected.key) ?: envId
                    val res = liveRpc?.fetchDeviceHttpBytes(targetEnvId, path)
                        ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
                    val nextDelayMs = when (res) {
                        is CoreValueResult.Failure -> {
                            viewModel.onStreamError(selected.key, gen, res.message)
                            physicalIosRetryDelayMs(viewModel.uiState.value.consecutiveErrors)
                        }
                        is CoreValueResult.Success -> {
                            val bytes = res.value.first
                            if (bytes.isEmpty()) {
                                viewModel.onStreamError(selected.key, gen, "No device preview frame available.")
                                physicalIosRetryDelayMs(viewModel.uiState.value.consecutiveErrors)
                            } else {
                                val dims = parsePreviewImageDimensions(bytes)
                                viewModel.onFrame(selected.key, gen, bytes, dims?.first ?: 0, dims?.second ?: 0)
                                PHYSICAL_IOS_POLL_INTERVAL_MS
                            }
                        }
                    }
                    delay(nextDelayMs)
                } else {
                    delay(PHYSICAL_IOS_POLL_INTERVAL_MS)
                }
            }
        }
        return AutoCloseable {
            activeViewModels.remove(viewModel)
            pollJob.cancel()
            connScope.cancel()
        }
    }

    private fun screenshotPathFor(device: DevicePreview): String {
        val encodedId = urlEncodeSegment(device.deviceId)
        if (device.physical && device.platform == DevicePlatform.IOS) {
            return "/api/device/physical-ios/$encodedId/screenshot"
        }
        val vendor = if (device.platform == DevicePlatform.ANDROID) "serve-emu" else "serve-sim"
        val hostQuery = device.hostId.takeIf { it.isNotBlank() }?.let { "&hostId=${urlEncodeSegment(it)}" }.orEmpty()
        return "/api/device-hub/vendor/$vendor/api/screenshot?device=$encodedId$hostQuery"
    }

    private suspend fun refreshDevices(fallbackThreadId: String?, environmentId: String?): Boolean {
        val res = liveRpc?.performDeviceHttpGet(environmentId, "/api/device/state")
            ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
        return when (res) {
            is CoreValueResult.Failure -> {
                if (res.isUnavailable) {
                    val emptyHostState = DevicePreviewHostState()
                    _devices.value = emptyList()
                    _hostState.value = emptyHostState
                    _loadError.value = res.message
                    for (vm in activeViewModels) {
                        vm.setHostState(emptyHostState)
                        vm.setDevices(emptyList())
                        vm.setLoadError(res.message)
                    }
                    false
                } else {
                    _loadError.value = res.message
                    for (vm in activeViewModels) vm.setLoadError(res.message)
                    true
                }
            }
            is CoreValueResult.Success -> {
                applyStateResponse(res.value, fallbackThreadId, environmentId)
                true
            }
        }
    }

    private fun applyStateResponse(rawJson: String, fallbackThreadId: String?, environmentId: String?) {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return
        val payload = root.optJSONObject("deviceSettings") ?: root
        val parsedDevices = parseDevicePreviews(payload, fallbackThreadId)
        val parsedHostState = parseDevicePreviewHostState(payload)
        if (!environmentId.isNullOrBlank()) {
            for (d in parsedDevices) {
                environmentByDeviceKey[d.key] = environmentId
            }
        }
        _loadError.value = null
        _devices.value = parsedDevices
        _hostState.value = parsedHostState
        for (vm in activeViewModels) {
            vm.setHostState(parsedHostState)
            vm.setDevices(parsedDevices)
        }
    }

    private fun parseDevicePreviews(payload: JSONObject, fallbackThreadId: String?): List<DevicePreview> {
        val devicesArr = payload.optJSONArray("devices")
        val sessionsArr = payload.optJSONArray("sessions")
        val hostsArr = payload.optJSONArray("hosts")
        val hostLabelById = LinkedHashMap<String, String>()
        if (hostsArr != null) {
            for (i in 0 until hostsArr.length()) {
                val h = hostsArr.optJSONObject(i) ?: continue
                val id = h.optString("id", "").trim()
                val label = h.optString("label", h.optString("name", "")).trim()
                if (id.isNotEmpty() && label.isNotEmpty()) hostLabelById[id] = label
            }
        }
        // Index device summaries by (hostId, deviceId) so sessions join cleanly like RN threadDevicePreviews.ts.
        val deviceRecordByKey = LinkedHashMap<Pair<String, String>, JSONObject>()
        if (devicesArr != null) {
            for (i in 0 until devicesArr.length()) {
                val d = devicesArr.optJSONObject(i) ?: continue
                val devId = d.optString("deviceId", d.optString("id", "")).trim()
                if (devId.isEmpty()) continue
                val hId = d.optString("hostId", d.optString("environmentId", "local")).trim().ifEmpty { "local" }
                deviceRecordByKey[hId to devId] = d
            }
        }
        val sourceArr = when {
            sessionsArr != null && sessionsArr.length() > 0 -> sessionsArr
            devicesArr != null -> devicesArr
            else -> payload.optJSONArray("previews")
        } ?: return emptyList()
        return buildList(sourceArr.length()) {
            for (i in 0 until sourceArr.length()) {
                val obj = sourceArr.optJSONObject(i) ?: continue
                val deviceId = obj.optString("deviceId", obj.optString("id", "")).trim()
                if (deviceId.isEmpty()) continue
                val hostId = obj.optString("hostId", obj.optString("environmentId", "local")).trim().ifEmpty { "local" }
                val record = deviceRecordByKey[hostId to deviceId]
                val rawThread = obj.optString("threadId", "").trim()
                val threadId = rawThread.ifEmpty { fallbackThreadId.orEmpty() }
                val platformStr = obj.optString("platform", record?.optString("platform", "ios") ?: "ios").trim().lowercase()
                val platform = if (platformStr == "android") DevicePlatform.ANDROID else DevicePlatform.IOS
                val physical = record?.optBoolean("physical", record.optBoolean("isPhysical", false))
                    ?: obj.optBoolean("physical", obj.optBoolean("isPhysical", false))
                val name = obj.optString("name", record?.optString("name", "") ?: "").trim().ifEmpty { null }
                val version = obj.optString("version", record?.optString("version", record.optString("osVersion", "")) ?: "").trim().ifEmpty { null }
                val hostLabel = obj.optString("hostLabel", hostLabelById[hostId].orEmpty()).trim().ifEmpty { null }
                add(
                    DevicePreview(
                        hostId = hostId,
                        deviceId = deviceId,
                        threadId = threadId,
                        platform = platform,
                        physical = physical,
                        name = name,
                        version = version,
                        hostLabel = hostLabel,
                        hasDeviceRecord = record != null || obj.optBoolean("hasDeviceRecord", true),
                    ),
                )
            }
        }
    }

    private fun parseDevicePreviewHostState(payload: JSONObject): DevicePreviewHostState {
        val hostsArr = payload.optJSONArray("hosts") ?: JSONArray()
        val hosts = buildList(hostsArr.length()) {
            for (i in 0 until hostsArr.length()) {
                val h = hostsArr.optJSONObject(i) ?: continue
                val id = h.optString("id", "").trim()
                if (id.isEmpty()) continue
                val label = h.optString("label", h.optString("name", id)).trim().ifEmpty { id }
                val toolsObj = h.optJSONObject("tools")
                val tools = toolsObj?.let { t ->
                    val hub = parseToolVersion(t.optJSONObject("hub"))
                    val agent = parseToolVersion(t.optJSONObject("agent"))
                    DeviceToolVersions(hub = hub, agent = agent)
                }
                add(
                    DeviceHostSummary(
                        id = id,
                        label = label,
                        tools = tools,
                        toolInspectionError = h.optString("toolInspectionError", "").trim().ifEmpty { null },
                    ),
                )
            }
        }
        val statusesObj = payload.optJSONObject("hostStatuses")
        val statuses = LinkedHashMap<String, DeviceHostStatusEntry>()
        if (statusesObj != null) {
            val keys = statusesObj.keys()
            while (keys.hasNext()) {
                val k = keys.next()
                val entry = statusesObj.optJSONObject(k) ?: continue
                val status = when (entry.optString("status", "").trim().lowercase()) {
                    "disabled" -> DeviceHostStatus.DISABLED
                    "installing" -> DeviceHostStatus.INSTALLING
                    "starting" -> DeviceHostStatus.STARTING
                    "ready" -> DeviceHostStatus.READY
                    "failed" -> DeviceHostStatus.FAILED
                    else -> DeviceHostStatus.IDLE
                }
                statuses[k] = DeviceHostStatusEntry(
                    status = status,
                    detail = entry.optString("detail", "").trim().ifEmpty { null },
                )
            }
        }
        return DevicePreviewHostState(
            supportsHostRetry = payload.optBoolean("supportsHostRetry", false),
            supportsToolInspection = payload.optBoolean("supportsToolInspection", false),
            hosts = hosts,
            hostStatuses = statuses,
        )
    }

    private fun parseToolVersion(obj: JSONObject?): DeviceToolVersion {
        if (obj == null) return DeviceToolVersion(requiredVersion = "")
        val installedArr = obj.optJSONArray("installedVersions") ?: JSONArray()
        val installed = buildList(installedArr.length()) {
            for (i in 0 until installedArr.length()) {
                installedArr.optString(i, "").trim().takeIf { it.isNotEmpty() }?.let(::add)
            }
        }
        return DeviceToolVersion(
            requiredVersion = obj.optString("requiredVersion", "").trim(),
            installedVersions = installed,
            runningVersion = obj.optString("runningVersion", "").trim().ifEmpty { null },
        )
    }
}

private val BASE64_DECODE_TABLE: IntArray = IntArray(128) { -1 }.apply {
    for (c in 'A'..'Z') this[c.code] = c.code - 'A'.code
    for (c in 'a'..'z') this[c.code] = c.code - 'a'.code + 26
    for (c in '0'..'9') this[c.code] = c.code - '0'.code + 52
    this['+'.code] = 62
    this['-'.code] = 62
    this['/'.code] = 63
    this['_'.code] = 63
}

/** Pure-Kotlin RFC 4648 Base64 decoder (safe on JVM unit tests & minSdk 24 without android.util.Base64 stubs). */
internal fun decodeBase64Strict(raw: String): ByteArray? {
    var hasWhitespace = false
    for (idx in 0 until raw.length) {
        if (raw[idx].isWhitespace()) {
            hasWhitespace = true
            break
        }
    }
    val clean = if (hasWhitespace) raw.filterNot { it.isWhitespace() } else raw
    if (clean.isEmpty()) return null
    var unpaddedLen = clean.length
    while (unpaddedLen > 0 && clean[unpaddedLen - 1] == '=') unpaddedLen--
    if (unpaddedLen == 0 || unpaddedLen % 4 == 1) return null
    val table = BASE64_DECODE_TABLE
    val out = ByteArray((unpaddedLen * 3) / 4)
    var outIdx = 0
    var i = 0
    while (i < unpaddedLen) {
        val c0 = clean[i].code
        val c1 = if (i + 1 < unpaddedLen) clean[i + 1].code else return null
        val v0 = if (c0 < 128) table[c0] else -1
        val v1 = if (c1 < 128) table[c1] else -1
        if (v0 < 0 || v1 < 0) return null
        val c2 = if (i + 2 < unpaddedLen) clean[i + 2].code else -1
        val c3 = if (i + 3 < unpaddedLen) clean[i + 3].code else -1
        val v2 = if (c2 >= 0) (if (c2 < 128) table[c2] else -1) else -1
        val v3 = if (c3 >= 0) (if (c3 < 128) table[c3] else -1) else -1
        if ((c2 >= 0 && v2 < 0) || (c3 >= 0 && v3 < 0)) return null
        val triple = (v0 shl 18) or (v1 shl 12) or ((if (v2 >= 0) v2 else 0) shl 6) or (if (v3 >= 0) v3 else 0)
        out[outIdx++] = ((triple ushr 16) and 0xFF).toByte()
        if (v2 >= 0 && outIdx < out.size) out[outIdx++] = ((triple ushr 8) and 0xFF).toByte()
        if (v3 >= 0 && outIdx < out.size) out[outIdx++] = (triple and 0xFF).toByte()
        i += 4
    }
    return out
}

private class LiveWave11FThreadServices(
    private val coreClient: GoatCoreClient,
) : Wave11FThreadServices {
    private val browserTabFlows = ConcurrentHashMap<String, MutableStateFlow<List<Wave11FBrowserTab>>>()
    private val automationFlows = ConcurrentHashMap<String, MutableStateFlow<List<AutomationFeedEntry>>>()
    private val boardFlows = ConcurrentHashMap<String, MutableStateFlow<Wave11FBoardBinding?>>()

    override fun browserTabs(environmentId: String, threadId: String): StateFlow<List<Wave11FBrowserTab>> =
        browserTabFlows.computeIfAbsent("$environmentId::$threadId") { MutableStateFlow(emptyList()) }.asStateFlow()

    override fun automationFeed(environmentId: String, threadId: String): StateFlow<List<AutomationFeedEntry>> =
        automationFlows.computeIfAbsent("$environmentId::$threadId") { MutableStateFlow(emptyList()) }.asStateFlow()

    override val computerUseStop: ComputerUseStopClient = ComputerUseStopClient { environmentId, _, threadId, _ ->
        val key = threadId?.takeIf { it.isNotBlank() }?.let { coreClient.threadKey(environmentId, it) }
        if (key != null) coreClient.stopThreadRun(key)
    }

    override fun board(environmentId: String, threadId: String): StateFlow<Wave11FBoardBinding?> =
        boardFlows.computeIfAbsent("$environmentId::$threadId") { MutableStateFlow(null) }.asStateFlow()

    override val historySearch: HistorySearchClient = HistorySearchClient { request: HistorySearchRequest ->
        val envs = coreClient.workspace.value.hosts.map { it.id }
        val res = coreClient.searchThreadMessages(envs, request.query)
        when (res) {
            is CoreValueResult.Failure -> HistorySearchResult(hits = emptyList(), localOnly = true)
            is CoreValueResult.Success -> {
                val rawTarget = HostScopedThreadId.parse(request.threadId).threadId
                val titles = coreClient.workspace.value.threads.associate {
                    HostScopedThreadId.parse(it.id, it.environmentId).threadId to it.title
                }
                val hits = res.value
                    .filter { match ->
                        request.scope.wireValue != "thread" ||
                            HostScopedThreadId.parse(match.threadId, match.environmentId).threadId == rawTarget
                    }
                    .map { match ->
                        val rawId = HostScopedThreadId.parse(match.threadId, match.environmentId).threadId
                        HistorySearchHit(
                            threadId = match.threadId,
                            title = titles[rawId] ?: rawId,
                            source = HistoryHitSource.fromWire(match.source),
                            snippet = match.snippet,
                            messageId = match.messageId,
                            messageCreatedAt = match.messageCreatedAt,
                        )
                    }
                HistorySearchResult(hits = hits, localOnly = false)
            }
        }
    }

    // RN Android has no local transcriber on live clients (Wave11FServices.kt contract).
    override val voiceTranscriber: VoiceTranscriber? = null
}
