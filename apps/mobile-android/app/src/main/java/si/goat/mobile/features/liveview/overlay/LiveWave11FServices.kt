package si.goat.mobile.features.liveview.overlay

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
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.liveview.LiveViewHostRpc
import java.net.URLEncoder
import java.util.Collections
import java.util.Locale
import java.util.UUID
import si.goat.mobile.features.threads.find.HistoryHitSource
import si.goat.mobile.features.threads.find.HistorySearchClient
import si.goat.mobile.features.threads.find.HistorySearchHit
import si.goat.mobile.features.threads.find.HistorySearchRequest
import si.goat.mobile.features.threads.find.HistorySearchResult
import si.goat.mobile.features.threads.find.HistorySearchScope
import si.goat.mobile.features.liveview.devicepreview.DeviceHardwareButton
import si.goat.mobile.features.liveview.devicepreview.DeviceHostStatus
import si.goat.mobile.features.liveview.devicepreview.DeviceHostStatusEntry
import si.goat.mobile.features.liveview.devicepreview.DeviceHostSummary
import si.goat.mobile.features.liveview.devicepreview.DeviceInput
import si.goat.mobile.features.liveview.devicepreview.DevicePlatform
import si.goat.mobile.features.liveview.devicepreview.DevicePreview
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewClient
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewHostState
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewKey
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewSource
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewViewModel
import si.goat.mobile.features.liveview.devicepreview.DeviceToolVersion
import si.goat.mobile.features.liveview.devicepreview.DeviceToolVersions
import si.goat.mobile.features.liveview.devicepreview.DeviceTouchPhase
import si.goat.mobile.features.liveview.devicepreview.PHYSICAL_IOS_POLL_INTERVAL_MS
import si.goat.mobile.features.liveview.devicepreview.physicalIosRetryDelayMs
import kotlin.math.roundToInt
import si.goat.mobile.features.liveview.remotebrowser.AutomationActivity
import si.goat.mobile.features.liveview.remotebrowser.AutomationFeedEntry
import si.goat.mobile.features.liveview.remotebrowser.ComputerUseStopClient
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserClient
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserControlState
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserController
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserCursor
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserFrame
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserInput
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserOpenResult
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSource
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSurface
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserViewModel
import si.goat.mobile.features.liveview.remotebrowser.normalizeRemoteBrowserController
import si.goat.mobile.features.threads.board.BOARD_PLAN_CONFLICT_CODE
import si.goat.mobile.features.threads.board.BoardChannel
import si.goat.mobile.features.threads.board.BoardEvent
import si.goat.mobile.features.threads.board.BoardMembership
import si.goat.mobile.features.threads.board.BoardPlanInput
import si.goat.mobile.features.threads.board.BoardPlanView
import si.goat.mobile.features.threads.board.BoardPostInput
import si.goat.mobile.features.threads.board.BoardPostKind
import si.goat.mobile.features.threads.board.BoardReceiptState
import si.goat.mobile.features.threads.board.BoardRescueClient
import si.goat.mobile.features.threads.board.BoardRescueResult
import si.goat.mobile.features.threads.board.BoardSummaryMeta
import si.goat.mobile.features.threads.board.BoardWriteResult
import si.goat.mobile.features.threads.board.MobileWireBoardProjector
import si.goat.mobile.features.threads.board.ProjectedBoardUpdate
import si.goat.mobile.features.threads.board.ThreadBoardClient
import si.goat.mobile.features.threads.board.ThreadBoardViewModel
import si.goat.mobile.features.threads.board.advanceBoardReceipt
import si.goat.mobile.features.threads.board.boardNeedsYouCount
import si.goat.mobile.features.threads.board.projectBoardAttention
import si.goat.mobile.features.voice.HostVoiceWavTranscriber
import si.goat.mobile.features.voice.VoiceTranscriber
import java.util.concurrent.ConcurrentHashMap

/**
 * Live [Wave11FServices] backed by [GoatCoreClient] so `LiveGoatCoreClient` and
 * `CutoverGatedGoatCoreClient` expose `ThreadBrowserPreview`, `ThreadDevicePreview`,
 * `HistorySearchClient`, and `ComputerUseStopClient` instead of falling back to
 * [Wave11FServices.None].
 */
internal fun liveWave11FServices(coreClient: GoatCoreClient): Wave11FServices {
    val threadServices = LiveWave11FThreadServices(coreClient)
    val browserSource = LiveRemoteBrowserSource(coreClient, threadServices)
    val deviceSource = LiveDevicePreviewSource(coreClient)
    return Wave11FServices(
        remoteBrowserSource = browserSource,
        devicePreviewSource = deviceSource,
        thread = threadServices,
    )
}

private fun sanitizeControlReason(raw: String): String? =
    raw.filterNot { it.isISOControl() || it == '\u2028' || it == '\u2029' }
        .trim()
        .take(512)
        .ifEmpty { null }

private fun parseLiveViewControlReply(
    rawJson: String,
    fallbackThreadId: String,
    fallbackSurface: RemoteBrowserSurface,
    fallbackTabId: String?,
    defaultController: RemoteBrowserController = RemoteBrowserController.NONE,
    defaultCanOperate: Boolean = false,
): Pair<RemoteBrowserControlState, String?> {
    val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: JSONObject()
    val controlObj = root.optJSONObject("liveViewControl")
        ?: root.optJSONObject("value")?.optJSONObject("liveViewControl")
        ?: root.optJSONObject("control")
        ?: root
    val controllerRaw = controlObj.optString("controller", "").trim()
    val controller = if (controllerRaw.isNotEmpty()) {
        normalizeRemoteBrowserController(controllerRaw)
    } else {
        defaultController
    }
    val canOperate = if (controlObj.has("canOperate")) {
        controlObj.optBoolean("canOperate", defaultCanOperate)
    } else {
        controller == RemoteBrowserController.YOU || defaultCanOperate
    }
    val resolvedTabId = controlObj.optString("tabId", "").trim().ifEmpty { fallbackTabId }
    val openedTabId = root.optString("openedTabId", "").trim()
        .ifEmpty { controlObj.optString("openedTabId", "").trim() }
        .ifEmpty { resolvedTabId }
    val viewportWidth = if (controlObj.has("viewportWidth") && !controlObj.isNull("viewportWidth")) {
        controlObj.optInt("viewportWidth", 0).takeIf { it > 0 }
    } else {
        null
    }
    val viewportHeight = if (controlObj.has("viewportHeight") && !controlObj.isNull("viewportHeight")) {
        controlObj.optInt("viewportHeight", 0).takeIf { it > 0 }
    } else {
        null
    }
    val generation = controlObj.optLong("generation", 0L)
    return RemoteBrowserControlState(
        threadId = fallbackThreadId,
        surface = fallbackSurface,
        tabId = resolvedTabId,
        controller = controller,
        canOperate = canOperate,
        generation = generation,
        viewportWidth = viewportWidth,
        viewportHeight = viewportHeight,
    ) to openedTabId
}

