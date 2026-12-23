package si.goat.mobile.preview.liveview

import java.net.URI
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserClient
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserControlState
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserController
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserCursor
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserFrame
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserInput
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserLiveAccess
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserOpenResult
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSource
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSurface
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserTab
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserTabOwner
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserViewModel
import si.goat.mobile.features.liveview.overlay.Wave11FBrowserTab

/**
 * In-memory [RemoteBrowserSource] for Preview mode. Serves 2 browser tabs and rendered JPEG page frames
 * exclusively for [PREVIEW_WAVE11F_THREAD_ID] (`thread-m3b`); other threads see no tabs so their browser
 * surfaces stay hidden or closed.
 */
internal class PreviewRemoteBrowserSource(
    private val onEmergencyStopThread: (String) -> Unit = {},
) : RemoteBrowserSource {

    private data class DemoTabState(
        val tabId: String,
        val owner: RemoteBrowserTabOwner,
        val history: MutableList<String>,
        var historyIndex: Int,
        var lastActionNote: String,
    ) {
        val currentUrl: String get() = history[historyIndex]
    }

    private data class Connection(
        val threadId: String,
        val viewModel: RemoteBrowserViewModel,
    )

    private val lock = Any()
    private val observerScope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
    private val connections = LinkedHashSet<Connection>()

    private var frameSeq = 0L
    private var controlGeneration = 1L
    private var activeSurface = RemoteBrowserSurface.BROWSER
    private var activeController = RemoteBrowserController.AGENT
    private var activeCanOperate = false
    private var activeTabId: String = DEMO_TAB_1_ID
    private var browserStopped = false
    private var desktopStopped = false

    private val tabStates: LinkedHashMap<String, DemoTabState> = linkedMapOf(
        DEMO_TAB_1_ID to DemoTabState(
            tabId = DEMO_TAB_1_ID,
            owner = RemoteBrowserTabOwner.AGENT,
            history = mutableListOf("https://example.com/"),
            historyIndex = 0,
            lastActionNote = "Tab 1 · Example Domain",
        ),
        DEMO_TAB_2_ID to DemoTabState(
            tabId = DEMO_TAB_2_ID,
            owner = RemoteBrowserTabOwner.AGENT,
            history = mutableListOf("https://goat.si/docs/android-preview"),
            historyIndex = 0,
            lastActionNote = "Tab 2 · GOAT Android Preview Docs",
        ),
    )

    private val _demoThreadTabs = MutableStateFlow(
        listOf(
            Wave11FBrowserTab(tabId = DEMO_TAB_1_ID, machine = PREVIEW_DEVICE_HOST_ID),
            Wave11FBrowserTab(tabId = DEMO_TAB_2_ID, machine = PREVIEW_DEVICE_HOST_ID),
        ),
    )
    val demoThreadTabs: StateFlow<List<Wave11FBrowserTab>> = _demoThreadTabs.asStateFlow()

    override val client: RemoteBrowserClient = object : RemoteBrowserClient {
        override suspend fun takeControl(
            threadId: String,
            surface: RemoteBrowserSurface,
            tabId: String?,
        ): RemoteBrowserControlState = synchronized(lock) {
            val resolvedTabId = resolveTabIdLocked(surface, tabId)
            controlGeneration += 1L
            activeSurface = surface
            activeController = RemoteBrowserController.YOU
            activeCanOperate = true
            if (resolvedTabId != null) activeTabId = resolvedTabId
            if (surface == RemoteBrowserSurface.BROWSER) browserStopped = false else desktopStopped = false
            buildControlStateLocked(threadId, surface, resolvedTabId)
        }

        override suspend fun releaseControl(
            threadId: String,
            surface: RemoteBrowserSurface,
            tabId: String?,
        ) {
            synchronized(lock) {
                controlGeneration += 1L
                activeController = RemoteBrowserController.NONE
                activeCanOperate = false
            }
        }

        override suspend fun sendInput(
            threadId: String,
            surface: RemoteBrowserSurface,
            tabId: String?,
            generation: Long,
            input: RemoteBrowserInput,
        ) {
            val frameToPush: Pair<String?, RemoteBrowserFrame.Image>? = synchronized(lock) {
                if (threadId != PREVIEW_WAVE11F_THREAD_ID) return@synchronized null
                val targetTabId = resolveTabIdLocked(surface, tabId) ?: DEMO_TAB_1_ID
                val tab = tabStates[targetTabId] ?: return@synchronized null
                applyInputToTab(tab, input)
                targetTabId to buildFrameLocked(tab)
            }
            if (frameToPush != null) {
                pushFrameToMatching(threadId, frameToPush.first, frameToPush.second)
            }
        }

        override suspend fun openAddress(
            threadId: String,
            tabId: String?,
            url: String,
        ): RemoteBrowserOpenResult {
            val (result, frame) = synchronized(lock) {
                val targetTabId = resolveTabIdLocked(RemoteBrowserSurface.BROWSER, tabId) ?: DEMO_TAB_1_ID
                val tab = tabStates[targetTabId]
                if (tab != null) {
                    while (tab.history.size > tab.historyIndex + 1) {
                        tab.history.removeAt(tab.history.lastIndex)
                    }
                    tab.history.add(url)
                    tab.historyIndex = tab.history.lastIndex
                    tab.lastActionNote = "Opened $url"
                }
                controlGeneration += 1L
                activeSurface = RemoteBrowserSurface.BROWSER
                activeController = RemoteBrowserController.YOU
                activeCanOperate = true
                activeTabId = targetTabId
                val control = buildControlStateLocked(threadId, RemoteBrowserSurface.BROWSER, targetTabId)
                val nextFrame = tab?.let { buildFrameLocked(it) }
                RemoteBrowserOpenResult(control = control, openedTabId = targetTabId) to nextFrame
            }
            if (frame != null && threadId == PREVIEW_WAVE11F_THREAD_ID) {
                pushFrameToMatching(threadId, result.openedTabId, frame)
            }
            return result
        }

        override suspend fun closeTab(threadId: String, tabId: String) {
            if (threadId != PREVIEW_WAVE11F_THREAD_ID) return
            val open = synchronized(lock) {
                tabStates.remove(tabId)
                activeTabId = activeTabId.takeIf { it in tabStates } ?: tabStates.keys.firstOrNull().orEmpty()
                connections.toList()
            }
            _demoThreadTabs.update { tabs -> tabs.filterNot { it.tabId == tabId } }
            val left = synchronized(lock) { tabStates.values.map { RemoteBrowserTab(it.tabId, it.owner) } }
            open.forEach { it.viewModel.onTabs(left, ownersReady = true) }
        }

        override suspend fun emergencyStop(
            threadId: String,
            surface: RemoteBrowserSurface,
            reason: String,
        ) {
            synchronized(lock) {
                controlGeneration += 1L
                activeController = RemoteBrowserController.NONE
                activeCanOperate = false
                if (surface == RemoteBrowserSurface.DESKTOP) {
                    desktopStopped = true
                } else {
                    browserStopped = true
                }
            }
            onEmergencyStopThread(threadId)
        }
    }

    override fun connect(threadId: String, viewModel: RemoteBrowserViewModel): AutoCloseable {
        viewModel.setCapabilities(
            phoneMayOperate = true,
            hostAdvertisesControl = true,
            hostAdvertisesStop = true,
        )
        viewModel.setLiveAccess(RemoteBrowserLiveAccess.CONTROL)
        viewModel.setRemoteMachineName(null)

        if (threadId != PREVIEW_WAVE11F_THREAD_ID) {
            viewModel.onTabs(emptyList(), ownersReady = true)
            return AutoCloseable {}
        }

        viewModel.setAgentStepRunning(true)
        val connection = Connection(threadId, viewModel)
        val initialTabs: List<RemoteBrowserTab>
        val initialControl: RemoteBrowserControlState
        val initialFrame: RemoteBrowserFrame.Image?
        synchronized(lock) {
            connections.add(connection)
            initialTabs = tabStates.values.map { RemoteBrowserTab(it.tabId, it.owner) }
            val surface = viewModel.uiState.value.control.surface
            val chosenTabId = viewModel.uiState.value.selectedTabId
                ?.takeIf { it in tabStates }
                ?: activeTabId
            initialControl = buildControlStateLocked(threadId, surface, chosenTabId)
            initialFrame = tabStates[chosenTabId]?.let { buildFrameLocked(it) }
        }

        viewModel.onTabs(initialTabs, ownersReady = true)
        viewModel.onControlState(initialControl)
        if (initialFrame != null) {
            viewModel.onFrame(initialFrame)
        }

        val tabObserver = observerScope.launch {
            viewModel.uiState
                .map { it.selectedTabId }
                .distinctUntilChanged()
                .drop(1)
                .collect { selected ->
                    if (selected == null) return@collect
                    val nextFrame = synchronized(lock) {
                        tabStates[selected]?.let { buildFrameLocked(it) }
                    }
                    if (nextFrame != null) {
                        viewModel.onFrame(nextFrame)
                    }
                }
        }

        return AutoCloseable {
            tabObserver.cancel()
            synchronized(lock) { connections.remove(connection) }
        }
    }

    private fun resolveTabIdLocked(surface: RemoteBrowserSurface, tabId: String?): String? {
        if (surface != RemoteBrowserSurface.BROWSER) return null
        if (tabId != null && tabId in tabStates) return tabId
        return activeTabId.takeIf { it in tabStates } ?: tabStates.keys.firstOrNull()
    }

    private fun buildControlStateLocked(
        threadId: String,
        surface: RemoteBrowserSurface,
        tabId: String?,
    ): RemoteBrowserControlState = RemoteBrowserControlState(
        threadId = threadId,
        surface = surface,
        tabId = if (surface == RemoteBrowserSurface.BROWSER) tabId else null,
        controller = activeController,
        canOperate = activeCanOperate,
        generation = controlGeneration,
        viewportWidth = PreviewDemoFrames.BROWSER_WIDTH,
        viewportHeight = PreviewDemoFrames.BROWSER_HEIGHT,
    )

    private fun applyInputToTab(tab: DemoTabState, input: RemoteBrowserInput) {
        when (input) {
            is RemoteBrowserInput.Mouse -> {
                if (input.action == RemoteBrowserInput.Mouse.Action.UP) {
                    tab.lastActionNote = "Clicked (${input.x}, ${input.y})"
                }
            }
            is RemoteBrowserInput.Wheel -> {
                tab.lastActionNote = "Scrolled (${input.deltaX.toInt()}, ${input.deltaY.toInt()})"
            }
            is RemoteBrowserInput.Text -> {
                tab.lastActionNote = "Typed: ${input.text.take(28)}"
            }
            RemoteBrowserInput.HistoryBack -> {
                if (tab.historyIndex > 0) {
                    tab.historyIndex -= 1
                }
                tab.lastActionNote = "Back to ${tab.currentUrl}"
            }
            RemoteBrowserInput.HistoryForward -> {
                if (tab.historyIndex < tab.history.lastIndex) {
                    tab.historyIndex += 1
                }
                tab.lastActionNote = "Forward to ${tab.currentUrl}"
            }
            RemoteBrowserInput.Reload -> {
                tab.lastActionNote = "Reloaded ${tab.currentUrl}"
            }
        }
    }

    private fun buildFrameLocked(tab: DemoTabState): RemoteBrowserFrame.Image {
        val nextSeq = ++frameSeq
        val url = tab.currentUrl
        val title = pageTitleForUrl(url)
        val subtitle = if (url.contains("example.com", ignoreCase = true)) {
            "This domain is for use in illustrative examples in documents."
        } else {
            "Live preview session on $PREVIEW_DEVICE_HOST_ID · ${tab.tabId}"
        }
        val bytes = PreviewDemoFrames.renderBrowserPageJpeg(
            url = url,
            title = title,
            subtitle = subtitle,
            footerNote = "${tab.lastActionNote} · frame #$nextSeq",
        )
        return RemoteBrowserFrame.Image(
            seq = nextSeq,
            width = PreviewDemoFrames.BROWSER_WIDTH,
            height = PreviewDemoFrames.BROWSER_HEIGHT,
            viewportWidth = PreviewDemoFrames.BROWSER_WIDTH,
            viewportHeight = PreviewDemoFrames.BROWSER_HEIGHT,
            mime = "image/jpeg",
            bytes = bytes,
            capturedAtMs = DEMO_BASE_EPOCH_MS + nextSeq * 100L,
            cursor = RemoteBrowserCursor(fx = 0.54, fy = 0.42, phase = "idle"),
        )
    }

    private fun pushFrameToMatching(threadId: String, tabId: String?, frame: RemoteBrowserFrame.Image) {
        val targets = synchronized(lock) { connections.filter { it.threadId == threadId } }
        targets.forEach { conn ->
            val currentTab = conn.viewModel.uiState.value.selectedTabId
            if (tabId == null || currentTab == null || currentTab == tabId) {
                conn.viewModel.onFrame(frame)
            }
        }
    }

    private fun pageTitleForUrl(url: String): String {
        val host = runCatching { URI(url).host }.getOrNull().orEmpty().lowercase()
        return when {
            host.isEmpty() || host.contains("example.com") -> "Example Domain"
            host.contains("goat.si") -> "GOAT 2 Documentation"
            else -> host
        }
    }

    internal companion object {
        const val DEMO_TAB_1_ID = "tab-demo-1"
        const val DEMO_TAB_2_ID = "tab-demo-2"
        private const val DEMO_BASE_EPOCH_MS = 1_700_000_900_000L
    }
}
