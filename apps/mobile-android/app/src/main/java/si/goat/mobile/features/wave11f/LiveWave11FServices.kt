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
        val subId = "preview-browser-${UUID.randomUUID()}"
        val surfaceName = viewModel.uiState.value.control.surface.name.lowercase()
        val frameListener = liveRpc?.registerPreviewFrameListener(subId) { root ->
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
                        val fx = c.optDouble("fx", Double.NaN)
                        val fy = c.optDouble("fy", Double.NaN)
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
        val subscribed = liveRpc?.subscribeLiveViewTopic(
            scopeId = "preview:$surfaceName:${parsed.compositeId}",
            environmentId = envId,
            topic = "subscribe_preview_frames",
            params = JSONObject()
                .put("subId", subId)
                .put("threadId", parsed.threadId)
                .put("surface", surfaceName),
        ) == true
        if (!subscribed) {
            viewModel.onFrame(RemoteBrowserFrame.Unavailable("disconnected"))
        }
        return AutoCloseable {
            frameListener?.close()
            controlListener?.close()
            if (subscribed) {
                liveRpc?.unsubscribeLiveViewTopic(envId, subId)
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

private fun encodePhoneRelayInput(input: DeviceInput): JSONObject? {
    fun norm(v: Double): Int = (v.coerceIn(0.0, 1.0) * 10_000.0).roundToInt().coerceIn(0, 10_000)
    return when (input) {
        is DeviceInput.Tap -> JSONObject()
            .put("type", "tap")
            .put("x", norm(input.x))
            .put("y", norm(input.y))
        is DeviceInput.Touch -> when (input.phase) {
            DeviceTouchPhase.END -> JSONObject().put("type", "releaseHid")
            DeviceTouchPhase.BEGIN, DeviceTouchPhase.MOVE -> JSONObject()
                .put("type", "tap")
                .put("x", norm(input.x))
                .put("y", norm(input.y))
        }
        is DeviceInput.Swipe -> JSONObject()
            .put("type", "swipe")
            .put("x1", norm(input.x1))
            .put("y1", norm(input.y1))
            .put("x2", norm(input.x2))
            .put("y2", norm(input.y2))
            .put("durationMs", input.durationMs.coerceIn(1L, 5_000L))
        is DeviceInput.Button -> when (input.button) {
            DeviceHardwareButton.HOME -> JSONObject().put("type", "button").put("name", "home")
            DeviceHardwareButton.APP_SWITCHER -> JSONObject().put("type", "button").put("name", "appSwitcher")
            DeviceHardwareButton.BACK -> JSONObject().put("type", "button").put("name", "back")
            DeviceHardwareButton.ROTATE -> null
        }
    }
}

private class LiveDevicePreviewSource(
    private val coreClient: GoatCoreClient,
) : DevicePreviewSource {
    private val liveRpc: LiveViewHostRpc? get() = coreClient as? LiveViewHostRpc
    private val _devices = MutableStateFlow<List<DevicePreview>?>(emptyList())
    private val _loadError = MutableStateFlow<String?>(null)
    private val _hostState = MutableStateFlow(DevicePreviewHostState())
    private val activeViewModels = Collections.newSetFromMap(ConcurrentHashMap<DevicePreviewViewModel, Boolean>())

    override val devices: StateFlow<List<DevicePreview>?> = _devices.asStateFlow()
    override val loadError: StateFlow<String?> = _loadError.asStateFlow()
    override val hostState: StateFlow<DevicePreviewHostState> = _hostState.asStateFlow()

    private fun dispatcher() = liveRpc?.liveViewDispatcher ?: Dispatchers.IO

    override val client: DevicePreviewClient = object : DevicePreviewClient {
        override suspend fun sendInput(key: DevicePreviewKey, input: DeviceInput) {
            val relayInput = encodePhoneRelayInput(input) ?: return
            val req = JSONObject().apply {
                put("kind", "phoneInput")
                put("deviceId", key.deviceId)
                key.hostId.takeIf { it.isNotBlank() }?.let { put("hostId", it) }
                put("input", relayInput)
            }
            val res = liveRpc?.performLiveViewRpc(null, "device_settings", JSONObject().put("request", req), "crq-${UUID.randomUUID()}")
                ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
            if (res is CoreValueResult.Failure) error(res.message)
        }

        override suspend fun shutdown(key: DevicePreviewKey) {
            val req = JSONObject().apply {
                put("kind", "phoneInput")
                put("deviceId", key.deviceId)
                key.hostId.takeIf { it.isNotBlank() }?.let { put("hostId", it) }
                put("input", JSONObject().put("type", "releaseHid"))
            }
            val res = liveRpc?.performLiveViewRpc(null, "device_settings", JSONObject().put("request", req), "crq-${UUID.randomUUID()}")
                ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
            if (res is CoreValueResult.Failure) error(res.message)
        }

        override suspend fun retryHost(hostId: String) {
            val req = JSONObject().apply {
                put("kind", "list")
                hostId.takeIf { it.isNotBlank() }?.let { put("retryHostId", it) }
            }
            val res = liveRpc?.performLiveViewRpc(null, "device_settings", JSONObject().put("request", req), "crq-${UUID.randomUUID()}")
                ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
            when (res) {
                is CoreValueResult.Failure -> error(res.message)
                is CoreValueResult.Success -> applyListResponse(res.value, fallbackThreadId = null)
            }
        }

        override suspend fun inspectDeviceTools() {
            val req = JSONObject().put("kind", "list").put("inspectOnly", true)
            val res = liveRpc?.performLiveViewRpc(null, "device_settings", JSONObject().put("request", req), "crq-${UUID.randomUUID()}")
                ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
            when (res) {
                is CoreValueResult.Failure -> error(res.message)
                is CoreValueResult.Success -> applyListResponse(res.value, fallbackThreadId = null)
            }
        }
    }

    override fun retryLoad() {
        _loadError.value = null
        val scope = CoroutineScope(SupervisorJob() + dispatcher())
        scope.launch {
            try {
                refreshDevices(fallbackThreadId = null, environmentId = null)
            } finally {
                scope.cancel()
            }
        }
    }

    override fun connect(threadId: String, viewModel: DevicePreviewViewModel): AutoCloseable {
        val parsed = HostScopedThreadId.parse(threadId)
        val envId = parsed.environmentId.ifBlank { null }
        activeViewModels.add(viewModel)
        val connScope = CoroutineScope(SupervisorJob() + dispatcher())
        val pollJob: Job = connScope.launch {
            refreshDevices(fallbackThreadId = threadId, environmentId = envId)
            while (isActive) {
                val snap = viewModel.uiState.value
                val selected = snap.selected
                if (snap.isStreamMounted && selected != null) {
                    val gen = snap.streamGeneration
                    val req = JSONObject().apply {
                        put("kind", "phoneFrame")
                        put("deviceId", selected.deviceId)
                        selected.hostId.takeIf { it.isNotBlank() }?.let { put("hostId", it) }
                    }
                    val res = liveRpc?.performLiveViewRpc(
                        envId,
                        "device_settings",
                        JSONObject().put("request", req),
                        "crq-${UUID.randomUUID()}",
                    ) ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
                    val nextDelayMs = when (res) {
                        is CoreValueResult.Failure -> {
                            viewModel.onStreamError(selected.key, gen, res.message)
                            physicalIosRetryDelayMs(viewModel.uiState.value.consecutiveErrors)
                        }
                        is CoreValueResult.Success -> {
                            applyPhoneFrameResponse(viewModel, selected.key, gen, res.value)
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

    private suspend fun refreshDevices(fallbackThreadId: String?, environmentId: String?) {
        val req = JSONObject().put("kind", "list")
        val res = liveRpc?.performLiveViewRpc(
            environmentId,
            "device_settings",
            JSONObject().put("request", req),
            "crq-${UUID.randomUUID()}",
        ) ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
        when (res) {
            is CoreValueResult.Failure -> {
                _loadError.value = res.message
                for (vm in activeViewModels) vm.setLoadError(res.message)
            }
            is CoreValueResult.Success -> applyListResponse(res.value, fallbackThreadId)
        }
    }

    private fun applyListResponse(rawJson: String, fallbackThreadId: String?) {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return
        val payload = root.optJSONObject("deviceSettings") ?: root
        val parsedDevices = parseDevicePreviews(payload, fallbackThreadId)
        val parsedHostState = parseDevicePreviewHostState(payload)
        _loadError.value = null
        _devices.value = parsedDevices
        _hostState.value = parsedHostState
        for (vm in activeViewModels) {
            vm.setHostState(parsedHostState)
            vm.setDevices(parsedDevices)
        }
    }

    private fun applyPhoneFrameResponse(
        viewModel: DevicePreviewViewModel,
        key: DevicePreviewKey,
        generation: Long,
        rawJson: String,
    ): Long {
        val root = runCatching { JSONObject(rawJson) }.getOrNull()
        val payload = root?.optJSONObject("deviceSettings") ?: root
        if (payload == null) {
            viewModel.onStreamError(key, generation, "Malformed device frame response.")
            return physicalIosRetryDelayMs(viewModel.uiState.value.consecutiveErrors)
        }
        if (payload.optBoolean("secureScreen", false)) {
            viewModel.onStreamError(key, generation, "Device screen is protected.")
            return PHYSICAL_IOS_POLL_INTERVAL_MS
        }
        val frameObj = payload.optJSONObject("frame") ?: payload
        val b64 = frameObj.optString("dataBase64", frameObj.optString("data", "")).trim()
        val bytes = decodeBase64Strict(b64)
        if (bytes == null || bytes.isEmpty()) {
            viewModel.onStreamError(key, generation, "No device preview frame available.")
            return physicalIosRetryDelayMs(viewModel.uiState.value.consecutiveErrors)
        }
        val width = frameObj.optInt("width", 0)
        val height = frameObj.optInt("height", 0)
        viewModel.onFrame(key, generation, bytes, width, height)
        return PHYSICAL_IOS_POLL_INTERVAL_MS
    }

    private fun parseDevicePreviews(payload: JSONObject, fallbackThreadId: String?): List<DevicePreview> {
        val arr = payload.optJSONArray("devices")
            ?: payload.optJSONArray("sessions")
            ?: payload.optJSONArray("previews")
            ?: return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                val deviceId = obj.optString("deviceId", obj.optString("id", "")).trim()
                if (deviceId.isEmpty()) continue
                val hostId = obj.optString("hostId", obj.optString("environmentId", "local")).trim().ifEmpty { "local" }
                val rawThread = obj.optString("threadId", "").trim()
                val threadId = rawThread.ifEmpty { fallbackThreadId.orEmpty() }
                val platformStr = obj.optString("platform", "ios").trim().lowercase()
                val platform = if (platformStr == "android") DevicePlatform.ANDROID else DevicePlatform.IOS
                val physical = obj.optBoolean("physical", obj.optBoolean("isPhysical", false))
                add(
                    DevicePreview(
                        hostId = hostId,
                        deviceId = deviceId,
                        threadId = threadId,
                        platform = platform,
                        physical = physical,
                        name = obj.optString("name", "").trim().ifEmpty { null },
                        version = obj.optString("version", obj.optString("osVersion", "")).trim().ifEmpty { null },
                        hostLabel = obj.optString("hostLabel", "").trim().ifEmpty { null },
                        hasDeviceRecord = obj.optBoolean("hasDeviceRecord", true),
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

/** Pure-Kotlin RFC 4648 Base64 decoder (safe on JVM unit tests & minSdk 24 without android.util.Base64 stubs). */
private fun decodeBase64Strict(raw: String): ByteArray? {
    val clean = raw.filterNot { it.isWhitespace() }
    if (clean.isEmpty()) return null
    val table = IntArray(128) { -1 }
    for (c in 'A'..'Z') table[c.code] = c.code - 'A'.code
    for (c in 'a'..'z') table[c.code] = c.code - 'a'.code + 26
    for (c in '0'..'9') table[c.code] = c.code - '0'.code + 52
    table['+'.code] = 62
    table['-'.code] = 62
    table['/'.code] = 63
    table['_'.code] = 63

    val unpadded = clean.trimEnd('=')
    if (unpadded.isEmpty() || unpadded.length % 4 == 1) return null
    val out = ByteArray((unpadded.length * 3) / 4)
    var outIdx = 0
    var i = 0
    while (i < unpadded.length) {
        val c0 = unpadded[i].code
        val c1 = unpadded.getOrNull(i + 1)?.code ?: return null
        val v0 = if (c0 < 128) table[c0] else -1
        val v1 = if (c1 < 128) table[c1] else -1
        if (v0 < 0 || v1 < 0) return null
        val c2 = unpadded.getOrNull(i + 2)?.code ?: -1
        val c3 = unpadded.getOrNull(i + 3)?.code ?: -1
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
