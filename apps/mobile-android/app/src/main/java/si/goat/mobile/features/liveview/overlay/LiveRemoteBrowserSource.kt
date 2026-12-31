package si.goat.mobile.features.liveview.overlay

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.filter
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.liveview.LiveViewHostRpc
import java.net.URLEncoder
import java.util.Locale
import java.util.UUID
import java.util.concurrent.atomic.AtomicLong
import si.goat.mobile.features.liveview.devicepreview.DeviceHardwareButton
import si.goat.mobile.features.liveview.devicepreview.DeviceInput
import si.goat.mobile.features.liveview.devicepreview.DeviceTouchPhase
import kotlin.math.roundToInt
import si.goat.mobile.features.liveview.remotebrowser.LiveViewProblemException
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserClient
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserControlState
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserController
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserCursor
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserFrame
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserInput
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserKey
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserOpenResult
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSource
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSurface
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserTab
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserTabOwner
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserViewModel
import si.goat.mobile.features.liveview.remotebrowser.findActiveThreadAutomation
import si.goat.mobile.features.liveview.remotebrowser.normalizeRemoteBrowserController

/** No answer came, so there is nothing of the computer to quote. A refusal keeps the computer's own words. */
private fun CoreValueResult.Failure.asLiveViewError(): Exception =
    if (isUnavailable && errorCode == null) LiveViewProblemException(Wave11FText.Res(R.string.b26_live_unreachable), message) else IllegalStateException(message)

internal fun sanitizeControlReason(raw: String): String? =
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

/** Pictures a second the full view asks for. Above 10 a host may follow the page's own screencast, which can bring WebP. */
private const val FULL_VIEW_MAX_FPS = 60

/** How often a view without a picture asks for one. */
private const val RETRY_MS = 1_000L

/** Tells the streams of two views apart, also when one closes while the other opens. */
private val FEEDS = AtomicLong()

