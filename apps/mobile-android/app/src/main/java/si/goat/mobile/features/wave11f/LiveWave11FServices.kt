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
import si.goat.mobile.features.devicepreview.DeviceInput
import si.goat.mobile.features.devicepreview.DevicePreview
import si.goat.mobile.features.devicepreview.DevicePreviewClient
import si.goat.mobile.features.devicepreview.DevicePreviewHostState
import si.goat.mobile.features.devicepreview.DevicePreviewKey
import si.goat.mobile.features.devicepreview.DevicePreviewSource
import si.goat.mobile.features.devicepreview.DevicePreviewViewModel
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
                tabId?.let { put("tabId", it) }
            }
            liveRpc?.performLiveViewRpc(parsed.environmentId.ifBlank { null }, "live_view_take_control", params, "crq-${UUID.randomUUID()}")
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
                tabId?.let { put("tabId", it) }
            }
            liveRpc?.performLiveViewRpc(parsed.environmentId.ifBlank { null }, "live_view_release_control", params, "crq-${UUID.randomUUID()}")
        }

        override suspend fun sendInput(
            threadId: String,
            surface: RemoteBrowserSurface,
            tabId: String?,
            generation: Long,
            input: RemoteBrowserInput,
        ) {
            val parsed = HostScopedThreadId.parse(threadId)
            val params = JSONObject().apply {
                put("threadId", parsed.threadId)
                put("surface", surface.name.lowercase())
                put("event", JSONObject().put("kind", input::class.simpleName.orEmpty()).put("generation", generation))
                tabId?.let { put("tabId", it) }
            }
            liveRpc?.performLiveViewRpc(parsed.environmentId.ifBlank { null }, "live_view_input", params, "crq-${UUID.randomUUID()}")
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
                tabId?.let { put("tabId", it) }
            }
            liveRpc?.performLiveViewRpc(parsed.environmentId.ifBlank { null }, "live_view_navigate", params, "crq-${UUID.randomUUID()}")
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
        liveRpc?.subscribeLiveViewTopic(
            scopeId = "preview:browser:${parsed.compositeId}",
            environmentId = parsed.environmentId.ifBlank { null },
            topic = "subscribe_preview_frames",
            params = JSONObject().put("threadId", parsed.threadId).put("surface", "browser"),
        )
        return AutoCloseable {}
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
            val params = JSONObject()
                .put("threadId", key.deviceId)
                .put("surface", "device")
                .put("event", JSONObject().put("kind", input::class.simpleName.orEmpty()))
            liveRpc?.performLiveViewRpc(null, "live_view_input", params, "crq-${UUID.randomUUID()}")
        }

        override suspend fun shutdown(key: DevicePreviewKey) {
            val params = JSONObject().put("request", JSONObject().put("op", "shutdown").put("deviceId", key.deviceId))
            liveRpc?.performLiveViewRpc(null, "device_settings", params, "crq-${UUID.randomUUID()}")
        }

        override suspend fun retryHost(hostId: String) {
            coreClient.reconnectNewTaskEnvironment(hostId)
        }

        override suspend fun inspectDeviceTools() {
            val params = JSONObject().put("request", JSONObject().put("op", "inspect_tools"))
            liveRpc?.performLiveViewRpc(null, "device_settings", params, "crq-${UUID.randomUUID()}")
        }
    }

    override fun retryLoad() {
        _loadError.value = null
    }

    override fun connect(threadId: String, viewModel: DevicePreviewViewModel): AutoCloseable {
        val parsed = HostScopedThreadId.parse(threadId)
        liveRpc?.subscribeLiveViewTopic(
            scopeId = "preview:device:${parsed.compositeId}",
            environmentId = parsed.environmentId.ifBlank { null },
            topic = "subscribe_preview_frames",
            params = JSONObject().put("threadId", parsed.threadId).put("surface", "device"),
        )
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
