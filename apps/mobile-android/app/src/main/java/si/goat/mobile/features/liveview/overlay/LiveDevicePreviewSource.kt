package si.goat.mobile.features.liveview.overlay

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.liveview.LiveViewHostRpc
import java.util.Collections
import java.util.UUID
import si.goat.mobile.features.liveview.devicepreview.DeviceHardwareButton
import si.goat.mobile.features.liveview.devicepreview.DeviceHostStatus
import si.goat.mobile.features.liveview.devicepreview.DeviceHostStatusEntry
import si.goat.mobile.features.liveview.devicepreview.DeviceHostSummary
import si.goat.mobile.features.liveview.devicepreview.DeviceInput
import si.goat.mobile.features.liveview.devicepreview.DeviceOrientation
import si.goat.mobile.features.liveview.devicepreview.DevicePlatform
import si.goat.mobile.features.liveview.devicepreview.DevicePreview
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewClient
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewHostState
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewKey
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewKind
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewLiveInput
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewSource
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewViewModel
import si.goat.mobile.features.liveview.devicepreview.DeviceToolVersion
import si.goat.mobile.features.liveview.devicepreview.DeviceToolVersions
import si.goat.mobile.features.liveview.devicepreview.DeviceTouchGestureSynthesizer
import si.goat.mobile.features.liveview.devicepreview.HUB_STREAM_POLL_INTERVAL_MS
import si.goat.mobile.features.liveview.devicepreview.NormalizedDevicePoint
import si.goat.mobile.features.liveview.devicepreview.PHYSICAL_IOS_POLL_INTERVAL_MS
import si.goat.mobile.features.liveview.devicepreview.physicalIosRetryDelayMs
import si.goat.mobile.features.liveview.devicepreview.unmapIosTouch
import java.util.concurrent.ConcurrentHashMap

internal fun parsePreviewImageDimensions(bytes: ByteArray): Pair<Int, Int>? =
    DevicePreviewLiveInput.parsePreviewImageDimensions(bytes)

private val DEVICE_ORIENTATION_CYCLE = listOf(
    "portrait",
    "landscape_left",
    "portrait_upside_down",
    "landscape_right",
)

private const val SIMULATOR_STREAM_INPUT_NOTICE =
    "Simulator and emulator touch/button input requires the host device-hub stream."

private fun toDeviceOrientation(wire: String): DeviceOrientation = when (wire) {
    "landscape_left" -> DeviceOrientation.LANDSCAPE_LEFT
    "portrait_upside_down" -> DeviceOrientation.PORTRAIT_UPSIDE_DOWN
    "landscape_right" -> DeviceOrientation.LANDSCAPE_RIGHT
    else -> DeviceOrientation.PORTRAIT
}

