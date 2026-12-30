package si.goat.mobile.features.liveview.overlay

import androidx.annotation.StringRes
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
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.liveview.remotebrowser.LiveViewProblemException
import si.goat.mobile.R
import si.goat.mobile.core.ffi.*
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.DEVICE_ROUTE_MISSING
import si.goat.mobile.core.rpc.rawPenTransport
import si.goat.mobile.core.rpc.sidePenSocketRequest
import si.goat.mobile.core.rpc.unwrapLiveCoreClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.liveview.RustLiveViewAccessMode
import si.goat.mobile.features.liveview.devicepreview.*
import java.util.Collections
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.CopyOnWriteArrayList

internal fun parsePreviewImageDimensions(bytes: ByteArray): Pair<Int, Int>? =
    DevicePreviewLiveInput.parsePreviewImageDimensions(bytes)

private val DEVICE_ORIENTATION_CYCLE = listOf("portrait", "landscape_left", "portrait_upside_down", "landscape_right")
private val SIMULATOR_STREAM_INPUT_NOTICE = Wave11FText.Res(R.string.b26_device_input_needs_stream)
private const val DEVICE_STREAM_SOCKET_PURPOSE = "device-stream"
private val PERMANENT_STREAM_CLOSE_CODES = setOf(404, 1002, 1003, 4401)
/** As often as iOS reads it (DevicePreviewViewModel.swift). */
internal const val DEVICE_LIST_INTERVAL_MS = 5_000L
/** The same while the thread has no device, which is nearly always. The next step of its agent asks at once ([refreshDevices]). */
internal const val DEVICE_LIST_IDLE_INTERVAL_MS = 60_000L
/** For a computer whose version has no device previews. */
private const val DEVICE_LIST_RETRY_MS = 30_000L
private const val DEVICE_LIST_MIN_GAP_MS = 1_000L

/** Device answers carry a status and no words of the computer, so the app says what is wrong. [otherwise] covers the rest. */
private fun CoreValueResult.Failure.deviceText(@StringRes otherwise: Int): Wave11FText = Wave11FText.Res(
    when {
        errorCode == DEVICE_ROUTE_MISSING -> R.string.b26_device_unsupported
        isUnavailable -> R.string.b26_live_unreachable
        else -> otherwise
    },
)

private fun CoreValueResult.Failure.asDeviceError() = LiveViewProblemException(deviceText(R.string.w11f_device_could_not_send_action), message)

private fun toDeviceOrientation(wire: String): DeviceOrientation = when (wire) {
    "landscape_left" -> DeviceOrientation.LANDSCAPE_LEFT
    "portrait_upside_down" -> DeviceOrientation.PORTRAIT_UPSIDE_DOWN
    "landscape_right" -> DeviceOrientation.LANDSCAPE_RIGHT
    else -> DeviceOrientation.PORTRAIT
}

private fun toRustAccessMode(access: DeviceLiveAccess): RustLiveViewAccessMode = when (access) {
    DeviceLiveAccess.OFF -> RustLiveViewAccessMode.OFF
    DeviceLiveAccess.VIEW -> RustLiveViewAccessMode.VIEW_ONLY
    DeviceLiveAccess.CONTROL -> RustLiveViewAccessMode.CONTROL
}

/**
 * Live [DevicePreviewSource] backed by R-19D Rust `DeviceStreamSessionHandle` (`/ws/device-stream`
 * binary image frames + direct simulator/emulator input) with canonical `device_settings` RPC and
 * `/api/device/` Pen HTTP fallback for physical iOS devices and pre-stream hosts.
 */