internal class LiveRemoteBrowserSource(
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
            if (res is CoreValueResult.Failure) throw res.asLiveViewError()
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
            if (res is CoreValueResult.Failure) throw res.asLiveViewError()
        }

        override suspend fun sendInput(
            threadId: String,
            surface: RemoteBrowserSurface,
            tabId: String?,
            generation: Long,
            input: RemoteBrowserInput,
        ) = sendEvent(threadId, surface, tabId, encodeLiveViewInputEvent(input))

        override suspend fun pressKey(
            threadId: String,
            surface: RemoteBrowserSurface,
            tabId: String?,
            generation: Long,
            key: RemoteBrowserKey,
        ) {
            sendEvent(threadId, surface, tabId, encodeLiveViewKeyEvent(key, isDown = true))
            sendEvent(threadId, surface, tabId, encodeLiveViewKeyEvent(key, isDown = false))
        }

        private suspend fun sendEvent(threadId: String, surface: RemoteBrowserSurface, tabId: String?, event: JSONObject) {
            val target = resolveTarget(threadId)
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
            if (res is CoreValueResult.Failure) throw res.asLiveViewError()
        }

        override suspend fun openAddress(
            threadId: String,
            tabId: String?,
            url: String,
        ): RemoteBrowserOpenResult = navigate(threadId, tabId, url, newTab = false)

        override suspend fun openNewTab(threadId: String, url: String): RemoteBrowserOpenResult =
            navigate(threadId, tabId = null, url, newTab = true)

        private suspend fun navigate(threadId: String, tabId: String?, url: String, newTab: Boolean): RemoteBrowserOpenResult {
            val target = resolveTarget(threadId)
            val params = JSONObject().apply {
                put("threadId", target.rawThreadId)
                put("url", url)
                target.machineRefJson?.let { put("machine", it) }
                tabId?.takeIf { it.isNotBlank() }?.let { put("tabId", it) }
                if (newTab) put("openNewTab", true)
            }
            val res = liveRpc?.performLiveViewRpc(
                target.transportEnvironmentId,
                "live_view_navigate",
                params,
                "crq-${UUID.randomUUID()}",
            ) ?: CoreValueResult.Failure("Live view host is unavailable.", isUnavailable = true)
            if (res is CoreValueResult.Failure) throw res.asLiveViewError()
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
            if (res is CoreValueResult.Failure) throw res.asLiveViewError()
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
            if (res is CoreValueResult.Failure) throw res.asLiveViewError()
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
        var subscribedTab: String? = null
        /** Counts the streams, and moves on when one ends. What an older one still brings must not touch the view any more. */
        var generation = 0L
        /** The stream ended with its socket, or its machine went away. */
        var isCut = false
        var closed = false
        val feedId = FEEDS.incrementAndGet()
        val wake = Channel<Unit>(Channel.CONFLATED)
        val connScope = CoroutineScope(SupervisorJob() + (liveRpc?.liveViewDispatcher ?: Dispatchers.IO))
        fun streamTab(tabId: String?): String? = if (surface == RemoteBrowserSurface.BROWSER) tabId?.trim()?.ifEmpty { null } else null
        fun wantedTab(): String? = streamTab(viewModel.uiState.value.selectedTabId)

        fun endStream(isClosing: Boolean = false) {
            val (listener, subId) = synchronized(subscriptionLock) {
                if (isClosing) closed = true
                generation += 1
                (frameListener to currentSubId).also { frameListener = null; currentSubId = null }
            }
            listener?.close()
            subId?.let { liveRpc?.unsubscribeLiveViewTopic(envId, it) }
        }

        /** Only one call at a time: first the opening of the view, then [keepStream]. */
        fun subscribeForTab(cleanTabId: String?): Boolean {
            endStream()
            val ownGeneration = synchronized(subscriptionLock) {
                if (closed) return false
                isCut = false
                subscribedTab = cleanTabId
                viewModel.onStreamStarts()
                generation
            }
            val tabSuffix = cleanTabId?.let { ":$it" }.orEmpty()
            // The full view and the thread's card can show one tab. Each has its own stream, at its own rate.
            val isFullView = surface == RemoteBrowserSurface.BROWSER && viewModel.followsTabs
            val stream = if (isFullView) "preview-full" else "preview"
            val scopeId = "$stream:$surfaceName:${target.transportEnvironmentId.orEmpty()}::${target.rawThreadId}$tabSuffix#$feedId"
            val params = JSONObject().apply {
                put("threadId", target.rawThreadId)
                put("surface", surfaceName)
                cleanTabId?.let { put("tabId", it) }
                target.machineRefJson?.let { put("machine", it) }
                if (isFullView) put("frameCap", JSONObject().put("maxFps", FULL_VIEW_MAX_FPS))
            }
            val assignedSubId = liveRpc?.subscribeLiveViewTopicWithId(
                scopeId = scopeId,
                environmentId = envId,
                topic = "subscribe_preview_frames",
                params = params,
            ) ?: return false
            val newListener = liveRpc?.registerPreviewFrameListener(assignedSubId) { root ->
                /** Under one lock with the end of the stream, so a picture that was still being read cannot come after it. */
                fun show(frame: RemoteBrowserFrame) = synchronized(subscriptionLock) {
                    // The person can have chosen another tab whose own stream has not started yet.
                    if (generation == ownGeneration) viewModel.onFrame(frame) { streamTab(it) == cleanTabId }
                }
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
                        show(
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
                                // A view of a selected tab goes on with its last picture when it opens again. One of the newest tab does not.
                                stream = if (cleanTabId == null && surface == RemoteBrowserSurface.BROWSER) (feedId shl 32) + ownGeneration else ownGeneration,
                            ),
                        )
                    }
                    "unavailable" -> {
                        val reason = event.optString("reason", "unavailable").ifBlank { "unavailable" }
                        if (reason == "disconnected") {
                            synchronized(subscriptionLock) {
                                if (generation != ownGeneration) return@registerPreviewFrameListener
                                generation += 1
                                isCut = true
                                viewModel.onDisconnected()
                            }
                            wake.trySend(Unit)
                        } else {
                            show(RemoteBrowserFrame.Unavailable(reason))
                        }
                    }
                }
            }
            synchronized(subscriptionLock) {
                currentSubId = assignedSubId
                frameListener = newListener
                if (!closed) return true
            }
            endStream()
            return false
        }

        fun isAway(): Boolean {
            val hosts = coreClient.workspace.value.hosts.filter { envId == null || it.id == envId }
            return hosts.isNotEmpty() && hosts.none { it.isOnline }
        }

        /**
         * Asks again whenever the view has no stream of the tab it shows. A connection can go and come back without a change that is seen
         * here, so while there is none it also looks by itself.
         */
        suspend fun keepStream() {
            while (true) {
                val tab = wantedTab()
                val change = merge(wake.receiveAsFlow(), viewModel.uiState.filter { streamTab(it.selectedTabId) != tab }.map { })
                val hasStream = synchronized(subscriptionLock) { currentSubId != null && !isCut && subscribedTab == tab }
                if (isAway()) {
                    endStream()
                    synchronized(subscriptionLock) {
                        if (!closed && viewModel.uiState.value.streamUnavailableReason != "disconnected") viewModel.onDisconnected()
                    }
                } else if (hasStream) {
                    change.first()
                    continue
                } else if (subscribeForTab(tab)) {
                    continue // The tab can have changed, or the socket gone, in the meantime.
                }
                withTimeoutOrNull(RETRY_MS) { change.first() }
            }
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

        fun followTabs(list: LiveBrowserTabs.State, pictureSaysGone: Boolean) {
            // A computer that lists nothing here, such as one without the desktop app, shows its page through the picture alone.
            if (list.named.isEmpty()) return
            val selected = viewModel.uiState.value.selectedTabId
            val known = list.known.map {
                RemoteBrowserTab(
                    tabId = it.tabId,
                    owner = it.owner,
                    url = if (it.owner == RemoteBrowserTabOwner.AGENT) it.url else null,
                )
            }
            // The list can still name a page nobody knows about, or miss one that closed while the phone was away. Then the picture knows.
            val uncertain = selected?.takeIf { id -> known.none { it.tabId == id } && (id !in list.named || list.open.any { it.tabId == id }) }
                ?.takeUnless { pictureSaysGone && known.isNotEmpty() }
            viewModel.onTabs(known + listOfNotNull(uncertain?.let { RemoteBrowserTab(it, RemoteBrowserTabOwner.OTHER) }), ownersReady = true)
        }

        if (!subscribeForTab(wantedTab())) viewModel.onFrame(RemoteBrowserFrame.Unavailable("disconnected"))
        connScope.launch { keepStream() }
        connScope.launch { coreClient.workspace.collect { wake.trySend(Unit) } }
        threadServices?.takeIf { viewModel.followsTabs }?.let { services ->
            val named = HostScopedThreadId.parse(threadId)
            connScope.launch {
                services.automationFeed(named.environmentId, named.threadId).collect { viewModel.setAgentStepRunning(findActiveThreadAutomation(it).active) }
            }
            // A relayed computer does not say this to the phone.
            if (envId != null && target.machineRefJson == null) connScope.launch { services.emergencyStopped(envId).collect(viewModel::setEmergencyStopped) }
            if (surface == RemoteBrowserSurface.BROWSER) {
                val pictureSaysGone = viewModel.uiState.map { it.streamUnavailableReason == "windowGone" }.distinctUntilChanged()
                connScope.launch { combine(services.liveTabs(envId.orEmpty(), target.rawThreadId), pictureSaysGone, ::Pair).collect { (list, gone) -> followTabs(list, gone) } }
            }
        }
        return AutoCloseable {
            connScope.cancel()
            endStream(isClosing = true)
            controlListener?.close()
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

private fun encodeLiveViewKeyEvent(key: RemoteBrowserKey, isDown: Boolean): JSONObject = JSONObject()
    .put("type", "key")
    .put("action", if (isDown) "down" else "up")
    .put("key", key.key)
    .put("code", key.key)
    .put("keyCode", key.keyCode)
    .put("modifiers", 0)

internal fun encodePhysicalIosActCommand(input: DeviceInput): JSONObject? = when (input) {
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

internal fun urlEncodeSegment(value: String): String =
    URLEncoder.encode(value, "UTF-8").replace("+", "%20")

/** Natural image size from PNG IHDR or JPEG SOF markers (mirrors RN parsePhysicalIosImageDimensions & iOS imageDimensions). */