private class LiveRemoteBrowserSource(
    private val coreClient: GoatCoreClient,
    private val threadServices: LiveWave11FThreadServices? = null,
) : RemoteBrowserSource {
    private val liveRpc: LiveViewHostRpc? get() = coreClient as? LiveViewHostRpc

    private fun resolveTarget(threadId: String): Wave11FRemoteTarget =
        decodeWave11FRemoteTarget(threadId, hosts = coreClient.workspace.value.hosts)

    override val client: RemoteBrowserClient = object : RemoteBrowserClient {
        override suspend fun takeControl(
            threadId: String,
            surface: RemoteBrowserSurface,
            tabId: String?,
        ): RemoteBrowserControlState {
            val target = resolveTarget(threadId)
            val params = JSONObject().apply {
                put("threadId", target.rawThreadId)
                put("surface", surface.name.lowercase(Locale.US))
                target.machineRefJson?.let { put("machine", it) }
                tabId?.takeIf { it.isNotBlank() }?.let { put("tabId", it) }
            }
            val res = liveRpc?.performLiveViewRpc(
                target.transportEnvironmentId,
                "live_view_take_control",
                params,
                "crq-${UUID.randomUUID()}",
            ) ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
            if (res is CoreValueResult.Failure) error(res.message)
            val (parsedControl, _) = parseLiveViewControlReply(
                rawJson = (res as CoreValueResult.Success).value,
                fallbackThreadId = threadId,
                fallbackSurface = surface,
                fallbackTabId = tabId,
                defaultController = RemoteBrowserController.YOU,
                defaultCanOperate = true,
            )
            return parsedControl
        }

        override suspend fun releaseControl(threadId: String, surface: RemoteBrowserSurface, tabId: String?) {
            val target = resolveTarget(threadId)
            val params = JSONObject().apply {
                put("threadId", target.rawThreadId)
                put("surface", surface.name.lowercase(Locale.US))
                target.machineRefJson?.let { put("machine", it) }
                tabId?.takeIf { it.isNotBlank() }?.let { put("tabId", it) }
            }
            val res = liveRpc?.performLiveViewRpc(
                target.transportEnvironmentId,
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
            val target = resolveTarget(threadId)
            val event = encodeLiveViewInputEvent(input)
            val params = JSONObject().apply {
                put("threadId", target.rawThreadId)
                put("surface", surface.name.lowercase(Locale.US))
                target.machineRefJson?.let { put("machine", it) }
                put("event", event)
                tabId?.takeIf { it.isNotBlank() }?.let { put("tabId", it) }
            }
            // P2-05 / S9-10: Rust ClientFrame::LiveViewInput has NO clientRequestId field; pass null.
            val res = liveRpc?.performLiveViewRpc(
                target.transportEnvironmentId,
                "live_view_input",
                params,
                null,
            ) ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
            if (res is CoreValueResult.Failure) error(res.message)
        }

        override suspend fun openAddress(
            threadId: String,
            tabId: String?,
            url: String,
        ): RemoteBrowserOpenResult {
            val target = resolveTarget(threadId)
            val params = JSONObject().apply {
                put("threadId", target.rawThreadId)
                put("url", url)
                target.machineRefJson?.let { put("machine", it) }
                tabId?.takeIf { it.isNotBlank() }?.let { put("tabId", it) }
            }
            val res = liveRpc?.performLiveViewRpc(
                target.transportEnvironmentId,
                "live_view_navigate",
                params,
                "crq-${UUID.randomUUID()}",
            ) ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
            if (res is CoreValueResult.Failure) error(res.message)
            val (control, openedTabId) = parseLiveViewControlReply(
                rawJson = (res as CoreValueResult.Success).value,
                fallbackThreadId = threadId,
                fallbackSurface = RemoteBrowserSurface.BROWSER,
                fallbackTabId = tabId,
            )
            if (!openedTabId.isNullOrBlank()) {
                threadServices?.recordBrowserTabOpen(
                    environmentId = target.transportEnvironmentId.orEmpty(),
                    threadId = target.rawThreadId,
                    tabId = openedTabId,
                    machine = target.remoteMachineName,
                )
            }
            return RemoteBrowserOpenResult(
                control = control,
                openedTabId = openedTabId,
            )
        }

        override suspend fun closeTab(threadId: String, tabId: String) {
            val target = resolveTarget(threadId)
            val cleanTabId = tabId.trim()
            if (cleanTabId.isEmpty()) return
            val params = JSONObject().apply {
                put("threadId", target.rawThreadId)
                put("tabId", cleanTabId)
                target.machineRefJson?.let { put("machine", it) }
            }
            val res = liveRpc?.performLiveViewRpc(
                target.transportEnvironmentId,
                "live_view_close_tab",
                params,
                "crq-${UUID.randomUUID()}",
            ) ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
            if (res is CoreValueResult.Failure) error(res.message)
            threadServices?.recordBrowserTabClosed(
                environmentId = target.transportEnvironmentId.orEmpty(),
                threadId = target.rawThreadId,
                tabId = cleanTabId,
            )
        }

        override suspend fun emergencyStop(threadId: String, surface: RemoteBrowserSurface, reason: String) {
            // P0-25 / S9-01: Dispatch canonical stop_computer_use (NOT stop_thread).
            val target = resolveTarget(threadId)
            val params = JSONObject().apply {
                sanitizeControlReason(reason)?.let { put("reason", it) }
                target.machineRefJson?.let { put("machine", it) }
            }
            val res = liveRpc?.performLiveViewRpc(
                target.transportEnvironmentId,
                "stop_computer_use",
                params,
                "crq-${UUID.randomUUID()}",
            ) ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
            if (res is CoreValueResult.Failure) error(res.message)
            threadServices?.clearAutomationFeed(target.transportEnvironmentId.orEmpty(), target.rawThreadId)
        }
    }

    override fun connect(threadId: String, viewModel: RemoteBrowserViewModel): AutoCloseable {
        val target = resolveTarget(threadId)
        val envId = target.transportEnvironmentId
        val surface = viewModel.uiState.value.control.surface
        val surfaceName = surface.name.lowercase(Locale.US)
        viewModel.setCapabilities(
            phoneMayOperate = true,
            hostAdvertisesControl = true,
            hostAdvertisesStop = true,
        )
        viewModel.setRemoteMachineName(target.remoteMachineName)

        val subscriptionLock = Any()
        var currentSubId: String? = null
        var frameListener: AutoCloseable? = null
        var closed = false

        fun subscribeForTab(tabId: String?): Boolean {
            val cleanTabId = if (surface == RemoteBrowserSurface.BROWSER) tabId?.trim()?.ifEmpty { null } else null
            val tabSuffix = cleanTabId?.let { ":$it" }.orEmpty()
            val scopeId = "preview:$surfaceName:${target.transportEnvironmentId.orEmpty()}::${target.rawThreadId}$tabSuffix"
            val params = JSONObject().apply {
                put("threadId", target.rawThreadId)
                put("surface", surfaceName)
                cleanTabId?.let { put("tabId", it) }
                target.machineRefJson?.let { put("machine", it) }
            }
            val oldListener: AutoCloseable?
            val oldSubId: String?
            synchronized(subscriptionLock) {
                if (closed) return false
                oldListener = frameListener
                frameListener = null
                oldSubId = currentSubId
                currentSubId = null
            }
            oldListener?.close()
            oldSubId?.let { liveRpc?.unsubscribeLiveViewTopic(envId, it) }

            val assignedSubId = liveRpc?.subscribeLiveViewTopicWithId(
                scopeId = scopeId,
                environmentId = envId,
                topic = "subscribe_preview_frames",
                params = params,
            ) ?: return false
            val newListener = liveRpc?.registerPreviewFrameListener(assignedSubId) { root ->
                val event = root.optJSONObject("event") ?: root
                when (event.optString("type", "").lowercase(Locale.US)) {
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
                        val cursorObj = event.optJSONObject("cursor") ?: event.optJSONObject("cursorState")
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
            var leakCleanup = false
            synchronized(subscriptionLock) {
                if (closed) {
                    leakCleanup = true
                } else {
                    currentSubId = assignedSubId
                    frameListener = newListener
                }
            }
            if (leakCleanup) {
                newListener?.close()
                liveRpc?.unsubscribeLiveViewTopic(envId, assignedSubId)
                return false
            }
            return true
        }

        val controlListener = liveRpc?.registerLiveViewControlListener(target.rawThreadId) { controlObj ->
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

        var activeTabId = viewModel.uiState.value.selectedTabId ?: viewModel.uiState.value.control.tabId
        val initialOk = subscribeForTab(activeTabId)
        val connScope = CoroutineScope(SupervisorJob() + (liveRpc?.liveViewDispatcher ?: Dispatchers.IO))
        if (!initialOk) {
            viewModel.onFrame(RemoteBrowserFrame.Unavailable("disconnected"))
            // S9-04: Recover from cold-start cutover / reconnect race once workspace reports online.
            connScope.launch {
                coreClient.workspace
                    .map { ws -> ws.hosts.any { (envId == null || it.id == envId) && it.isOnline } }
                    .distinctUntilChanged()
                    .collect { online ->
                        val needsSub = synchronized(subscriptionLock) { !closed && currentSubId == null }
                        if (online && needsSub) {
                            val tab = synchronized(subscriptionLock) { activeTabId }
                            subscribeForTab(viewModel.uiState.value.selectedTabId ?: tab)
                        }
                    }
            }
        }
        if (surface == RemoteBrowserSurface.BROWSER) {
            connScope.launch {
                viewModel.uiState
                    .map { it.selectedTabId }
                    .distinctUntilChanged()
                    .collect { nextTab ->
                        val changed = synchronized(subscriptionLock) {
                            if (closed || nextTab == activeTabId) false else {
                                activeTabId = nextTab
                                true
                            }
                        }
                        if (changed) {
                            subscribeForTab(nextTab)
                        }
                    }
            }
        }
        return AutoCloseable {
            connScope.cancel()
            val listenerToClose: AutoCloseable?
            val subToClose: String?
            synchronized(subscriptionLock) {
                closed = true
                listenerToClose = frameListener
                frameListener = null
                subToClose = currentSubId
                currentSubId = null
            }
            listenerToClose?.close()
            controlListener?.close()
            subToClose?.let { subId ->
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
    // AND-P0-4: Must start as null (unloaded) so DevicePreviewDestination never auto-closes on Frame 1
    // before /api/device/state responds.
    private val _devices = MutableStateFlow<List<DevicePreview>?>(null)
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
                // Rust `DeviceActionInput` (`crates/goat2-host-device/src/device/types.rs:487-600`) does not
                // define `tap`/`swipe`/`button` variants; simulator/emulator touch and hardware button input
                // requires the `serve-sim` / `serve-emu` WebSocket channel rather than `/api/device/action`.
                input is DeviceInput.Tap ||
                    input is DeviceInput.Touch ||
                    input is DeviceInput.Swipe ||
                    input is DeviceInput.Button -> {
                    throw UnsupportedOperationException(
                        "Simulator and emulator touch/button input requires the host device-hub stream.",
                    )
                }
                else -> return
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

internal class LiveWave11FThreadServices(
    private val coreClient: GoatCoreClient,
) : Wave11FThreadServices {
    private val liveRpc: LiveViewHostRpc? get() = coreClient as? LiveViewHostRpc
    private val browserTabFlows = ConcurrentHashMap<String, MutableStateFlow<List<Wave11FBrowserTab>>>()
    private val automationFlows = ConcurrentHashMap<String, MutableStateFlow<List<AutomationFeedEntry>>>()
    private val automationWatchStarted = ConcurrentHashMap.newKeySet<String>()
    private val computerUseEmergencyStoppedByEnv = ConcurrentHashMap<String, Boolean>()
    private val boardFlows = ConcurrentHashMap<String, MutableStateFlow<Wave11FBoardBinding?>>()
    private val boardBindingsById = ConcurrentHashMap<String, RustProjectedThreadBoardBinding>()
    private val boardDiscoveryStarted = ConcurrentHashMap.newKeySet<String>()
    private val frameListenerHandles = mutableListOf<AutoCloseable>()

    init {
        liveRpc?.let { rpc ->
            frameListenerHandles += rpc.registerBoardUpdateListener(::onBoardUpdateFrame)
            frameListenerHandles += rpc.registerBrowserTabOwnerListener(::onBrowserTabOwnerFrame)
            frameListenerHandles += rpc.registerComputerUseStateListener(::onComputerUseStateFrame)
        }
    }

    private fun threadFlowKey(environmentId: String, threadId: String): String {
        val rawTid = HostScopedThreadId.parse(threadId, environmentId).threadId
        return "${environmentId.trim()}::$rawTid"
    }

    override fun browserTabs(environmentId: String, threadId: String): StateFlow<List<Wave11FBrowserTab>> {
        val key = threadFlowKey(environmentId, threadId)
        // Rust hosts push `HostFrame::BrowserTabOwner` on the active `subscribe_thread` stream;
        // there is no separate `subscribe_browser_tab_owners` ClientFrame.
        return browserTabFlows.computeIfAbsent(key) { MutableStateFlow(emptyList()) }.asStateFlow()
    }

    override fun automationFeed(environmentId: String, threadId: String): StateFlow<List<AutomationFeedEntry>> {
        val key = threadFlowKey(environmentId, threadId)
        val flow = automationFlows.computeIfAbsent(key) { MutableStateFlow(emptyList()) }
        ensureAutomationThreadWatcher(key, environmentId, threadId, flow)
        return flow.asStateFlow()
    }

    private fun ensureAutomationThreadWatcher(
        flowKey: String,
        environmentId: String,
        threadId: String,
        flow: MutableStateFlow<List<AutomationFeedEntry>>,
    ) {
        if (!automationWatchStarted.add(flowKey)) return
        val scopedKey = if (environmentId.isNotBlank() && !threadId.contains("::")) {
            coreClient.threadKey(environmentId, threadId)
        } else {
            threadId
        }
        val dispatcher = liveRpc?.liveViewDispatcher ?: Dispatchers.IO
        val watchScope = CoroutineScope(SupervisorJob() + dispatcher)
        watchScope.launch {
            coreClient.observeThread(scopedKey).collect { detail ->
                val env = environmentId.trim()
                if (computerUseEmergencyStoppedByEnv[env] == true) {
                    flow.value = emptyList()
                    return@collect
                }
                flow.value = projectThreadAutomationFeed(detail, threadId)
            }
        }
    }

    internal fun recordBrowserTabOpen(environmentId: String, threadId: String, tabId: String, machine: String?) {
        val cleanTabId = tabId.trim()
        if (cleanTabId.isEmpty()) return
        val key = threadFlowKey(environmentId, threadId)
        val flow = browserTabFlows.computeIfAbsent(key) { MutableStateFlow(emptyList()) }
        val next = flow.value.filterNot { it.tabId == cleanTabId } + Wave11FBrowserTab(tabId = cleanTabId, machine = machine)
        flow.value = next
    }

    internal fun recordBrowserTabClosed(environmentId: String, threadId: String, tabId: String) {
        val cleanTabId = tabId.trim()
        if (cleanTabId.isEmpty()) return
        val key = threadFlowKey(environmentId, threadId)
        browserTabFlows[key]?.let { flow ->
            flow.value = flow.value.filterNot { it.tabId == cleanTabId }
        }
    }

    /** Applies a host `browser_tab_owner` frame into [browserTabFlows]. */
    internal fun onBrowserTabOwnerFrame(environmentId: String, root: JSONObject) {
        val threadId = root.optString("threadId", "").trim()
        val tabId = root.optString("tabId", "").trim()
        if (threadId.isEmpty() || tabId.isEmpty()) return
        val closed = root.optBoolean("closed", false)
        val machine = root.optJSONObject("machine")?.optString("name", "")?.trim()?.ifEmpty { null }
        if (closed) {
            recordBrowserTabClosed(environmentId, threadId, tabId)
        } else {
            recordBrowserTabOpen(environmentId, threadId, tabId, machine)
        }
    }

    /**
     * Applies host-wide Rust `HostFrame::ComputerUseState`
     * (`{ type: "computer_use_state", emergencyStopped: bool, reason?: string, stoppedAt?: u64 }`,
     * `crates/goat2-contracts/src/subscribe/host_frame_vcs_runtime.rs:383-405`).
     */
    internal fun onComputerUseStateFrame(environmentId: String, root: JSONObject) {
        val env = environmentId.trim()
        if (env.isEmpty()) return
        val emergencyStopped = root.optBoolean("emergencyStopped", false)
        computerUseEmergencyStoppedByEnv[env] = emergencyStopped
        if (emergencyStopped) {
            val prefix = "$env::"
            automationFlows.forEach { (key, flow) ->
                if (key.startsWith(prefix)) {
                    flow.value = emptyList()
                }
            }
        }
    }

    internal fun clearAutomationFeed(environmentId: String, threadId: String) {
        val key = threadFlowKey(environmentId, threadId)
        automationFlows[key]?.value = emptyList()
    }

    /** Dispatches an inbound `board_update` frame projected once via Rust `mobile_wire_ffi` (`RS-9`). */
    internal fun onBoardUpdateFrame(frame: JSONObject) {
        val projected = MobileWireBoardProjector.projectBoardUpdate(
            rawJson = frame.toString(),
            expectedMachineNodeId = null,
            enforceMachineScope = false,
        ) ?: return
        val boardId = projected.boardId.ifEmpty { frame.optString("boardId", "").trim() }
        if (boardId.isEmpty()) return
        for (binding in boardBindingsById.values) {
            if (binding.boardId == boardId && binding.remoteMachineNodeId == projected.machineNodeId) {
                binding.applyProjectedUpdate(projected)
            }
        }
    }

    override val computerUseStop: ComputerUseStopClient = ComputerUseStopClient { environmentId, machine, threadId, reason ->
        // P0-25 / S9-01: Dispatch canonical stop_computer_use (even when threadId is null).
        val rpc = liveRpc ?: return@ComputerUseStopClient
        val target = if (!threadId.isNullOrBlank()) {
            decodeWave11FRemoteTarget(threadId, fallbackEnvironmentId = environmentId, hosts = coreClient.workspace.value.hosts)
        } else {
            null
        }
        val transportEnv = target?.transportEnvironmentId ?: environmentId.trim().ifEmpty { null }
        val machineRef = target?.machineRefJson ?: machine?.takeIf { it.nodeId.isNotBlank() }?.let { m ->
            val node = m.nodeId.trim()
            val name = m.name.trim().ifEmpty { coreClient.workspace.value.hosts.firstOrNull { it.id == node }?.name ?: node }
            JSONObject().put("nodeId", node).put("name", name)
        }
        val params = JSONObject().apply {
            sanitizeControlReason(reason)?.let { put("reason", it) }
            machineRef?.let { put("machine", it) }
        }
        val res = rpc.performLiveViewRpc(
            transportEnv,
            "stop_computer_use",
            params,
            "crq-${UUID.randomUUID()}",
        )
        if (res is CoreValueResult.Failure) error(res.message)
        if (!threadId.isNullOrBlank()) {
            clearAutomationFeed(environmentId, threadId)
        }
    }

    override fun board(environmentId: String, threadId: String): StateFlow<Wave11FBoardBinding?> {
        val key = threadFlowKey(environmentId, threadId)
        val flow = boardFlows.computeIfAbsent(key) { MutableStateFlow(null) }
        if (flow.value == null && boardDiscoveryStarted.add(key)) {
            val rpc = liveRpc
            if (rpc != null) {
                val target = decodeWave11FRemoteTarget(
                    threadId = threadId,
                    fallbackEnvironmentId = environmentId,
                    hosts = coreClient.workspace.value.hosts,
                )
                val discoveryScope = CoroutineScope(SupervisorJob() + rpc.liveViewDispatcher)
                discoveryScope.launch {
                    try {
                        discoverBoardForThread(key, target, flow)
                    } finally {
                        if (flow.value == null) boardDiscoveryStarted.remove(key)
                        discoveryScope.cancel()
                    }
                }
            } else {
                boardDiscoveryStarted.remove(key)
            }
        }
        return flow.asStateFlow()
    }

    internal suspend fun discoverBoardForThread(
        flowKey: String,
        target: Wave11FRemoteTarget,
        flow: MutableStateFlow<Wave11FBoardBinding?>,
    ): Wave11FBoardBinding? {
        val rpc = liveRpc ?: return null
        val action = JSONObject()
            .put("action", "list_for_thread")
            .put("threadId", target.rawThreadId)
        val params = JSONObject().apply {
            put("action", action)
            target.machineRefJson?.let { put("machine", it) }
        }
        val res = rpc.performLiveViewRpc(
            target.transportEnvironmentId,
            "board_action",
            params,
            "crq-${UUID.randomUUID()}",
        )
        if (res !is CoreValueResult.Success) {
            boardDiscoveryStarted.remove(flowKey)
            return null
        }
        val root = runCatching { JSONObject(res.value) }.getOrNull() ?: return null
        val boardAction = root.optJSONObject("boardAction")
            ?: root.optJSONObject("value")?.optJSONObject("boardAction")
            ?: root
        val resultObj = boardAction.optJSONObject("result") ?: boardAction
        val boardsArr = resultObj.optJSONArray("boards")
        val firstBoard = boardsArr?.optJSONObject(0)
        val summaryObj = firstBoard?.optJSONObject("summary") ?: firstBoard
        val summaryMeta = MobileWireBoardProjector.decodeSummaryMeta(summaryObj)
        val boardId = summaryMeta?.boardId.orEmpty()
        if (boardId.isEmpty()) {
            boardDiscoveryStarted.remove(flowKey)
            return null
        }
        val bindingKey = "${target.transportEnvironmentId.orEmpty()}::${target.remoteNodeId.orEmpty()}::$boardId"
        val binding = boardBindingsById.computeIfAbsent(bindingKey) {
            RustProjectedThreadBoardBinding(
                boardId = boardId,
                coreClient = coreClient,
                target = target,
                initialSummary = summaryMeta,
            )
        }
        if (summaryMeta != null) {
            binding.applySummaryMeta(summaryMeta)
        }
        flow.value = binding
        return binding
    }

    override val historySearch: HistorySearchClient = HistorySearchClient { request: HistorySearchRequest ->
        val hosts = coreClient.workspace.value.hosts
        val hostNamesById = hosts.associate { it.id to it.name }
        val target = decodeWave11FRemoteTarget(request.threadId, hosts = hosts)
        val trimmedQuery = request.query.trim().take(200)
        if (trimmedQuery.codePointCount(0, trimmedQuery.length) < 2) {
            return@HistorySearchClient HistorySearchResult(hits = emptyList(), localOnly = false)
        }

        val rpc = liveRpc
        // P1-18: Wire real `find_in_thread` for single-thread scope first.
        if (request.scope == HistorySearchScope.THREAD && rpc != null && target.rawThreadId.isNotEmpty()) {
            val findParams = JSONObject().apply {
                put("threadId", target.rawThreadId)
                put("query", trimmedQuery)
                put("includeInherited", true)
                target.machineRefJson?.let { put("machine", it) }
            }
            val findRes = rpc.performLiveViewRpc(target.transportEnvironmentId, "find_in_thread", findParams, null)
            if (findRes is CoreValueResult.Success) {
                val parsedHits = parseFindInThreadHits(
                    rawJson = findRes.value,
                    requestThreadId = request.threadId,
                    target = target,
                    hostNamesById = hostNamesById,
                )
                if (parsedHits != null) {
                    return@HistorySearchClient HistorySearchResult(hits = parsedHits, localOnly = false)
                }
            }
        }

        // S2-08: Send explicit `scope` and `threadId` on `search_threads` and preserve `environmentId`/`hostName`.
        if (rpc != null) {
            val searchTargets = when (request.scope) {
                HistorySearchScope.THREAD, HistorySearchScope.SUBTREE ->
                    listOfNotNull(target.transportEnvironmentId ?: hosts.firstOrNull { it.isActive }?.id ?: hosts.firstOrNull()?.id)
                HistorySearchScope.ALL -> hosts.map { it.id }.distinct()
            }
            val collected = ArrayList<HistorySearchHit>()
            var anySuccess = false
            var localOnly = false
            val titles = coreClient.workspace.value.threads.associate {
                HostScopedThreadId.parse(it.id, it.environmentId).threadId to it.title
            }
            for (envId in searchTargets) {
                val params = JSONObject().apply {
                    put("query", trimmedQuery)
                    put("limit", 30)
                    put("scope", request.scope.wireValue)
                    if (request.scope == HistorySearchScope.THREAD || request.scope == HistorySearchScope.SUBTREE) {
                        put("threadId", target.rawThreadId)
                    }
                }
                val res = rpc.performLiveViewRpc(envId, "search_threads", params, "crq-${UUID.randomUUID()}")
                if (res !is CoreValueResult.Success) continue
                anySuccess = true
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: continue
                val wrapper = root.optJSONObject("searchThreads") ?: root
                if (wrapper.optBoolean("localOnly", false)) localOnly = true
                val arr = wrapper.optJSONArray("matches")
                    ?: wrapper.optJSONArray("hits")
                    ?: root.optJSONArray("matches")
                    ?: root.optJSONArray("hits")
                    ?: continue
                for (i in 0 until arr.length()) {
                    val h = arr.optJSONObject(i) ?: continue
                    val hitRawTid = h.optString("threadId", "").trim()
                    if (hitRawTid.isEmpty()) continue
                    val hitEnv = h.optString("host", "").trim().ifEmpty { envId }
                    val scopedTid = if (hitEnv == target.transportEnvironmentId) {
                        if (request.threadId.contains("::")) HostScopedThreadId.format(hitEnv, hitRawTid) else hitRawTid
                    } else {
                        HostScopedThreadId.format(hitEnv, hitRawTid)
                    }
                    collected.add(
                        HistorySearchHit(
                            threadId = scopedTid,
                            title = h.optString("title", "").trim().ifEmpty { titles[hitRawTid] ?: hitRawTid },
                            source = HistoryHitSource.fromWire(h.optString("source", "assistant")),
                            snippet = h.optString("snippet", ""),
                            messageId = h.optString("messageId", "").trim().ifEmpty { null },
                            messageCreatedAt = if (h.isNull("messageCreatedAt")) null else h.optString("messageCreatedAt", "").ifBlank { null },
                            hostName = hostNamesById[hitEnv],
                        ),
                    )
                }
            }
            if (anySuccess) {
                return@HistorySearchClient HistorySearchResult(hits = collected, localOnly = localOnly)
            }
        }

        // Fallback to GoatCoreClient.searchThreadMessages when LiveViewHostRpc is absent.
        val envs = hosts.map { it.id }
        val res = coreClient.searchThreadMessages(envs, request.query)
        when (res) {
            is CoreValueResult.Failure -> HistorySearchResult(hits = emptyList(), localOnly = true)
            is CoreValueResult.Success -> {
                val rawTarget = target.rawThreadId
                val titles = coreClient.workspace.value.threads.associate {
                    HostScopedThreadId.parse(it.id, it.environmentId).threadId to it.title
                }
                val hits = res.value
                    .filter { match ->
                        request.scope != HistorySearchScope.THREAD ||
                            HostScopedThreadId.parse(match.threadId, match.environmentId).threadId == rawTarget
                    }
                    .map { match ->
                        val parsed = HostScopedThreadId.parse(match.threadId, match.environmentId)
                        val scopedTid = if (parsed.environmentId.isNotEmpty() && request.threadId.contains("::")) {
                            HostScopedThreadId.format(parsed.environmentId, parsed.threadId)
                        } else {
                            match.threadId
                        }
                        HistorySearchHit(
                            threadId = scopedTid,
                            title = titles[parsed.threadId] ?: parsed.threadId,
                            source = HistoryHitSource.fromWire(match.source),
                            snippet = match.snippet,
                            messageId = match.messageId,
                            messageCreatedAt = match.messageCreatedAt,
                            hostName = hostNamesById[parsed.environmentId],
                        )
                    }
                HistorySearchResult(hits = hits, localOnly = false)
            }
        }
    }

    private fun parseFindInThreadHits(
        rawJson: String,
        requestThreadId: String,
        target: Wave11FRemoteTarget,
        hostNamesById: Map<String, String>,
    ): List<HistorySearchHit>? {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return null
        val wrapper = root.optJSONObject("threadFindMatches")
            ?: root.optJSONObject("findInThread")
            ?: root
        val arr = wrapper.optJSONArray("matches") ?: return null
        val threadSnap = coreClient.observeThread(requestThreadId).value
        val itemsById = threadSnap?.items.orEmpty().associateBy { it.id }
        val title = threadSnap?.title?.ifBlank { target.rawThreadId } ?: target.rawThreadId
        val hostName = target.remoteMachineName ?: target.transportEnvironmentId?.let { hostNamesById[it] }
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val m = arr.optJSONObject(i) ?: continue
                val entryId = m.optString("entryId", "").trim()
                if (entryId.isEmpty()) continue
                val item = itemsById[entryId]
                val source = when (item?.kind) {
                    si.goat.mobile.features.threads.ThreadMessageKind.USER -> HistoryHitSource.USER
                    else -> HistoryHitSource.ASSISTANT
                }
                val occurrence = m.optInt("occurrence", 0).coerceAtLeast(0)
                val snippet = m.optString("snippet", "").trim()
                    .ifEmpty { item?.body?.trim()?.take(180).orEmpty() }
                    .ifEmpty {
                        if (occurrence > 0) "Match #${occurrence + 1} in earlier message" else "Match in earlier message"
                    }
                val sourceThread = if (m.isNull("sourceThreadId")) null else m.optString("sourceThreadId", "").trim().ifEmpty { null }
                val hitThreadId = if (sourceThread != null && sourceThread != target.rawThreadId) {
                    target.transportEnvironmentId?.let { HostScopedThreadId.format(it, sourceThread) } ?: sourceThread
                } else {
                    requestThreadId
                }
                add(
                    HistorySearchHit(
                        threadId = hitThreadId,
                        title = title,
                        source = source,
                        snippet = snippet,
                        messageId = entryId,
                        messageCreatedAt = null,
                        hostName = hostName,
                    ),
                )
            }
        }
    }

    // S2-03 / P1-18: Wire host PCM16 WAV voice transcriber (`/api/voice/prewarm`, `/api/voice/transcribe`).
    override val voiceTranscriber: VoiceTranscriber = HostVoiceWavTranscriber(coreClient)
}

internal fun projectThreadAutomationFeed(
    detail: si.goat.mobile.features.threads.ThreadDetailSnapshot?,
    threadId: String,
): List<AutomationFeedEntry> {
    if (detail == null) return emptyList()
    val running = detail.items.mapNotNull { item ->
        val tool = item.toolCall ?: return@mapNotNull null
        if (tool.status != si.goat.mobile.features.threads.ToolCallStatus.RUNNING) return@mapNotNull null
        val lowerName = tool.toolName.lowercase(Locale.US)
        val lowerType = tool.itemType.lowercase(Locale.US)
        val isComputerUse = lowerName.contains("screen") ||
            lowerName.contains("computer_use") ||
            lowerName.contains("browser") ||
            lowerName.contains("desktop") ||
            lowerName.contains("phone") ||
            lowerName.contains("live_view") ||
            lowerType.contains("computer_use") ||
            lowerType.contains("screen")
        if (!isComputerUse) return@mapNotNull null
        val target = when {
            lowerName.contains("browser") || lowerName.contains("tab") -> "browser"
            lowerName.contains("phone") || lowerName.contains("device") -> "phone"
            else -> "desktop"
        }
        AutomationActivity(
            status = "running",
            computerUse = true,
            target = target,
            sourceThreadId = null,
            threadId = threadId,
        )
    }
    return if (running.isEmpty()) emptyList() else listOf(AutomationFeedEntry(activities = running))
}

private const val BOARD_RECONCILE_INTERVAL_MS = 4_000L

/**
 * Live `PAR-04` + `RS-9` [Wave11FBoardBinding] wired to `subscribe_board`, `unsubscribe_board`,
 * `board_action`, and Rust `mobile_wire_ffi` (`MobileWireBoardProjector.projectBoardReadResult` /
 * `projectBoardUpdate`).
 */
internal class RustProjectedThreadBoardBinding(
    override val boardId: String,
    private val coreClient: GoatCoreClient,
    private val target: Wave11FRemoteTarget,
    initialSummary: BoardSummaryMeta? = null,
    private val canWriteOverride: Boolean = true,
) : Wave11FBoardBinding {
    private data class Snapshot(
        val epoch: String? = null,
        val highWater: Long = 0L,
        val events: List<BoardEvent> = emptyList(),
        val receipts: Map<String, BoardReceiptState> = emptyMap(),
        val memberships: List<BoardMembership> = emptyList(),
        val channels: List<BoardChannel> = emptyList(),
        val plan: BoardPlanView = BoardPlanView(),
        val activeCount: Int = 0,
    ) {
        fun summary(): Wave11FBoardSummary {
            val attention = projectBoardAttention(events, receipts)
            return Wave11FBoardSummary(
                needsYou = boardNeedsYouCount(attention, events, memberships),
                active = activeCount.coerceAtLeast(memberships.count { it.active }),
            )
        }
    }

    private val liveRpc: LiveViewHostRpc? get() = coreClient as? LiveViewHostRpc
    private val lock = Any()
    private var snapshot = Snapshot(
        epoch = initialSummary?.epoch,
        highWater = initialSummary?.highWater ?: 0L,
        plan = BoardPlanView(
            readOnly = initialSummary?.readOnly ?: false,
            tombstoned = initialSummary?.tombstoned ?: false,
        ),
        activeCount = initialSummary?.activeMemberCount ?: 0,
    )
    @Volatile
    private var lastPushFrameAtMs: Long = 0L
    private val connectedViewModels = ConcurrentHashMap.newKeySet<ThreadBoardViewModel>()
    private val activeScopes = ConcurrentHashMap.newKeySet<CoroutineScope>()

    override val canWrite: Boolean
        get() = canWriteOverride && synchronized(lock) { !snapshot.plan.readOnly && !snapshot.plan.tombstoned }

    private val _summary = MutableStateFlow(snapshot.summary())
    override val summary: StateFlow<Wave11FBoardSummary> = _summary.asStateFlow()

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    private fun boardActionParams(actionBody: JSONObject): JSONObject = JSONObject().apply {
        put("action", actionBody)
        target.machineRefJson?.let { put("machine", it) }
    }

    private fun extractActionResult(rawJson: String): JSONObject {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: JSONObject()
        val boardAction = root.optJSONObject("boardAction")
            ?: root.optJSONObject("value")?.optJSONObject("boardAction")
            ?: root
        return boardAction.optJSONObject("result") ?: boardAction
    }

    internal val remoteMachineNodeId: String? get() = target.remoteNodeId

    private fun mapFailureToRefused(failure: CoreValueResult.Failure): BoardWriteResult.Refused {
        val errCode = failure.errorCode?.trim()?.lowercase(Locale.US).orEmpty()
        val lower = failure.message.lowercase(Locale.US)
        val code = when {
            errCode == BOARD_PLAN_CONFLICT_CODE || lower.contains("plan_conflict") -> BOARD_PLAN_CONFLICT_CODE
            errCode in setOf("forbidden", "permission_denied", "not_authorized") ||
                lower.contains("forbidden") || lower.contains("permission_denied") || lower.contains("not_authorized") -> "forbidden"
            errCode in setOf("read_only", "tombstoned") ||
                lower.contains("read_only") || lower.contains("tombstoned") -> "read_only"
            else -> "unavailable"
        }
        return BoardWriteResult.Refused(code = code, message = failure.message)
    }

    override val client: ThreadBoardClient = object : ThreadBoardClient {
        override suspend fun ack(boardId: String, eventId: String, state: BoardReceiptState): BoardWriteResult {
            val rpc = liveRpc ?: return BoardWriteResult.Refused("unavailable", "Host is not connected.")
            val action = JSONObject()
                .put("action", "ack")
                .put("input", JSONObject().put("boardId", boardId).put("eventId", eventId).put("state", state.name.lowercase(Locale.US)))
            return when (val res = rpc.performLiveViewRpc(target.transportEnvironmentId, "board_action", boardActionParams(action), freshCid())) {
                is CoreValueResult.Success -> {
                    synchronized(lock) {
                        val adv = advanceBoardReceipt(snapshot.receipts[eventId], state)
                        snapshot = snapshot.copy(receipts = snapshot.receipts + (eventId to adv))
                    }
                    pushSnapshotToViewModels()
                    BoardWriteResult.Ok
                }
                is CoreValueResult.Failure -> mapFailureToRefused(res)
            }
        }

        override suspend fun post(boardId: String, input: BoardPostInput, clientRequestId: String): BoardWriteResult {
            val rpc = liveRpc ?: return BoardWriteResult.Refused("unavailable", "Host is not connected.")
            val wireInput = JSONObject().apply {
                put("boardId", boardId)
                put("kind", if (input.kind == BoardPostKind.ANSWER) "answer" else "instruction")
                put("text", input.text)
                if (input.to.isNotEmpty()) put("to", JSONArray(input.to))
                input.replyTo?.takeIf { it.isNotBlank() }?.let { put("replyTo", it) }
                if (input.urgent) put("urgent", true)
                put("clientRequestId", clientRequestId)
                input.channel?.takeIf { it.isNotBlank() }?.let { put("channel", it) }
                input.outcomeId?.takeIf { it.isNotBlank() }?.let { put("outcomeId", it) }
            }
            val action = JSONObject().put("action", "post").put("input", wireInput)
            return when (val res = rpc.performLiveViewRpc(target.transportEnvironmentId, "board_action", boardActionParams(action), clientRequestId)) {
                is CoreValueResult.Success -> {
                    extractActionResult(res.value).optJSONObject("event")
                        ?.let(MobileWireBoardProjector::decodeEvent)
                        ?.let { posted ->
                            synchronized(lock) {
                                val nextEvents = (snapshot.events.filterNot { it.eventId == posted.eventId } + posted).sortedBy { it.seq }
                                snapshot = snapshot.copy(events = nextEvents, highWater = maxOf(snapshot.highWater, posted.seq))
                            }
                            pushSnapshotToViewModels()
                        }
                    BoardWriteResult.Ok
                }
                is CoreValueResult.Failure -> mapFailureToRefused(res)
            }
        }

        override suspend fun updatePlan(boardId: String, input: BoardPlanInput): BoardWriteResult {
            val rpc = liveRpc ?: return BoardWriteResult.Refused("unavailable", "Host is not connected.")
            val outcomesArr = JSONArray().apply {
                for (o in input.outcomes) {
                    put(JSONObject().apply {
                        put("id", o.id)
                        put("text", o.text)
                        o.channel?.takeIf { it.isNotBlank() }?.let { put("channel", it) }
                        if (o.members.isNotEmpty()) put("members", JSONArray(o.members))
                    })
                }
            }
            val wireInput = JSONObject().apply {
                put("boardId", boardId)
                put("expectedRevision", input.expectedRevision)
                input.goal?.let { g -> put("goal", JSONObject().put("title", g.title).put("line", g.line)) }
                put("outcomes", outcomesArr)
            }
            val action = JSONObject().put("action", "plan_update").put("input", wireInput)
            return when (val res = rpc.performLiveViewRpc(target.transportEnvironmentId, "board_action", boardActionParams(action), freshCid())) {
                is CoreValueResult.Success -> {
                    extractActionResult(res.value).optJSONObject("plan")?.let { updatedPlan ->
                        synchronized(lock) {
                            snapshot = snapshot.copy(
                                plan = MobileWireBoardProjector.decodePlan(
                                    updatedPlan,
                                    readOnly = snapshot.plan.readOnly,
                                    tombstoned = snapshot.plan.tombstoned,
                                ),
                            )
                        }
                        pushSnapshotToViewModels()
                    }
                    BoardWriteResult.Ok
                }
                is CoreValueResult.Failure -> mapFailureToRefused(res)
            }
        }

        override fun reload(boardId: String) {
            val scope = activeScopes.firstOrNull() ?: return
            scope.launch { loadAndSubscribe(connectedViewModels.toList()) }
        }
    }

    override val rescueClient: BoardRescueClient = object : BoardRescueClient {
        override suspend fun stop(threadId: String, runId: String): BoardRescueResult {
            val rawOrRemote = if (target.remoteNodeId != null && !threadId.startsWith("goat2-remote:")) {
                si.goat.mobile.features.threads.board.encodeRemoteMachineThreadId(target.remoteNodeId, threadId)
            } else {
                threadId
            }
            val scopedKey = target.transportEnvironmentId?.let { coreClient.threadKey(it, rawOrRemote) } ?: rawOrRemote
            return when (val res = coreClient.stopThreadRun(scopedKey)) {
                si.goat.mobile.core.auth.CoreActionResult.Accepted -> BoardRescueResult.Ok
                is si.goat.mobile.core.auth.CoreActionResult.QueuedOffline -> BoardRescueResult.Ok
                is si.goat.mobile.core.auth.CoreActionResult.Unavailable -> BoardRescueResult.Failure(res.reason)
                is si.goat.mobile.core.auth.CoreActionResult.Rejected -> BoardRescueResult.Failure(res.message)
            }
        }

        override suspend fun forceStop(threadId: String, runId: String): BoardRescueResult = stop(threadId, runId)
    }

    fun onBoardUpdateFrame(rawJson: String) {
        val update = MobileWireBoardProjector.projectBoardUpdate(
            rawJson = rawJson,
            expectedMachineNodeId = target.remoteNodeId,
            enforceMachineScope = true,
        ) ?: return
        applyProjectedUpdate(update)
    }

    internal fun applyProjectedUpdate(update: ProjectedBoardUpdate) {
        if (update.boardId.isNotEmpty() && update.boardId != boardId) return
        if (update.machineNodeId != target.remoteNodeId) return
        lastPushFrameAtMs = System.currentTimeMillis()
        var needsReload = false
        synchronized(lock) {
            when (update) {
                is ProjectedBoardUpdate.Event -> {
                    val nextEvents = (snapshot.events.filterNot { it.eventId == update.event.eventId } + update.event).sortedBy { it.seq }
                    val nextReceipts = if (update.isResolved) {
                        snapshot.receipts + (update.event.eventId to advanceBoardReceipt(snapshot.receipts[update.event.eventId], BoardReceiptState.RESOLVED))
                    } else {
                        snapshot.receipts
                    }
                    snapshot = snapshot.copy(
                        events = nextEvents,
                        receipts = nextReceipts,
                        highWater = maxOf(snapshot.highWater, update.event.seq),
                    )
                }
                is ProjectedBoardUpdate.Member -> {
                    val nextMembers = snapshot.memberships.filterNot { it.memberId == update.membership.memberId } + update.membership
                    snapshot = snapshot.copy(memberships = nextMembers, activeCount = nextMembers.count { it.active })
                }
                is ProjectedBoardUpdate.Receipt -> {
                    val adv = advanceBoardReceipt(snapshot.receipts[update.eventId], update.state)
                    snapshot = snapshot.copy(receipts = snapshot.receipts + (update.eventId to adv))
                }
                is ProjectedBoardUpdate.Plan -> {
                    snapshot = snapshot.copy(
                        plan = update.plan.copy(
                            readOnly = snapshot.plan.readOnly || update.plan.readOnly,
                            tombstoned = snapshot.plan.tombstoned || update.plan.tombstoned,
                        ),
                    )
                }
                is ProjectedBoardUpdate.Channels -> {
                    snapshot = snapshot.copy(channels = update.channels)
                }
                is ProjectedBoardUpdate.Summary -> {
                    snapshot = snapshot.copy(
                        epoch = update.epoch ?: snapshot.epoch,
                        highWater = maxOf(snapshot.highWater, update.highWater ?: 0L),
                        activeCount = update.activeMemberCount ?: snapshot.activeCount,
                        plan = snapshot.plan.copy(
                            readOnly = update.readOnly ?: snapshot.plan.readOnly,
                            tombstoned = update.tombstoned ?: snapshot.plan.tombstoned,
                        ),
                    )
                }
                is ProjectedBoardUpdate.Resync -> {
                    if (update.currentEpoch != null && update.currentEpoch != snapshot.epoch) {
                        // Epoch changed: drop stale old-epoch events/receipts/highWater immediately
                        // so subsequent loadSnapshotOnce & subscribe_board never merge old-epoch state.
                        snapshot = snapshot.copy(
                            epoch = update.currentEpoch,
                            highWater = 0L,
                            events = emptyList(),
                            receipts = emptyMap(),
                        )
                    }
                    needsReload = update.requiresFullReload
                }
                is ProjectedBoardUpdate.Unknown -> Unit
            }
        }
        if (needsReload) {
            activeScopes.firstOrNull()?.launch { loadAndSubscribe(connectedViewModels.toList()) }
        } else {
            pushSnapshotToViewModels()
        }
    }

    internal fun applySummaryMeta(meta: BoardSummaryMeta) {
        synchronized(lock) {
            snapshot = snapshot.copy(
                epoch = meta.epoch ?: snapshot.epoch,
                highWater = maxOf(snapshot.highWater, meta.highWater),
                activeCount = meta.activeMemberCount.coerceAtLeast(snapshot.memberships.count { it.active }),
                plan = snapshot.plan.copy(readOnly = meta.readOnly, tombstoned = meta.tombstoned),
            )
        }
        pushSnapshotToViewModels()
    }

    suspend fun loadSnapshotOnce(): Boolean {
        val rpc = liveRpc ?: return false
        val readAction = JSONObject().put("action", "read").put("input", JSONObject().put("boardId", boardId))
        val readRes = rpc.performLiveViewRpc(target.transportEnvironmentId, "board_action", boardActionParams(readAction), freshCid())
        if (readRes !is CoreValueResult.Success) {
            val errMsg = (readRes as? CoreValueResult.Failure)?.message ?: "Could not load board."
            connectedViewModels.forEach { it.applyError(message = errMsg, boardKnown = true) }
            return false
        }
        val readObj = extractActionResult(readRes.value)
        val projectedRead = MobileWireBoardProjector.projectBoardReadResult(readObj.toString())
        val existingSnap = synchronized(lock) { snapshot }
        val sameEpochAsExisting = projectedRead == null ||
            projectedRead.epoch == null ||
            existingSnap.epoch == null ||
            projectedRead.epoch == existingSnap.epoch

        val membersAction = JSONObject().put("action", "members").put("input", JSONObject().put("boardId", boardId).put("includeInactive", true))
        val membersRes = rpc.performLiveViewRpc(target.transportEnvironmentId, "board_action", boardActionParams(membersAction), freshCid())
        val memberships = if (membersRes is CoreValueResult.Success) {
            val mObj = extractActionResult(membersRes.value)
            MobileWireBoardProjector.decodeMemberships(mObj.optJSONArray("memberships") ?: mObj.optJSONArray("members"))
        } else if (sameEpochAsExisting && existingSnap.memberships.isNotEmpty()) {
            existingSnap.memberships
        } else {
            projectedRead?.members.orEmpty()
        }

        val planAction = JSONObject().put("action", "plan_read").put("input", JSONObject().put("boardId", boardId))
        val planRes = rpc.performLiveViewRpc(target.transportEnvironmentId, "board_action", boardActionParams(planAction), freshCid())
        val plan = if (planRes is CoreValueResult.Success) {
            val pObj = extractActionResult(planRes.value)
            MobileWireBoardProjector.decodePlan(pObj.optJSONObject("plan") ?: pObj, existingSnap.plan.readOnly, existingSnap.plan.tombstoned)
        } else if (sameEpochAsExisting) {
            existingSnap.plan
        } else {
            BoardPlanView(readOnly = existingSnap.plan.readOnly, tombstoned = existingSnap.plan.tombstoned)
        }

        val channelsAction = JSONObject().put("action", "channel").put("input", JSONObject().put("boardId", boardId).put("op", "list"))
        val channelsRes = rpc.performLiveViewRpc(target.transportEnvironmentId, "board_action", boardActionParams(channelsAction), freshCid())
        val channels = if (channelsRes is CoreValueResult.Success) {
            MobileWireBoardProjector.decodeChannels(extractActionResult(channelsRes.value).optJSONArray("channels"))
        } else if (sameEpochAsExisting) {
            existingSnap.channels
        } else {
            emptyList()
        }

        synchronized(lock) {
            val liveActive = memberships.count { it.active }
            val sameEpoch = projectedRead == null ||
                projectedRead.epoch == null ||
                snapshot.epoch == null ||
                projectedRead.epoch == snapshot.epoch
            val nextEvents = if (projectedRead != null) {
                if (sameEpoch) {
                    val newerPushEvents = snapshot.events.filter { it.seq > projectedRead.highWater }
                    val byId = LinkedHashMap<String, BoardEvent>(projectedRead.events.size + newerPushEvents.size)
                    for (ev in projectedRead.events) byId[ev.eventId] = ev
                    for (ev in newerPushEvents) byId[ev.eventId] = ev
                    byId.values.sortedBy { it.seq }
                } else {
                    projectedRead.events
                }
            } else {
                snapshot.events
            }
            val nextReceipts = if (projectedRead != null) {
                if (sameEpoch) {
                    val merged = LinkedHashMap<String, BoardReceiptState>(snapshot.receipts)
                    for ((evId, st) in projectedRead.receipts) {
                        merged[evId] = advanceBoardReceipt(merged[evId], st)
                    }
                    merged
                } else {
                    projectedRead.receipts
                }
            } else {
                snapshot.receipts
            }
            val nextHighWater = if (projectedRead != null && !sameEpoch) {
                maxOf(projectedRead.highWater, nextEvents.lastOrNull()?.seq ?: 0L)
            } else {
                maxOf(projectedRead?.highWater ?: 0L, nextEvents.lastOrNull()?.seq ?: 0L, snapshot.highWater)
            }
            snapshot = Snapshot(
                epoch = projectedRead?.epoch ?: snapshot.epoch,
                highWater = nextHighWater,
                events = nextEvents,
                receipts = nextReceipts,
                memberships = memberships,
                channels = channels,
                plan = plan.copy(
                    readOnly = snapshot.plan.readOnly || plan.readOnly,
                    tombstoned = snapshot.plan.tombstoned || plan.tombstoned,
                ),
                activeCount = if (memberships.isNotEmpty()) liveActive else existingSnap.activeCount,
            )
        }
        pushSnapshotToViewModels()
        return true
    }

    private suspend fun subscribeBoardOnHost() {
        val rpc = liveRpc ?: return
        val current = synchronized(lock) { snapshot }
        val params = JSONObject().apply {
            put("boardId", boardId)
            put("v2", true)
            if (current.epoch != null && current.highWater > 0L) {
                put("afterSeq", current.highWater)
                put("epoch", current.epoch)
            }
            target.machineRefJson?.let { put("machine", it) }
        }
        val res = rpc.performLiveViewRpc(target.transportEnvironmentId, "subscribe_board", params, null)
        if (res is CoreValueResult.Success) {
            val root = runCatching { JSONObject(res.value) }.getOrNull()
            val subObj = root?.optJSONObject("boardSubscription")
                ?: root?.optJSONObject("value")?.optJSONObject("boardSubscription")
                ?: root
            MobileWireBoardProjector.decodeSummaryMeta(subObj?.optJSONObject("summary"))?.let(::applySummaryMeta)
        }
    }

    private suspend fun unsubscribeBoardOnHost() {
        val rpc = liveRpc ?: return
        val params = JSONObject().apply {
            put("boardId", boardId)
            target.machineRefJson?.let { put("machine", it) }
        }
        rpc.performLiveViewRpc(target.transportEnvironmentId, "unsubscribe_board", params, null)
    }

    private suspend fun loadAndSubscribe(targets: List<ThreadBoardViewModel>) {
        targets.forEach { it.applyLoading() }
        val ok = try {
            loadSnapshotOnce()
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (t: Throwable) {
            targets.forEach { it.applyError(message = t.message ?: "Could not load board.", boardKnown = true) }
            false
        }
        if (ok) runCatching { subscribeBoardOnHost() }
    }

    private fun pushSnapshotToViewModels() {
        val snap = synchronized(lock) { snapshot }
        _summary.value = snap.summary()
        val titles = coreClient.workspace.value.threads.associate { t ->
            HostScopedThreadId.parse(t.id, t.environmentId).threadId to t.title
        }
        for (vm in connectedViewModels) {
            vm.applySnapshot(
                events = snap.events,
                receipts = snap.receipts,
                memberships = snap.memberships,
                activeCount = snap.activeCount,
                channels = snap.channels,
                threadTitles = titles,
                plan = snap.plan,
            )
        }
    }

    override fun connect(viewModel: ThreadBoardViewModel): AutoCloseable {
        connectedViewModels.add(viewModel)
        val dispatcher = liveRpc?.liveViewDispatcher ?: Dispatchers.IO
        val connScope = CoroutineScope(SupervisorJob() + dispatcher)
        activeScopes.add(connScope)
        val job: Job = connScope.launch {
            loadAndSubscribe(listOf(viewModel))
            while (isActive && connectedViewModels.isNotEmpty()) {
                delay(BOARD_RECONCILE_INTERVAL_MS)
                if (System.currentTimeMillis() - lastPushFrameAtMs >= BOARD_RECONCILE_INTERVAL_MS) {
                    runCatching { loadSnapshotOnce() }
                }
            }
        }
        return AutoCloseable {
            connectedViewModels.remove(viewModel)
            activeScopes.remove(connScope)
            job.cancel()
            val cleanupScope = CoroutineScope(SupervisorJob() + dispatcher)
            cleanupScope.launch {
                try {
                    if (connectedViewModels.isEmpty()) runCatching { unsubscribeBoardOnHost() }
                } finally {
                    cleanupScope.cancel()
                }
            }
            connScope.cancel()
        }
    }
}