internal class LiveDevicePreviewSource(
    private val coreClient: GoatCoreClient,
    private val clockMs: () -> Long = { System.currentTimeMillis() },
    private val streamSessionFactory: (Any?, RustDeviceStreamSessionConfig) -> RustDeviceStreamSessionBinding? =
        DirectWave19BinaryWsAndPushUniFfi::createDeviceStreamSession,
    /** Test override; production dials the connected host with [sidePenSocketRequest]. */
    private val penStreamOpenOptionsProvider: ((environmentId: String, wsPath: String) -> PenOpenSocketRequest?)? = null,
) : DevicePreviewSource {
    private val liveRpc: LiveViewHostRpc? get() = coreClient as? LiveViewHostRpc
    private val rawPenTransport: Any? get() = coreClient.unwrapLiveCoreClient()?.rawPenTransport

    /** Dial options source for [envId], or null when no Pen socket can reach it (frames then come over HTTP). */
    private fun streamOpenOptionsProvider(envId: String): ((String, String) -> PenOpenSocketRequest?)? {
        penStreamOpenOptionsProvider?.let { return it }
        val live = coreClient.unwrapLiveCoreClient()?.takeIf { it.runtime.isDirectlyConnected(envId) } ?: return null
        return { env, wsPath -> live.sidePenSocketRequest(env, wsPath, DEVICE_STREAM_SOCKET_PURPOSE) }
    }

    private enum class BinarySendResult { SENT, FAILED_SURFACE_ONLY, NOT_STREAMING }

    private class ActiveConnection(
        val threadId: String,
        val environmentId: String?,
        val viewModel: DevicePreviewViewModel,
        val connScope: CoroutineScope,
        val refreshSignal: Channel<Unit> = Channel(Channel.CONFLATED),
        @Volatile var pollJob: Job? = null,
        @Volatile var closed: Boolean = false,
    )

    private class ActiveBinaryStream(
        val key: DevicePreviewKey,
        val generation: Long,
        val binding: RustDeviceStreamSessionBinding,
        @Volatile var accessMode: RustLiveViewAccessMode,
        @Volatile var open: Boolean = false,
        @Volatile var inputReady: Boolean = false,
    )

    private data class StreamAttemptState(
        var failures: Int = 0,
        var nextAllowedAtMs: Long = 0L,
        var permanentlyDisabled: Boolean = false,
    )

    /** What one computer said. Another computer's answer never changes it. */
    private class MachineDevices {
        // AND-P0-4: Start as null (unloaded) so DevicePreviewDestination never auto-closes on Frame 1.
        val devices = MutableStateFlow<List<DevicePreview>?>(null)
        val loadError = MutableStateFlow<Wave11FText?>(null)
        val hostState = MutableStateFlow(DevicePreviewHostState())
        /** The threads on screen, one entry for each watcher. */
        val watched = CopyOnWriteArrayList<String>()
        @Volatile var watchJob: Job? = null
        val refreshNow: Channel<Unit> = Channel(Channel.CONFLATED)
    }

    private val machines = ConcurrentHashMap<String, MachineDevices>()
    private fun machine(envId: String?): MachineDevices = machines.computeIfAbsent(envId?.trim().orEmpty()) { MachineDevices() }

    /** The computer whose devices were asked for last. */
    private val _devices = MutableStateFlow<List<DevicePreview>?>(null)
    private val _loadError = MutableStateFlow<Wave11FText?>(null)
    private val _hostState = MutableStateFlow(DevicePreviewHostState())
    private val connectionLock = Any()
    private val streamLock = Any()
    private val activeConnections = ConcurrentHashMap<DevicePreviewViewModel, ActiveConnection>()
    private val activeViewModels = Collections.newSetFromMap(ConcurrentHashMap<DevicePreviewViewModel, Boolean>())
    private val activeBinaryStreams = HashMap<DevicePreviewKey, ActiveBinaryStream>()
    private val streamAttempts = HashMap<Pair<DevicePreviewKey, Long>, StreamAttemptState>()
    private val environmentByDeviceKey = ConcurrentHashMap<DevicePreviewKey, String>()
    private val orientationByDeviceKey = ConcurrentHashMap<DevicePreviewKey, String>()
    private val touchSynthesizer = DeviceTouchGestureSynthesizer()

    @Volatile private var lastConnectedEnvironmentId: String? = null
    @Volatile private var lastConnectedThreadId: String? = null

    override val devices: StateFlow<List<DevicePreview>?> = _devices.asStateFlow()
    override val loadError: StateFlow<Wave11FText?> = _loadError.asStateFlow()
    override val hostState: StateFlow<DevicePreviewHostState> = _hostState.asStateFlow()
    override fun devicesOf(threadId: String) = environmentOf(threadId)?.let { machine(it).devices.asStateFlow() } ?: devices
    override fun loadErrorOf(threadId: String) = environmentOf(threadId)?.let { machine(it).loadError.asStateFlow() } ?: loadError
    override fun hostStateOf(threadId: String) = environmentOf(threadId)?.let { machine(it).hostState.asStateFlow() } ?: hostState
    override fun clientOf(threadId: String): DevicePreviewClient = environmentOf(threadId)?.let(::MachineClient) ?: client

    private fun environmentOf(threadId: String): String? = HostScopedThreadId.parse(threadId).environmentId.ifBlank { null }
    private fun resolveEnv(key: DevicePreviewKey): String? = environmentByDeviceKey[key] ?: lastConnectedEnvironmentId
    private fun viewModelsOf(envId: String?): List<DevicePreviewViewModel> = synchronized(connectionLock) {
        activeConnections.values.filter { it.environmentId == null || envId.isNullOrBlank() || it.environmentId == envId }.map { it.viewModel }
    }
    private fun matchingVms(key: DevicePreviewKey): List<DevicePreviewViewModel> =
        activeViewModels.filter { it.uiState.value.selectedKey == key || it.uiState.value.selected?.key == key }
    private fun isPhysicalIos(d: DevicePreview?): Boolean = d?.physical == true && d.platform == DevicePlatform.IOS

    private fun triggerFrameRefresh(key: DevicePreviewKey) {
        val conns = synchronized(connectionLock) { activeConnections.values.filterNot { it.closed } }
        for (c in conns) {
            val st = c.viewModel.uiState.value
            if (st.selectedKey == key || st.selected?.key == key) c.refreshSignal.trySend(Unit)
        }
    }

    private suspend fun postPhysicalIosAct(key: DevicePreviewKey, cmd: JSONObject, envId: String?) {
        val path = "/api/device/physical-ios/${urlEncodeSegment(key.deviceId)}/act"
        val res = liveRpc?.performDeviceHttpPost(envId, path, JSONObject().put("command", cmd).toString())
            ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
        if (res is CoreValueResult.Failure) throw res.asDeviceError()
        triggerFrameRefresh(key)
    }

    private suspend fun postDeviceList(body: JSONObject, envId: String?) {
        val res = liveRpc?.performDeviceHttpPost(envId, "/api/device/list", body.toString())
            ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
        when (res) {
            is CoreValueResult.Failure -> throw res.asDeviceError()
            is CoreValueResult.Success -> applyStateResponse(res.value, activeThreadFallback(envId), envId)
        }
    }

    private fun trySendViaBinaryStream(
        key: DevicePreviewKey,
        input: RustDeviceStreamInput,
        surfaceNotice: Boolean = true,
    ): BinarySendResult {
        val stream = synchronized(streamLock) { activeBinaryStreams[key] } ?: return BinarySendResult.NOT_STREAMING
        val state = runCatching { stream.binding.stats().state }.getOrDefault(RustDeviceStreamSessionState.CLOSED)
        if (state == RustDeviceStreamSessionState.CLOSED || state == RustDeviceStreamSessionState.ERROR) {
            closeBinaryStream(key, "stale_stream")
            return BinarySendResult.NOT_STREAMING
        }
        if (!stream.open && state != RustDeviceStreamSessionState.STREAMING) return BinarySendResult.NOT_STREAMING
        return try {
            stream.binding.sendInput(input)
            if (surfaceNotice) matchingVms(key).forEach { it.clearActionNotice() }
            BinarySendResult.SENT
        } catch (err: Throwable) {
            val postState = runCatching { stream.binding.stats().state }.getOrDefault(RustDeviceStreamSessionState.ERROR)
            if (postState == RustDeviceStreamSessionState.CLOSED || postState == RustDeviceStreamSessionState.ERROR) {
                closeBinaryStream(key, "send_failed")
                BinarySendResult.NOT_STREAMING
            } else {
                if (surfaceNotice) {
                    val msg = err.message?.trim()?.ifEmpty { null }?.let(Wave11FText::Raw) ?: SIMULATOR_STREAM_INPUT_NOTICE
                    matchingVms(key).forEach { it.onActionNotice(msg) }
                }
                BinarySendResult.FAILED_SURFACE_ONLY
            }
        }
    }

    private fun sweepOrphanedBinaryStreams(reason: String) {
        val toClose = synchronized(streamLock) {
            activeBinaryStreams.keys.filter { k -> matchingVms(k).none { it.uiState.value.isStreamMounted } }
                .mapNotNull { activeBinaryStreams.remove(it) }
        }
        for (s in toClose) disposeStream(s, reason)
    }

    private fun disposeStream(s: ActiveBinaryStream, reason: String) {
        s.open = false
        s.inputReady = false
        runCatching { s.binding.closeStream(reason) }
        runCatching { s.binding.close() }
    }

    private fun recordStreamFailure(key: DevicePreviewKey, gen: Long, permanent: Boolean) {
        synchronized(streamLock) {
            val st = streamAttempts.getOrPut(key to gen) { StreamAttemptState() }
            if (permanent) {
                st.permanentlyDisabled = true
            } else {
                st.failures++
                st.nextAllowedAtMs = clockMs() + physicalIosRetryDelayMs(st.failures)
            }
        }
    }

    private fun ensureBinaryStream(conn: ActiveConnection, selected: DevicePreview, snap: DevicePreviewUiState): ActiveBinaryStream? {
        sweepOrphanedBinaryStreams("unmounted_or_switched")
        if (selected.physical || !snap.isStreamMounted) return null
        val gen = snap.streamGeneration
        val desiredAccess = toRustAccessMode(snap.liveAccess)
        if (desiredAccess == RustLiveViewAccessMode.OFF) {
            closeBinaryStream(selected.key, "access_off")
            return null
        }
        val envId = conn.environmentId ?: resolveEnv(selected.key) ?: return null
        val optsProvider = streamOpenOptionsProvider(envId) ?: return null
        var existingToSync: ActiveBinaryStream? = null
        val nowMs = clockMs()
        synchronized(streamLock) {
            if (conn.closed) return null
            val existing = activeBinaryStreams[selected.key]
            if (existing != null && existing.generation == gen) {
                existingToSync = existing
            } else {
                val attempt = streamAttempts[selected.key to gen]
                if (attempt != null && (attempt.permanentlyDisabled || nowMs < attempt.nextAllowedAtMs)) return null
            }
        }
        existingToSync?.let { cur ->
            if (cur.accessMode != desiredAccess) {
                cur.accessMode = desiredAccess
                runCatching { cur.binding.setAccessMode(desiredAccess) }
            }
            return cur
        }

        val plat = selected.platform.name.lowercase()
        val cfg = RustDeviceStreamSessionConfig(envId, selected.deviceId, selected.hostId, plat, desiredAccess)
        val binding = streamSessionFactory(rawPenTransport, cfg) ?: return null
        val wsPath = runCatching { binding.wsPath() }.getOrNull()
            ?: DevicePreviewLiveInput.normalizeDeviceStreamWsPath(selected.deviceId, selected.hostId, plat)
            ?: return binding.run { close(); null }
        val openOpts = runCatching { optsProvider(envId, wsPath) }
            .onFailure { recordStreamFailure(selected.key, gen, permanent = false) }
            .getOrNull() ?: return binding.run { close(); null }

        val stream = ActiveBinaryStream(selected.key, gen, binding, desiredAccess)
        val superseded: ActiveBinaryStream?
        synchronized(streamLock) {
            if (conn.closed || matchingVms(selected.key).none { it.uiState.value.isStreamMounted }) {
                runCatching { binding.close() }
                return null
            }
            val current = activeBinaryStreams[selected.key]
            if (current != null && current.generation == gen) {
                runCatching { binding.close() }
                return current
            }
            superseded = activeBinaryStreams.put(selected.key, stream)
            streamAttempts.keys.removeAll { it.first == selected.key && it.second != gen }
        }
        superseded?.let { disposeStream(it, "superseded") }

        val listener = object : RustDeviceStreamListener {
            override fun onOpen(path: String) {
                stream.open = true
                synchronized(streamLock) { streamAttempts.remove(selected.key to gen) }
            }
            override fun onInputReady(ready: Boolean) { stream.inputReady = ready }
            override fun onImageFrame(frame: RustDeviceStreamBinaryFrame) {
                stream.open = true
                if (frame.data.isEmpty()) return
                val dims = if (frame.width > 0 && frame.height > 0) frame.width to frame.height else parsePreviewImageDimensions(frame.data)
                for (vm in matchingVms(selected.key)) {
                    val vmSnap = vm.uiState.value
                    if (!vmSnap.isStreamMounted) continue
                    if (dims != null) vm.onScreenSize(dims.first, dims.second)
                    vm.onFrame(selected.key, vmSnap.streamGeneration, frame.data, dims?.first ?: 0, dims?.second ?: 0)
                }
            }
            override fun onControlEvent(eventJson: String) {
                runCatching { JSONObject(eventJson) }.getOrNull()?.optString("orientation", "")?.trim()?.takeIf { it.isNotEmpty() }?.let { o ->
                    orientationByDeviceKey[selected.key] = o
                    matchingVms(selected.key).forEach { it.onOrientation(toDeviceOrientation(o)) }
                }
            }
            override fun onClose(event: RustDeviceStreamCloseEvent) {
                stream.open = false; stream.inputReady = false
                val removed = synchronized(streamLock) {
                    if (activeBinaryStreams[selected.key] === stream) { activeBinaryStreams.remove(selected.key); true } else false
                }
                val permanent = event.code in PERMANENT_STREAM_CLOSE_CODES || !event.refusalReason.isNullOrBlank()
                if (removed && !event.clean) recordStreamFailure(selected.key, gen, permanent)
                else if (removed && permanent) recordStreamFailure(selected.key, gen, true)
                runCatching { binding.close() }
            }
        }
        return try {
            binding.open(openOpts, listener)
            val aborted = synchronized(streamLock) {
                if (conn.closed && activeBinaryStreams[selected.key] === stream) { activeBinaryStreams.remove(selected.key); true } else false
            }
            if (aborted) { disposeStream(stream, "connection_closed"); null } else stream
        } catch (_: Throwable) {
            synchronized(streamLock) { if (activeBinaryStreams[selected.key] === stream) activeBinaryStreams.remove(selected.key) }
            recordStreamFailure(selected.key, gen, permanent = false)
            runCatching { binding.close() }
            null
        }
    }

    private fun closeBinaryStream(key: DevicePreviewKey, reason: String) {
        val removed = synchronized(streamLock) { activeBinaryStreams.remove(key) }
        removed?.let { disposeStream(it, reason) }
    }

    private suspend fun dispatchPhoneRelayInput(key: DevicePreviewKey, relayInput: JSONObject, envId: String?, surfaceNotice: Boolean = true): Boolean {
        val res = liveRpc?.performLiveViewRpc(
            envId, "device_settings", DevicePreviewLiveInput.encodePhoneInputRpcParams(key, relayInput), "crq-${UUID.randomUUID()}",
        ) ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
        return when (res) {
            is CoreValueResult.Success -> { if (surfaceNotice) matchingVms(key).forEach { it.clearActionNotice() }; triggerFrameRefresh(key); true }
            is CoreValueResult.Failure -> {
                if (surfaceNotice) {
                    val msg = if (res.isUnavailable || DevicePreviewLiveInput.isStreamRelayUnavailableMessage(res.message)) SIMULATOR_STREAM_INPUT_NOTICE else Wave11FText.Raw(res.message)
                    matchingVms(key).forEach { it.onActionNotice(msg) }
                }
                false
            }
        }
    }

    override val client: DevicePreviewClient = MachineClient(null)

    /** Two computers can each have a device of the same name, so every request goes to [boundEnvironmentId]. */
    private inner class MachineClient(private val boundEnvironmentId: String?) : DevicePreviewClient {
        private fun env(key: DevicePreviewKey): String? = boundEnvironmentId ?: resolveEnv(key)
        private fun deviceOf(key: DevicePreviewKey): DevicePreview? =
            (if (boundEnvironmentId != null) machine(boundEnvironmentId).devices.value else _devices.value).orEmpty().firstOrNull { it.key == key }

        override suspend fun sendInput(key: DevicePreviewKey, input: DeviceInput) {
            val selected = deviceOf(key)
            if (isPhysicalIos(selected)) { encodePhysicalIosActCommand(input)?.let { postPhysicalIosAct(key, it, env(key)) }; return }
            if (input is DeviceInput.Button && input.button == DeviceHardwareButton.ROTATE) {
                val prev = orientationByDeviceKey[key] ?: DEVICE_ORIENTATION_CYCLE[0]
                val next = DEVICE_ORIENTATION_CYCLE[(DEVICE_ORIENTATION_CYCLE.indexOf(prev) + 1) % DEVICE_ORIENTATION_CYCLE.size]
                orientationByDeviceKey[key] = next
                when (trySendViaBinaryStream(key, RustDeviceStreamInput.SetOrientation(next))) {
                    BinarySendResult.SENT -> { matchingVms(key).forEach { it.onOrientation(toDeviceOrientation(next)) }; return }
                    BinarySendResult.FAILED_SURFACE_ONLY -> { orientationByDeviceKey.replace(key, next, prev); return }
                    BinarySendResult.NOT_STREAMING -> Unit
                }
                val body = JSONObject().put("type", "setOrientation").put("hostId", key.hostId).put("deviceId", key.deviceId).put("value", next).toString()
                val res = liveRpc?.performDeviceHttpPost(env(key), "/api/device/action", body)
                    ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
                if (res is CoreValueResult.Failure) { orientationByDeviceKey.replace(key, next, prev); throw res.asDeviceError() }
                matchingVms(key).forEach { it.onOrientation(toDeviceOrientation(next)) }
                triggerFrameRefresh(key)
                return
            }
            val effective = if (input is DeviceInput.Touch) {
                val pt = normalizeTouchToPictureSpace(key, selected, input)
                touchSynthesizer.ingest(key, input.phase, pt.x, pt.y, clockMs()) ?: return
            } else input
            val rustInput = DevicePreviewLiveInput.toRustDeviceStreamInput(effective, selected?.platform) ?: return
            if (trySendViaBinaryStream(key, rustInput) != BinarySendResult.NOT_STREAMING) return
            DevicePreviewLiveInput.encodePhoneRelayInput(effective, selected?.platform)?.let { dispatchPhoneRelayInput(key, it, env(key)) }
        }

        override suspend fun sendKey(key: DevicePreviewKey, domKey: String, isDown: Boolean) {
            if (!isDown) return
            val selected = deviceOf(key)
            val norm = DevicePreviewLiveInput.normalizeRelayKey(domKey) ?: return
            if (isPhysicalIos(selected)) { postPhysicalIosAct(key, JSONObject().put("type", "keyPress").put("key", norm).put("modifiers", JSONArray()), env(key)); return }
            if (trySendViaBinaryStream(key, RustDeviceStreamInput.Key(norm, down = true)) != BinarySendResult.NOT_STREAMING) return
            DevicePreviewLiveInput.encodePhoneRelayKeyInput(norm, isDown = true)?.let { dispatchPhoneRelayInput(key, it, env(key)) }
        }

        override suspend fun sendText(key: DevicePreviewKey, text: String) {
            if (text.isEmpty()) return
            val bounded = text.take(DevicePreviewLiveInput.MAX_ANDROID_TEXT_CHARS)
            if (isPhysicalIos(deviceOf(key))) {
                postPhysicalIosAct(key, JSONObject().put("type", "typeText").put("text", bounded), env(key)); return
            }
            if (trySendViaBinaryStream(key, RustDeviceStreamInput.Text(bounded)) != BinarySendResult.NOT_STREAMING) return
            for (ch in bounded) {
                val relay = DevicePreviewLiveInput.encodePhoneRelayKeyInput(ch.toString(), isDown = true) ?: continue
                if (!dispatchPhoneRelayInput(key, relay, env(key))) break
            }
        }

        override suspend fun releaseHid(key: DevicePreviewKey) {
            touchSynthesizer.clear(key)
            if (isPhysicalIos(deviceOf(key))) return
            if (trySendViaBinaryStream(key, RustDeviceStreamInput.ReleaseHid, surfaceNotice = false) != BinarySendResult.NOT_STREAMING) return
            dispatchPhoneRelayInput(key, DevicePreviewLiveInput.encodePhoneRelayReleaseHid(), env(key), surfaceNotice = false)
        }

        override suspend fun shutdown(key: DevicePreviewKey) {
            closeBinaryStream(key, "shutdown")
            val body = JSONObject().put("hostId", key.hostId).put("deviceId", key.deviceId).apply {
                deviceOf(key)?.platform?.let { put("platform", it.name.lowercase()) }
            }.toString()
            val res = liveRpc?.performDeviceHttpPost(env(key), "/api/device/shutdown", body)
                ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
            if (res is CoreValueResult.Failure) throw res.asDeviceError()
            refreshQuietly(env(key))
        }

        override suspend fun removeFromThread(key: DevicePreviewKey, threadId: String): Boolean {
            val envId = env(key)
            val body = JSONObject().put("threadId", HostScopedThreadId.parse(threadId).threadId).put("hostId", key.hostId).put("deviceId", key.deviceId)
            val res = liveRpc?.performDeviceHttpPost(envId, "/api/device/close", body.toString())
                ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
            if (res is CoreValueResult.Failure) {
                // Computers without this route keep Power off for virtual devices (phone_device_preview.rs).
                if (res.errorCode == DEVICE_ROUTE_MISSING) return false
                throw res.asDeviceError()
            }
            closeBinaryStream(key, "removed_from_thread")
            val machine = machine(envId)
            machine.devices.value?.let { all -> publishDevices(envId, all.filterNot { it.key == key && threadDevicePreviews(listOf(it), threadId).isNotEmpty() }) }
            refreshQuietly(envId)
            return true
        }

        override suspend fun retryHost(hostId: String) =
            postDeviceList(JSONObject().apply { hostId.takeIf { it.isNotBlank() }?.let { put("retryHostId", it) } }, boundEnvironmentId ?: lastConnectedEnvironmentId)

        override suspend fun inspectDeviceTools() = postDeviceList(JSONObject().put("inspectOnly", true), boundEnvironmentId ?: lastConnectedEnvironmentId)
    }

    private fun activeThreadFallback(envId: String?): String? =
        synchronized(connectionLock) { activeConnections.values.firstOrNull { !it.closed && (envId == null || it.environmentId == envId) }?.threadId }
            ?: lastConnectedThreadId?.takeIf { envId == null || environmentOf(it) == null || environmentOf(it) == envId }

    override fun retryLoad() {
        _loadError.value = null
        synchronized(streamLock) { streamAttempts.clear() }
        val conns = synchronized(connectionLock) { activeConnections.values.filterNot { it.closed } }
        if (conns.isNotEmpty()) { conns.forEach { it.viewModel.setLoadError(null); restartPollJob(it) }; return }
        activeViewModels.forEach { it.setLoadError(null) }
        val envId = lastConnectedEnvironmentId
        val scope = CoroutineScope(SupervisorJob() + (liveRpc?.liveViewDispatcher ?: Dispatchers.IO))
        scope.launch { try { refreshDevices(activeThreadFallback(envId), envId) } finally { scope.cancel() } }
    }

    private fun restartPollJob(conn: ActiveConnection) = synchronized(connectionLock) {
        if (conn.closed) return
        conn.pollJob?.cancel()
        conn.pollJob = conn.connScope.launch {
            if (!refreshDevices(conn.threadId, conn.environmentId)) {
                // The error stays with its Retry until [watchDevices] hears from the computer.
                machine(conn.environmentId ?: return@launch).devices.first { it != null }
            }
            while (isActive) {
                val snap = conn.viewModel.uiState.value
                val selected = snap.selected
                if (snap.isStreamMounted && selected != null) {
                    val gen = snap.streamGeneration
                    val binary = ensureBinaryStream(conn, selected, snap)
                    if (binary != null && binary.open) {
                        val wake = withTimeoutOrNull(HUB_STREAM_POLL_INTERVAL_MS) { conn.refreshSignal.receiveCatching() }
                        if (wake != null && wake.isClosed) break
                        continue
                    }
                    val targetEnv = conn.environmentId ?: resolveEnv(selected.key)
                    val httpRes = liveRpc?.fetchDeviceHttpBytes(targetEnv, screenshotPathFor(selected))
                        ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
                    val resolved = if (httpRes is CoreValueResult.Failure && httpRes.isUnavailable) {
                        fetchPhoneRelayFrame(targetEnv, selected.key) ?: httpRes
                    } else httpRes
                    val delayMs = when (resolved) {
                        is CoreValueResult.Failure -> {
                            conn.viewModel.onStreamError(selected.key, gen, resolved.deviceText(R.string.b26_device_no_picture))
                            // The device may be gone. The list knows, the picture does not.
                            machine(conn.environmentId).refreshNow.trySend(Unit)
                            physicalIosRetryDelayMs(conn.viewModel.uiState.value.consecutiveErrors)
                        }
                        is CoreValueResult.Success -> {
                            val bytes = resolved.value.first
                            if (bytes.isEmpty()) {
                                conn.viewModel.onStreamError(selected.key, gen, Wave11FText.Res(R.string.b26_device_no_picture))
                                physicalIosRetryDelayMs(conn.viewModel.uiState.value.consecutiveErrors)
                            } else {
                                val dims = parsePreviewImageDimensions(bytes)
                                if (dims != null) conn.viewModel.onScreenSize(dims.first, dims.second)
                                conn.viewModel.onFrame(selected.key, gen, bytes, dims?.first ?: 0, dims?.second ?: 0)
                                if (selected.capabilities.usesHubStream) HUB_STREAM_POLL_INTERVAL_MS else PHYSICAL_IOS_POLL_INTERVAL_MS
                            }
                        }
                    }
                    if (resolved is CoreValueResult.Success) {
                        val wake = withTimeoutOrNull(delayMs) { conn.refreshSignal.receiveCatching() }
                        if (wake != null && wake.isClosed) break
                    } else delay(delayMs)
                } else {
                    sweepOrphanedBinaryStreams("stream_unmounted")
                    delay(PHYSICAL_IOS_POLL_INTERVAL_MS)
                }
            }
        }
    }

    override fun connect(threadId: String, viewModel: DevicePreviewViewModel): AutoCloseable {
        val envId = HostScopedThreadId.parse(threadId).environmentId.ifBlank { null }
        if (envId != null) lastConnectedEnvironmentId = envId
        if (threadId.isNotBlank()) lastConnectedThreadId = threadId
        val connScope = CoroutineScope(SupervisorJob() + (liveRpc?.liveViewDispatcher ?: Dispatchers.IO))
        val conn = ActiveConnection(threadId, envId, viewModel, connScope)
        synchronized(connectionLock) {
            activeConnections[viewModel]?.let { it.closed = true; it.pollJob?.cancel(); it.connScope.cancel() }
            activeConnections[viewModel] = conn
            activeViewModels.add(viewModel)
        }
        restartPollJob(conn)
        envId?.let { machine(it).refreshNow.trySend(Unit) } // The watcher may be in its long pause.
        return AutoCloseable {
            synchronized(connectionLock) {
                conn.closed = true
                if (activeConnections[viewModel] === conn) { activeConnections.remove(viewModel); activeViewModels.remove(viewModel) }
                conn.pollJob?.cancel(); conn.pollJob = null; conn.refreshSignal.close()
            }
            viewModel.uiState.value.selectedKey?.let { touchSynthesizer.clear(it) }
            sweepOrphanedBinaryStreams("client_closed")
            if (activeViewModels.isEmpty()) synchronized(streamLock) { streamAttempts.clear() }
            connScope.cancel()
        }
    }

    /**
     * Keeps the list of the thread's computer current while the thread is on screen: devices are also opened, closed and
     * unplugged elsewhere, and no host tells a phone. The last list stays while the computer does not answer.
     */
    override fun watchDevices(threadId: String): AutoCloseable {
        val envId = environmentOf(threadId) ?: return AutoCloseable {}
        val machine = machine(envId)
        synchronized(machine) {
            machine.watched += threadId
            if (machine.watchJob != null) {
                machine.refreshNow.trySend(Unit)
            } else {
                val scope = CoroutineScope(SupervisorJob() + (liveRpc?.liveViewDispatcher ?: Dispatchers.IO))
                machine.watchJob = scope.launch {
                    // A computer that is back is asked at once, whatever the pause after its failures was.
                    coreClient.unwrapLiveCoreClient()?.runtime?.let { runtime ->
                        val back = runtime.fastRecovery.connections.map { it[runtime.resolveRouteTarget(envId)?.transportEnvironmentId ?: envId] }
                        launch { back.distinctUntilChanged().drop(1).collect { machine.refreshNow.trySend(Unit) } }
                    }
                    var first = true
                    var failures = 0
                    while (isActive) {
                        // A device screen that just opened loads the first list itself.
                        val screenLoads = first && machine.devices.value == null && machine.loadError.value == null &&
                            synchronized(connectionLock) { activeConnections.values.any { it.environmentId == envId } }
                        val answer = if (screenLoads) DeviceListAnswer.LISTED else refreshQuietly(envId)
                        first = false
                        failures = if (answer == DeviceListAnswer.FAILED) failures + 1 else 0
                        withTimeoutOrNull(devicePauseMs(machine, envId, answer, failures)) { machine.refreshNow.receive() }
                        // Each failed picture asks for the list. Once a second is enough.
                        delay(DEVICE_LIST_MIN_GAP_MS)
                    }
                }
            }
        }
        var open = true
        return AutoCloseable {
            synchronized(machine) {
                if (!open) return@AutoCloseable
                open = false
                machine.watched.remove(threadId)
                if (machine.watched.isEmpty()) { machine.watchJob?.cancel(); machine.watchJob = null }
            }
        }
    }

    override fun refreshDevices(threadId: String) {
        environmentOf(threadId)?.let { machine(it).refreshNow.trySend(Unit) }
    }

    private enum class DeviceListAnswer { LISTED, FAILED, NO_ROUTE }

    /** Often only while there is something to follow: a device in a thread on screen, or an open device screen. */
    private fun devicePauseMs(machine: MachineDevices, envId: String, answer: DeviceListAnswer, failures: Int): Long {
        val screenIsOpen = synchronized(connectionLock) { activeConnections.values.any { it.environmentId == envId } }
        val hasDevice = machine.devices.value?.let { all -> machine.watched.any { threadDevicePreviews(all, HostScopedThreadId.parse(it).threadId).isNotEmpty() } } == true
        return when {
            answer == DeviceListAnswer.NO_ROUTE -> DEVICE_LIST_RETRY_MS
            screenIsOpen || hasDevice -> DEVICE_LIST_INTERVAL_MS
            // A failure says nothing about devices. It is tried again soon, and less often while it goes on.
            answer == DeviceListAnswer.FAILED -> (DEVICE_LIST_INTERVAL_MS shl (failures - 1).coerceIn(0, 4)).coerceAtMost(DEVICE_LIST_IDLE_INTERVAL_MS)
            else -> DEVICE_LIST_IDLE_INTERVAL_MS
        }
    }

    /** A refresh nobody asked for: a failure leaves what is shown, and shows no error. */
    private suspend fun refreshQuietly(envId: String?): DeviceListAnswer {
        when (val res = liveRpc?.performDeviceHttpGet(envId, "/api/device/state")) {
            is CoreValueResult.Success -> applyStateResponse(res.value, activeThreadFallback(envId), envId)
            is CoreValueResult.Failure -> return if (res.errorCode == DEVICE_ROUTE_MISSING) DeviceListAnswer.NO_ROUTE else DeviceListAnswer.FAILED
            null -> return DeviceListAnswer.NO_ROUTE
        }
        return DeviceListAnswer.LISTED
    }

    private fun normalizeTouchToPictureSpace(key: DevicePreviewKey, selected: DevicePreview?, touch: DeviceInput.Touch): NormalizedDevicePoint {
        val raw = NormalizedDevicePoint(touch.x, touch.y)
        if (selected?.kind != DevicePreviewKind.IOS_SIMULATOR) return raw
        val st = matchingVms(key).firstOrNull()?.uiState?.value ?: return raw
        return unmapIosTouch(raw, st.orientation, st.screenWidth > 0 && st.screenHeight > 0 && st.screenWidth <= st.screenHeight)
    }

    private suspend fun fetchPhoneRelayFrame(envId: String?, key: DevicePreviewKey): CoreValueResult<Pair<ByteArray, String>>? {
        val res = liveRpc?.performLiveViewRpc(envId, "device_settings", DevicePreviewLiveInput.encodePhoneFrameRpcParams(key), "crq-${UUID.randomUUID()}")
            as? CoreValueResult.Success ?: return null
        return when (val p = DevicePreviewLiveInput.parsePhoneRelayFrameResponse(res.value, ::decodeBase64Strict)) {
            is DevicePreviewLiveInput.ParsedPhoneRelayFrame.Image -> CoreValueResult.Success(p.bytes to p.mimeType)
            is DevicePreviewLiveInput.ParsedPhoneRelayFrame.Unavailable -> CoreValueResult.Failure("Device screen is unavailable (${p.reason}).")
            null -> null
        }
    }

    private fun screenshotPathFor(d: DevicePreview): String {
        val id = urlEncodeSegment(d.deviceId)
        if (isPhysicalIos(d)) return "/api/device/physical-ios/$id/screenshot"
        val vendor = if (d.platform == DevicePlatform.ANDROID) "serve-emu" else "serve-sim"
        return "/api/device-hub/vendor/$vendor/api/screenshot?device=$id${if (d.hostId == "local") "&hostId=local" else ""}"
    }

    private suspend fun refreshDevices(fallbackThreadId: String?, envId: String?): Boolean {
        val res = liveRpc?.performDeviceHttpGet(envId, "/api/device/state")
            ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
        return when (res) {
            is CoreValueResult.Failure -> {
                val machine = machine(envId)
                val problem = res.deviceText(R.string.b26_device_list_failed)
                if (res.isUnavailable) {
                    val empty = DevicePreviewHostState()
                    machine.devices.value = null; machine.hostState.value = empty; machine.loadError.value = problem
                    _devices.value = null; _hostState.value = empty; _loadError.value = problem
                    viewModelsOf(envId).forEach { it.setHostState(empty); it.setLoadError(problem) }
                    false
                } else {
                    machine.loadError.value = problem
                    _loadError.value = problem; viewModelsOf(envId).forEach { it.setLoadError(problem) }; true
                }
            }
            is CoreValueResult.Success -> { applyStateResponse(res.value, fallbackThreadId, envId); true }
        }
    }

    private fun applyStateResponse(rawJson: String, fallbackThreadId: String?, envId: String?) {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return
        val payload = root.optJSONObject("deviceSettings") ?: root
        val parsedDevices = parseDevicePreviews(payload, fallbackThreadId)
        val parsedHostState = parseDevicePreviewHostState(payload)
        if (!envId.isNullOrBlank()) parsedDevices.forEach { environmentByDeviceKey[it.key] = envId }
        machine(envId).let { it.loadError.value = null; it.hostState.value = parsedHostState }
        if (isCurrentMachine(envId)) { _loadError.value = null; _hostState.value = parsedHostState }
        viewModelsOf(envId).forEach { it.setHostState(parsedHostState) }
        publishDevices(envId, parsedDevices)
    }

    private fun isCurrentMachine(envId: String?) = envId.isNullOrBlank() || lastConnectedEnvironmentId == null || envId == lastConnectedEnvironmentId

    private fun publishDevices(envId: String?, devices: List<DevicePreview>) {
        machine(envId).devices.value = devices
        if (isCurrentMachine(envId)) _devices.value = devices
        viewModelsOf(envId).forEach { it.setDevices(devices) }
    }
}
