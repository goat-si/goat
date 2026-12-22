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
import si.goat.mobile.core.ffi.*
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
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

internal fun parsePreviewImageDimensions(bytes: ByteArray): Pair<Int, Int>? =
    DevicePreviewLiveInput.parsePreviewImageDimensions(bytes)

private val DEVICE_ORIENTATION_CYCLE = listOf("portrait", "landscape_left", "portrait_upside_down", "landscape_right")
private const val SIMULATOR_STREAM_INPUT_NOTICE = "Simulator and emulator touch/button input requires the host device-hub stream."
private const val DEVICE_STREAM_SOCKET_PURPOSE = "device-stream"
private val PERMANENT_STREAM_CLOSE_CODES = setOf(404, 1002, 1003, 4401)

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

    // AND-P0-4: Start as null (unloaded) so DevicePreviewDestination never auto-closes on Frame 1.
    private val _devices = MutableStateFlow<List<DevicePreview>?>(null)
    private val _loadError = MutableStateFlow<String?>(null)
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
    override val loadError: StateFlow<String?> = _loadError.asStateFlow()
    override val hostState: StateFlow<DevicePreviewHostState> = _hostState.asStateFlow()

    private fun resolveEnv(key: DevicePreviewKey): String? = environmentByDeviceKey[key] ?: lastConnectedEnvironmentId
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

    private suspend fun postPhysicalIosAct(key: DevicePreviewKey, cmd: JSONObject) {
        val path = "/api/device/physical-ios/${urlEncodeSegment(key.deviceId)}/act"
        val res = liveRpc?.performDeviceHttpPost(resolveEnv(key), path, JSONObject().put("command", cmd).toString())
            ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
        if (res is CoreValueResult.Failure) error(res.message)
        triggerFrameRefresh(key)
    }

    private suspend fun postDeviceList(body: JSONObject) {
        val envId = lastConnectedEnvironmentId
        val res = liveRpc?.performDeviceHttpPost(envId, "/api/device/list", body.toString())
            ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
        when (res) {
            is CoreValueResult.Failure -> error(res.message)
            is CoreValueResult.Success -> applyStateResponse(res.value, activeThreadFallback(), envId)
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
                    val msg = err.message?.trim().takeIf { !it.isNullOrEmpty() } ?: SIMULATOR_STREAM_INPUT_NOTICE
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
        val envId = resolveEnv(selected.key) ?: conn.environmentId ?: return null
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

    private suspend fun dispatchPhoneRelayInput(key: DevicePreviewKey, relayInput: JSONObject, surfaceNotice: Boolean = true): Boolean {
        val res = liveRpc?.performLiveViewRpc(
            resolveEnv(key), "device_settings", DevicePreviewLiveInput.encodePhoneInputRpcParams(key, relayInput), "crq-${UUID.randomUUID()}",
        ) ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
        return when (res) {
            is CoreValueResult.Success -> { if (surfaceNotice) matchingVms(key).forEach { it.clearActionNotice() }; triggerFrameRefresh(key); true }
            is CoreValueResult.Failure -> {
                if (surfaceNotice) {
                    val msg = if (res.isUnavailable || DevicePreviewLiveInput.isStreamRelayUnavailableMessage(res.message)) SIMULATOR_STREAM_INPUT_NOTICE else res.message
                    matchingVms(key).forEach { it.onActionNotice(msg) }
                }
                false
            }
        }
    }

    override val client: DevicePreviewClient = object : DevicePreviewClient {
        override suspend fun sendInput(key: DevicePreviewKey, input: DeviceInput) {
            val selected = _devices.value.orEmpty().firstOrNull { it.key == key }
            if (isPhysicalIos(selected)) { encodePhysicalIosActCommand(input)?.let { postPhysicalIosAct(key, it) }; return }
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
                val res = liveRpc?.performDeviceHttpPost(resolveEnv(key), "/api/device/action", body)
                    ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
                if (res is CoreValueResult.Failure) { orientationByDeviceKey.replace(key, next, prev); error(res.message) }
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
            DevicePreviewLiveInput.encodePhoneRelayInput(effective, selected?.platform)?.let { dispatchPhoneRelayInput(key, it) }
        }

        override suspend fun sendKey(key: DevicePreviewKey, domKey: String, isDown: Boolean) {
            if (!isDown) return
            val selected = _devices.value.orEmpty().firstOrNull { it.key == key }
            val norm = DevicePreviewLiveInput.normalizeRelayKey(domKey) ?: return
            if (isPhysicalIos(selected)) { postPhysicalIosAct(key, JSONObject().put("type", "keyPress").put("key", norm).put("modifiers", JSONArray())); return }
            if (trySendViaBinaryStream(key, RustDeviceStreamInput.Key(norm, down = true)) != BinarySendResult.NOT_STREAMING) return
            DevicePreviewLiveInput.encodePhoneRelayKeyInput(norm, isDown = true)?.let { dispatchPhoneRelayInput(key, it) }
        }

        override suspend fun sendText(key: DevicePreviewKey, text: String) {
            if (text.isEmpty()) return
            val bounded = text.take(DevicePreviewLiveInput.MAX_ANDROID_TEXT_CHARS)
            if (isPhysicalIos(_devices.value.orEmpty().firstOrNull { it.key == key })) {
                postPhysicalIosAct(key, JSONObject().put("type", "typeText").put("text", bounded)); return
            }
            if (trySendViaBinaryStream(key, RustDeviceStreamInput.Text(bounded)) != BinarySendResult.NOT_STREAMING) return
            for (ch in bounded) {
                val relay = DevicePreviewLiveInput.encodePhoneRelayKeyInput(ch.toString(), isDown = true) ?: continue
                if (!dispatchPhoneRelayInput(key, relay)) break
            }
        }

        override suspend fun releaseHid(key: DevicePreviewKey) {
            touchSynthesizer.clear(key)
            if (isPhysicalIos(_devices.value.orEmpty().firstOrNull { it.key == key })) return
            if (trySendViaBinaryStream(key, RustDeviceStreamInput.ReleaseHid, surfaceNotice = false) != BinarySendResult.NOT_STREAMING) return
            dispatchPhoneRelayInput(key, DevicePreviewLiveInput.encodePhoneRelayReleaseHid(), surfaceNotice = false)
        }

        override suspend fun shutdown(key: DevicePreviewKey) {
            closeBinaryStream(key, "shutdown")
            val body = JSONObject().put("hostId", key.hostId).put("deviceId", key.deviceId).apply {
                _devices.value.orEmpty().firstOrNull { it.key == key }?.platform?.let { put("platform", it.name.lowercase()) }
            }.toString()
            val res = liveRpc?.performDeviceHttpPost(resolveEnv(key), "/api/device/shutdown", body)
                ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
            if (res is CoreValueResult.Failure) error(res.message)
        }

        override suspend fun retryHost(hostId: String) =
            postDeviceList(JSONObject().apply { hostId.takeIf { it.isNotBlank() }?.let { put("retryHostId", it) } })

        override suspend fun inspectDeviceTools() = postDeviceList(JSONObject().put("inspectOnly", true))
    }

    private fun activeThreadFallback(): String? =
        synchronized(connectionLock) { activeConnections.values.firstOrNull { !it.closed }?.threadId } ?: lastConnectedThreadId

    override fun retryLoad() {
        _loadError.value = null
        synchronized(streamLock) { streamAttempts.clear() }
        val conns = synchronized(connectionLock) { activeConnections.values.filterNot { it.closed } }
        if (conns.isNotEmpty()) { conns.forEach { it.viewModel.setLoadError(null); restartPollJob(it) }; return }
        activeViewModels.forEach { it.setLoadError(null) }
        val envId = lastConnectedEnvironmentId
        val scope = CoroutineScope(SupervisorJob() + (liveRpc?.liveViewDispatcher ?: Dispatchers.IO))
        scope.launch { try { refreshDevices(activeThreadFallback(), envId) } finally { scope.cancel() } }
    }

    private fun restartPollJob(conn: ActiveConnection) = synchronized(connectionLock) {
        if (conn.closed) return
        conn.pollJob?.cancel()
        conn.pollJob = conn.connScope.launch {
            if (!refreshDevices(conn.threadId, conn.environmentId)) return@launch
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
                    val targetEnv = resolveEnv(selected.key) ?: conn.environmentId
                    val httpRes = liveRpc?.fetchDeviceHttpBytes(targetEnv, screenshotPathFor(selected))
                        ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
                    val resolved = if (httpRes is CoreValueResult.Failure && httpRes.isUnavailable) {
                        fetchPhoneRelayFrame(targetEnv, selected.key) ?: httpRes
                    } else httpRes
                    val delayMs = when (resolved) {
                        is CoreValueResult.Failure -> {
                            conn.viewModel.onStreamError(selected.key, gen, resolved.message)
                            physicalIosRetryDelayMs(conn.viewModel.uiState.value.consecutiveErrors)
                        }
                        is CoreValueResult.Success -> {
                            val bytes = resolved.value.first
                            if (bytes.isEmpty()) {
                                conn.viewModel.onStreamError(selected.key, gen, "No device preview frame available.")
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
                if (res.isUnavailable) {
                    val empty = DevicePreviewHostState()
                    _devices.value = null; _hostState.value = empty; _loadError.value = res.message
                    activeViewModels.forEach { it.setHostState(empty); it.setLoadError(res.message) }
                    false
                } else {
                    _loadError.value = res.message; activeViewModels.forEach { it.setLoadError(res.message) }; true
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
        _loadError.value = null; _devices.value = parsedDevices; _hostState.value = parsedHostState
        activeViewModels.forEach { it.setHostState(parsedHostState); it.setDevices(parsedDevices) }
    }

    private fun parseDevicePreviews(payload: JSONObject, fallbackThreadId: String?): List<DevicePreview> {
        val hostLabels = buildMap {
            payload.optJSONArray("hosts")?.let { arr ->
                for (i in 0 until arr.length()) {
                    val h = arr.optJSONObject(i) ?: continue
                    val id = h.optString("id", "").trim(); val lbl = h.optString("label", h.optString("name", "")).trim()
                    if (id.isNotEmpty() && lbl.isNotEmpty()) put(id, lbl)
                }
            }
        }
        val devicesArr = payload.optJSONArray("devices")
        val records = buildMap {
            if (devicesArr != null) for (i in 0 until devicesArr.length()) {
                val d = devicesArr.optJSONObject(i) ?: continue
                val id = d.optString("deviceId", d.optString("id", "")).trim().ifEmpty { continue }
                put(d.optString("hostId", d.optString("environmentId", "local")).trim().ifEmpty { "local" } to id, d)
            }
        }
        val source = payload.optJSONArray("sessions")?.takeIf { it.length() > 0 } ?: devicesArr ?: payload.optJSONArray("previews") ?: return emptyList()
        return buildList(source.length()) {
            for (i in 0 until source.length()) {
                val o = source.optJSONObject(i) ?: continue
                val devId = o.optString("deviceId", o.optString("id", "")).trim().ifEmpty { continue }
                val hId = o.optString("hostId", o.optString("environmentId", "local")).trim().ifEmpty { "local" }
                val rec = records[hId to devId]
                val rawT = o.optString("threadId", "").trim()
                val tid = when {
                    rawT.isEmpty() -> fallbackThreadId.orEmpty()
                    rawT.contains("::") -> rawT
                    !fallbackThreadId.isNullOrBlank() && fallbackThreadId.contains("::") -> HostScopedThreadId.parse(fallbackThreadId).let { fb ->
                        if (fb.threadId == rawT) fallbackThreadId else if (fb.environmentId.isNotBlank()) HostScopedThreadId.format(fb.environmentId, rawT) else rawT
                    }
                    else -> rawT
                }
                val plat = if (o.optString("platform", rec?.optString("platform", "ios") ?: "ios").trim().equals("android", true)) DevicePlatform.ANDROID else DevicePlatform.IOS
                val phys = rec?.optBoolean("physical", rec.optBoolean("isPhysical", false)) ?: o.optBoolean("physical", o.optBoolean("isPhysical", false))
                add(
                    DevicePreview(
                        hId, devId, tid, plat, phys,
                        name = o.optString("name", rec?.optString("name", "") ?: "").trim().ifEmpty { null },
                        version = o.optString("version", rec?.optString("version", rec.optString("osVersion", "")) ?: "").trim().ifEmpty { null },
                        hostLabel = o.optString("hostLabel", hostLabels[hId].orEmpty()).trim().ifEmpty { null },
                        hasDeviceRecord = rec != null || o.optBoolean("hasDeviceRecord", true),
                    ),
                )
            }
        }
    }

    private fun parseDevicePreviewHostState(payload: JSONObject): DevicePreviewHostState {
        fun parseTool(o: JSONObject?): DeviceToolVersion = if (o == null) DeviceToolVersion("") else DeviceToolVersion(
            o.optString("requiredVersion", "").trim(),
            (o.optJSONArray("installedVersions") ?: JSONArray()).let { a -> buildList(a.length()) { for (i in 0 until a.length()) a.optString(i, "").trim().takeIf { it.isNotEmpty() }?.let(::add) } },
            o.optString("runningVersion", "").trim().ifEmpty { null },
        )
        val hosts = (payload.optJSONArray("hosts") ?: JSONArray()).let { arr ->
            buildList(arr.length()) {
                for (i in 0 until arr.length()) {
                    val h = arr.optJSONObject(i) ?: continue
                    val id = h.optString("id", "").trim().ifEmpty { continue }
                    val tools = h.optJSONObject("tools")?.let { DeviceToolVersions(parseTool(it.optJSONObject("hub")), parseTool(it.optJSONObject("agent"))) }
                    add(DeviceHostSummary(id, h.optString("label", h.optString("name", id)).trim().ifEmpty { id }, tools, h.optString("toolInspectionError", "").trim().ifEmpty { null }))
                }
            }
        }
        val statuses = buildMap {
            payload.optJSONObject("hostStatuses")?.let { obj ->
                val keys = obj.keys()
                while (keys.hasNext()) {
                    val k = keys.next(); val e = obj.optJSONObject(k) ?: continue
                    val st = when (e.optString("status", "").trim().lowercase()) {
                        "disabled" -> DeviceHostStatus.DISABLED; "installing" -> DeviceHostStatus.INSTALLING
                        "starting" -> DeviceHostStatus.STARTING; "ready" -> DeviceHostStatus.READY
                        "failed" -> DeviceHostStatus.FAILED; else -> DeviceHostStatus.IDLE
                    }
                    put(k, DeviceHostStatusEntry(st, e.optString("detail", "").trim().ifEmpty { null }))
                }
            }
        }
        return DevicePreviewHostState(payload.optBoolean("supportsHostRetry", false), payload.optBoolean("supportsToolInspection", false), hosts, statuses)
    }
}

private val BASE64_DECODE_TABLE = IntArray(128) { -1 }.apply {
    for (c in 'A'..'Z') this[c.code] = c.code - 'A'.code
    for (c in 'a'..'z') this[c.code] = c.code - 'a'.code + 26
    for (c in '0'..'9') this[c.code] = c.code - '0'.code + 52
    this['+'.code] = 62; this['-'.code] = 62; this['/'.code] = 63; this['_'.code] = 63
}

/** Pure-Kotlin RFC 4648 Base64 decoder (API 24+ safe without JDK Base64). */
internal fun decodeBase64Strict(raw: String): ByteArray? {
    val clean = if (raw.any(Char::isWhitespace)) raw.filterNot(Char::isWhitespace) else raw
    var n = clean.length
    while (n > 0 && clean[n - 1] == '=') n--
    if (n == 0 || n % 4 == 1) return null
    val t = BASE64_DECODE_TABLE; val out = ByteArray((n * 3) / 4); var o = 0; var i = 0
    while (i < n) {
        val v0 = clean[i].code.let { if (it < 128) t[it] else -1 }
        val v1 = if (i + 1 < n) clean[i + 1].code.let { if (it < 128) t[it] else -1 } else -1
        val v2 = if (i + 2 < n) clean[i + 2].code.let { if (it < 128) t[it] else -1 } else -2
        val v3 = if (i + 3 < n) clean[i + 3].code.let { if (it < 128) t[it] else -1 } else -2
        if (v0 < 0 || v1 < 0 || v2 == -1 || v3 == -1) return null
        val tri = (v0 shl 18) or (v1 shl 12) or ((if (v2 >= 0) v2 else 0) shl 6) or (if (v3 >= 0) v3 else 0)
        out[o++] = ((tri ushr 16) and 0xFF).toByte()
        if (v2 >= 0 && o < out.size) out[o++] = ((tri ushr 8) and 0xFF).toByte()
        if (v3 >= 0 && o < out.size) out[o++] = (tri and 0xFF).toByte()
        i += 4
    }
    return out
}
