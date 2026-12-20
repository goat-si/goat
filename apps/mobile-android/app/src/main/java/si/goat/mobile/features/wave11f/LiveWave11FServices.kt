package si.goat.mobile.features.wave11f

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.json.JSONObject
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.HostScopedThreadId
import si.goat.mobile.core.LiveViewHostRpc
import java.util.UUID
import si.goat.mobile.features.conversationfind.HistoryHitSource
import si.goat.mobile.features.conversationfind.HistorySearchClient
import si.goat.mobile.features.conversationfind.HistorySearchHit
import si.goat.mobile.features.conversationfind.HistorySearchRequest
import si.goat.mobile.features.conversationfind.HistorySearchResult
import si.goat.mobile.features.devicepreview.DeviceHardwareButton
import si.goat.mobile.features.devicepreview.DeviceInput
import si.goat.mobile.features.devicepreview.DevicePreview
import si.goat.mobile.features.devicepreview.DevicePreviewClient
import si.goat.mobile.features.devicepreview.DevicePreviewHostState
import si.goat.mobile.features.devicepreview.DevicePreviewKey
import si.goat.mobile.features.devicepreview.DevicePreviewSource
import si.goat.mobile.features.devicepreview.DevicePreviewViewModel
import si.goat.mobile.features.devicepreview.DeviceTouchPhase
import kotlin.math.roundToInt
import si.goat.mobile.features.remotebrowser.AutomationFeedEntry
import si.goat.mobile.features.remotebrowser.ComputerUseStopClient
import si.goat.mobile.features.remotebrowser.RemoteBrowserClient
import si.goat.mobile.features.remotebrowser.RemoteBrowserControlState
import si.goat.mobile.features.remotebrowser.RemoteBrowserController
import si.goat.mobile.features.remotebrowser.RemoteBrowserInput
import si.goat.mobile.features.remotebrowser.RemoteBrowserOpenResult
import si.goat.mobile.features.remotebrowser.RemoteBrowserSource
import si.goat.mobile.features.remotebrowser.RemoteBrowserSurface
import si.goat.mobile.features.remotebrowser.RemoteBrowserViewModel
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
        val subscribed = liveRpc?.subscribeLiveViewTopic(
            scopeId = "preview:browser:${parsed.compositeId}",
            environmentId = envId,
            topic = "subscribe_preview_frames",
            params = JSONObject()
                .put("subId", subId)
                .put("threadId", parsed.threadId)
                .put("surface", "browser"),
        ) == true
        return AutoCloseable {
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

    override val devices: StateFlow<List<DevicePreview>?> = _devices.asStateFlow()
    override val loadError: StateFlow<String?> = _loadError.asStateFlow()
    override val hostState: StateFlow<DevicePreviewHostState> = _hostState.asStateFlow()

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
            liveRpc?.performLiveViewRpc(null, "device_settings", JSONObject().put("request", req), "crq-${UUID.randomUUID()}")
        }

        override suspend fun inspectDeviceTools() {
            val req = JSONObject().put("kind", "list").put("inspectOnly", true)
            val res = liveRpc?.performLiveViewRpc(null, "device_settings", JSONObject().put("request", req), "crq-${UUID.randomUUID()}")
                ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
            if (res is CoreValueResult.Failure) error(res.message)
        }
    }

    override fun retryLoad() {
        _loadError.value = null
    }

    override fun connect(threadId: String, viewModel: DevicePreviewViewModel): AutoCloseable {
        // Device previews use `device_settings` polling (`phoneFrame`), never `subscribe_preview_frames`
        // (which only accepts `surface: "desktop" | "browser"`).
        return AutoCloseable {}
    }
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