internal class LiveDevicePreviewSource(
    private val coreClient: GoatCoreClient,
    private val clockMs: () -> Long = { System.currentTimeMillis() },
) : DevicePreviewSource {
    private val liveRpc: LiveViewHostRpc? get() = coreClient as? LiveViewHostRpc
    // AND-P0-4: Must start as null (unloaded) so DevicePreviewDestination never auto-closes on Frame 1
    // before /api/device/state responds.
    private val _devices = MutableStateFlow<List<DevicePreview>?>(null)
    private val _loadError = MutableStateFlow<String?>(null)
    private val _hostState = MutableStateFlow(DevicePreviewHostState())
    private class ActiveConnection(
        val threadId: String,
        val environmentId: String?,
        val viewModel: DevicePreviewViewModel,
        val connScope: CoroutineScope,
        val refreshSignal: Channel<Unit> = Channel(Channel.CONFLATED),
        @Volatile var pollJob: Job? = null,
        @Volatile var closed: Boolean = false,
    )

    private val connectionLock = Any()
    private val activeConnections = ConcurrentHashMap<DevicePreviewViewModel, ActiveConnection>()
    private val activeViewModels = Collections.newSetFromMap(ConcurrentHashMap<DevicePreviewViewModel, Boolean>())
    private val environmentByDeviceKey = ConcurrentHashMap<DevicePreviewKey, String>()
    private val orientationByDeviceKey = ConcurrentHashMap<DevicePreviewKey, String>()
    private val touchSynthesizer = DeviceTouchGestureSynthesizer()

    @Volatile
    private var lastConnectedEnvironmentId: String? = null

    @Volatile
    private var lastConnectedThreadId: String? = null

    override val devices: StateFlow<List<DevicePreview>?> = _devices.asStateFlow()
    override val loadError: StateFlow<String?> = _loadError.asStateFlow()
    override val hostState: StateFlow<DevicePreviewHostState> = _hostState.asStateFlow()

    private fun dispatcher() = liveRpc?.liveViewDispatcher ?: Dispatchers.IO

    private fun resolveEnvironmentIdFor(key: DevicePreviewKey): String? =
        environmentByDeviceKey[key] ?: lastConnectedEnvironmentId

    private fun matchingViewModels(key: DevicePreviewKey): List<DevicePreviewViewModel> =
        activeViewModels.filter { vm ->
            vm.uiState.value.selectedKey == key || vm.uiState.value.selected?.key == key
        }

    private fun triggerFrameRefresh(key: DevicePreviewKey) {
        val connections = synchronized(connectionLock) {
            activeConnections.values.filterNot { it.closed }
        }
        for (conn in connections) {
            val st = conn.viewModel.uiState.value
            if (st.selectedKey == key || st.selected?.key == key) {
                conn.refreshSignal.trySend(Unit)
            }
        }
    }

    private suspend fun dispatchPhoneRelayInput(
        key: DevicePreviewKey,
        relayInput: JSONObject,
        surfaceNoticeOnFailure: Boolean = true,
    ): Boolean {
        val envId = resolveEnvironmentIdFor(key)
        val params = DevicePreviewLiveInput.encodePhoneInputRpcParams(key, relayInput)
        val res = liveRpc?.performLiveViewRpc(
            environmentId = envId,
            method = "device_settings",
            params = params,
            clientRequestId = "crq-${UUID.randomUUID()}",
        ) ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
        return when (res) {
            is CoreValueResult.Success -> {
                for (vm in matchingViewModels(key)) vm.clearActionNotice()
                triggerFrameRefresh(key)
                true
            }
            is CoreValueResult.Failure -> {
                if (surfaceNoticeOnFailure) {
                    val notice = if (res.isUnavailable || DevicePreviewLiveInput.isStreamRelayUnavailableMessage(res.message)) {
                        SIMULATOR_STREAM_INPUT_NOTICE
                    } else {
                        res.message
                    }
                    for (vm in matchingViewModels(key)) vm.onActionNotice(notice)
                }
                false
            }
        }
    }

    override val client: DevicePreviewClient = object : DevicePreviewClient {
        override suspend fun sendInput(key: DevicePreviewKey, input: DeviceInput) {
            val selected = _devices.value.orEmpty().firstOrNull { it.key == key }
            val envId = resolveEnvironmentIdFor(key)
            var rotatedPrevious: String? = null
            var rotatedNext: String? = null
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
                    rotatedPrevious = current
                    rotatedNext = nextOrientation
                    orientationByDeviceKey[key] = nextOrientation
                    // Canonical Rust DeviceActionInput::SetOrientation (crates/goat2-host-device/src/device/types.rs:514-519).
                    "/api/device/action" to JSONObject()
                        .put("type", "setOrientation")
                        .put("hostId", key.hostId)
                        .put("deviceId", key.deviceId)
                        .put("value", nextOrientation)
                        .toString()
                }
                // seq 802 P0-C7: Synthesize live touch phases (BEGIN/MOVE/END -> Tap/Swipe) and dispatch
                // real simulator/emulator tap/swipe/button commands via canonical `device_settings` `phoneInput`.
                input is DeviceInput.Tap ||
                    input is DeviceInput.Touch ||
                    input is DeviceInput.Swipe ||
                    input is DeviceInput.Button -> {
                    val effective = if (input is DeviceInput.Touch) {
                        val picturePoint = normalizeTouchToPictureSpace(key, selected, input)
                        touchSynthesizer.ingest(key, input.phase, picturePoint.x, picturePoint.y, clockMs()) ?: return
                    } else {
                        input
                    }
                    val relayInput = DevicePreviewLiveInput.encodePhoneRelayInput(effective, selected?.platform)
                        ?: return
                    dispatchPhoneRelayInput(key, relayInput)
                    return
                }
                else -> return
            }
            val res = liveRpc?.performDeviceHttpPost(envId, path, body)
                ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
            if (res is CoreValueResult.Failure) {
                if (rotatedPrevious != null && rotatedNext != null) {
                    orientationByDeviceKey.replace(key, rotatedNext, rotatedPrevious)
                }
                error(res.message)
            }
            if (rotatedNext != null) {
                val parsedOrientation = toDeviceOrientation(rotatedNext)
                for (vm in matchingViewModels(key)) vm.onOrientation(parsedOrientation)
            }
            triggerFrameRefresh(key)
        }

        override suspend fun sendKey(key: DevicePreviewKey, domKey: String, isDown: Boolean) {
            if (!isDown) return
            val selected = _devices.value.orEmpty().firstOrNull { it.key == key }
            val normalized = DevicePreviewLiveInput.normalizeRelayKey(domKey) ?: return
            if (selected?.physical == true && selected.platform == DevicePlatform.IOS) {
                val envId = resolveEnvironmentIdFor(key)
                val cmd = JSONObject()
                    .put("type", "keyPress")
                    .put("key", normalized)
                    .put("modifiers", JSONArray())
                val path = "/api/device/physical-ios/${urlEncodeSegment(key.deviceId)}/act"
                val res = liveRpc?.performDeviceHttpPost(envId, path, JSONObject().put("command", cmd).toString())
                    ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
                if (res is CoreValueResult.Failure) error(res.message)
                triggerFrameRefresh(key)
                return
            }
            val relayInput = DevicePreviewLiveInput.encodePhoneRelayKeyInput(normalized, isDown = true) ?: return
            dispatchPhoneRelayInput(key, relayInput)
        }

        override suspend fun sendText(key: DevicePreviewKey, text: String) {
            if (text.isEmpty()) return
            val bounded = text.take(DevicePreviewLiveInput.MAX_ANDROID_TEXT_CHARS)
            val selected = _devices.value.orEmpty().firstOrNull { it.key == key }
            if (selected?.physical == true && selected.platform == DevicePlatform.IOS) {
                val envId = resolveEnvironmentIdFor(key)
                val cmd = JSONObject().put("type", "typeText").put("text", bounded)
                val path = "/api/device/physical-ios/${urlEncodeSegment(key.deviceId)}/act"
                val res = liveRpc?.performDeviceHttpPost(envId, path, JSONObject().put("command", cmd).toString())
                    ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
                if (res is CoreValueResult.Failure) error(res.message)
                triggerFrameRefresh(key)
                return
            }
            for (ch in bounded) {
                val relayInput = DevicePreviewLiveInput.encodePhoneRelayKeyInput(ch.toString(), isDown = true)
                    ?: continue
                if (!dispatchPhoneRelayInput(key, relayInput)) break
            }
        }

        override suspend fun releaseHid(key: DevicePreviewKey) {
            touchSynthesizer.clear(key)
            val selected = _devices.value.orEmpty().firstOrNull { it.key == key }
            if (selected?.physical == true && selected.platform == DevicePlatform.IOS) return
            dispatchPhoneRelayInput(
                key = key,
                relayInput = DevicePreviewLiveInput.encodePhoneRelayReleaseHid(),
                surfaceNoticeOnFailure = false,
            )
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
                is CoreValueResult.Success -> applyStateResponse(
                    res.value,
                    fallbackThreadId = activeThreadFallback(),
                    environmentId = envId,
                )
            }
        }

        override suspend fun inspectDeviceTools() {
            val envId = lastConnectedEnvironmentId
            val body = JSONObject().put("inspectOnly", true).toString()
            val res = liveRpc?.performDeviceHttpPost(envId, "/api/device/list", body)
                ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
            when (res) {
                is CoreValueResult.Failure -> error(res.message)
                is CoreValueResult.Success -> applyStateResponse(
                    res.value,
                    fallbackThreadId = activeThreadFallback(),
                    environmentId = envId,
                )
            }
        }
    }

    private fun activeThreadFallback(): String? =
        synchronized(connectionLock) {
            activeConnections.values.firstOrNull { !it.closed }?.threadId
        } ?: lastConnectedThreadId

    override fun retryLoad() {
        _loadError.value = null
        val connections = synchronized(connectionLock) {
            activeConnections.values.filterNot { it.closed }
        }
        if (connections.isNotEmpty()) {
            for (conn in connections) {
                conn.viewModel.setLoadError(null)
                restartPollJob(conn)
            }
            return
        }
        for (vm in activeViewModels) vm.setLoadError(null)
        val envId = lastConnectedEnvironmentId
        val scope = CoroutineScope(SupervisorJob() + dispatcher())
        scope.launch {
            try {
                refreshDevices(fallbackThreadId = activeThreadFallback(), environmentId = envId)
            } finally {
                scope.cancel()
            }
        }
    }

    private fun restartPollJob(conn: ActiveConnection) {
        synchronized(connectionLock) {
            if (conn.closed) return
            conn.pollJob?.cancel()
            conn.pollJob = conn.connScope.launch {
                val tunnelAvailable = refreshDevices(fallbackThreadId = conn.threadId, environmentId = conn.environmentId)
                if (!tunnelAvailable) {
                    // Mirror RN packages/client-runtime/src/goat2/deviceMethods.ts:378-396:
                    // when the paired host's phone tunnel does not expose /api/device/* yet,
                    // surface the unavailable status cleanly instead of spinning screenshot polls.
                    return@launch
                }
                while (isActive) {
                    val snap = conn.viewModel.uiState.value
                    val selected = snap.selected
                    if (snap.isStreamMounted && selected != null) {
                        val gen = snap.streamGeneration
                        val path = screenshotPathFor(selected)
                        val targetEnvId = resolveEnvironmentIdFor(selected.key) ?: conn.environmentId
                        val httpRes = liveRpc?.fetchDeviceHttpBytes(targetEnvId, path)
                            ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
                        val resolvedRes = if (httpRes is CoreValueResult.Failure && httpRes.isUnavailable) {
                            fetchPhoneRelayFrame(targetEnvId, selected.key) ?: httpRes
                        } else {
                            httpRes
                        }
                        val nextDelayMs = when (resolvedRes) {
                            is CoreValueResult.Failure -> {
                                conn.viewModel.onStreamError(selected.key, gen, resolvedRes.message)
                                physicalIosRetryDelayMs(conn.viewModel.uiState.value.consecutiveErrors)
                            }
                            is CoreValueResult.Success -> {
                                val bytes = resolvedRes.value.first
                                if (bytes.isEmpty()) {
                                    conn.viewModel.onStreamError(selected.key, gen, "No device preview frame available.")
                                    physicalIosRetryDelayMs(conn.viewModel.uiState.value.consecutiveErrors)
                                } else {
                                    val dims = parsePreviewImageDimensions(bytes)
                                    if (dims != null) {
                                        conn.viewModel.onScreenSize(dims.first, dims.second)
                                    }
                                    conn.viewModel.onFrame(selected.key, gen, bytes, dims?.first ?: 0, dims?.second ?: 0)
                                    if (selected.capabilities.usesHubStream) {
                                        HUB_STREAM_POLL_INTERVAL_MS
                                    } else {
                                        PHYSICAL_IOS_POLL_INTERVAL_MS
                                    }
                                }
                            }
                        }
                        if (resolvedRes is CoreValueResult.Success) {
                            val wakeup = withTimeoutOrNull(nextDelayMs) { conn.refreshSignal.receiveCatching() }
                            if (wakeup != null && wakeup.isClosed) break
                        } else {
                            delay(nextDelayMs)
                        }
                    } else {
                        delay(PHYSICAL_IOS_POLL_INTERVAL_MS)
                    }
                }
            }
        }
    }

    override fun connect(threadId: String, viewModel: DevicePreviewViewModel): AutoCloseable {
        val parsed = HostScopedThreadId.parse(threadId)
        val envId = parsed.environmentId.ifBlank { null }
        if (envId != null) {
            lastConnectedEnvironmentId = envId
        }
        if (threadId.isNotBlank()) {
            lastConnectedThreadId = threadId
        }
        val connScope = CoroutineScope(SupervisorJob() + dispatcher())
        val conn = ActiveConnection(
            threadId = threadId,
            environmentId = envId,
            viewModel = viewModel,
            connScope = connScope,
        )
        synchronized(connectionLock) {
            activeConnections[viewModel]?.let { previous ->
                previous.closed = true
                previous.pollJob?.cancel()
                previous.connScope.cancel()
            }
            activeConnections[viewModel] = conn
            activeViewModels.add(viewModel)
        }
        restartPollJob(conn)
        return AutoCloseable {
            synchronized(connectionLock) {
                conn.closed = true
                if (activeConnections[viewModel] === conn) {
                    activeConnections.remove(viewModel)
                    activeViewModels.remove(viewModel)
                }
                conn.pollJob?.cancel()
                conn.pollJob = null
                conn.refreshSignal.close()
            }
            viewModel.uiState.value.selectedKey?.let { touchSynthesizer.clear(it) }
            connScope.cancel()
        }
    }

    private fun normalizeTouchToPictureSpace(
        key: DevicePreviewKey,
        selected: DevicePreview?,
        touch: DeviceInput.Touch,
    ): NormalizedDevicePoint {
        val raw = NormalizedDevicePoint(touch.x, touch.y)
        if (selected?.kind != DevicePreviewKind.IOS_SIMULATOR) return raw
        val vmState = matchingViewModels(key).firstOrNull()?.uiState?.value ?: return raw
        val portraitFramebuffer = vmState.screenWidth > 0 &&
            vmState.screenHeight > 0 &&
            vmState.screenWidth <= vmState.screenHeight
        return unmapIosTouch(raw, vmState.orientation, portraitFramebuffer)
    }

    private suspend fun fetchPhoneRelayFrame(
        environmentId: String?,
        key: DevicePreviewKey,
    ): CoreValueResult<Pair<ByteArray, String>>? {
        val rpc = liveRpc ?: return null
        val res = rpc.performLiveViewRpc(
            environmentId = environmentId,
            method = "device_settings",
            params = DevicePreviewLiveInput.encodePhoneFrameRpcParams(key),
            clientRequestId = "crq-${UUID.randomUUID()}",
        )
        if (res !is CoreValueResult.Success) return null
        return when (val parsed = DevicePreviewLiveInput.parsePhoneRelayFrameResponse(res.value, ::decodeBase64Strict)) {
            is DevicePreviewLiveInput.ParsedPhoneRelayFrame.Image ->
                CoreValueResult.Success(parsed.bytes to parsed.mimeType)
            is DevicePreviewLiveInput.ParsedPhoneRelayFrame.Unavailable ->
                CoreValueResult.Failure("Device screen is unavailable (${parsed.reason}).")
            null -> null
        }
    }

    private fun screenshotPathFor(device: DevicePreview): String {
        val encodedId = urlEncodeSegment(device.deviceId)
        if (device.physical && device.platform == DevicePlatform.IOS) {
            return "/api/device/physical-ios/$encodedId/screenshot"
        }
        val vendor = if (device.platform == DevicePlatform.ANDROID) "serve-emu" else "serve-sim"
        // crates/goat2-host-ws/src/ws/phone_device_preview.rs:248 only allows hostId=local on phone HTTP.
        val hostQuery = if (device.hostId == "local") "&hostId=local" else ""
        return "/api/device-hub/vendor/$vendor/api/screenshot?device=$encodedId$hostQuery"
    }

    private suspend fun refreshDevices(fallbackThreadId: String?, environmentId: String?): Boolean {
        val res = liveRpc?.performDeviceHttpGet(environmentId, "/api/device/state")
            ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
        return when (res) {
            is CoreValueResult.Failure -> {
                if (res.isUnavailable) {
                    val emptyHostState = DevicePreviewHostState()
                    // AND-P0-4: Keep _devices as null (not emptyList()) on unavailable load failure
                    // so DevicePreviewDestination shows the error/retry UI instead of auto-closing.
                    _devices.value = null
                    _hostState.value = emptyHostState
                    _loadError.value = res.message
                    for (vm in activeViewModels) {
                        vm.setHostState(emptyHostState)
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
                val threadId = when {
                    rawThread.isEmpty() -> fallbackThreadId.orEmpty()
                    rawThread.contains("::") -> rawThread
                    !fallbackThreadId.isNullOrBlank() && fallbackThreadId.contains("::") -> {
                        val parsedFallback = HostScopedThreadId.parse(fallbackThreadId)
                        when {
                            parsedFallback.threadId == rawThread -> fallbackThreadId
                            parsedFallback.environmentId.isNotBlank() ->
                                HostScopedThreadId.format(parsedFallback.environmentId, rawThread)
                            else -> rawThread
                        }
                    }
                    else -> rawThread
                }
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
