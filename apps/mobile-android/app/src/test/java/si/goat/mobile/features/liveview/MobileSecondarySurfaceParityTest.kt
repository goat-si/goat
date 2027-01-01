package si.goat.mobile.features.liveview

import si.goat.mobile.features.threads.detail.ThreadHeaderAction
import si.goat.mobile.features.threads.detail.ThreadHeaderIcon
import si.goat.mobile.features.threads.detail.ThreadSideChatHeaderBudget
import si.goat.mobile.features.threads.detail.splitThreadHeaderPillActions
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.ffi.RustSideChatCard
import si.goat.mobile.core.ffi.RustSideChatState
import si.goat.mobile.features.liveview.overlay.BrowserFloatHiddenCards
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserClient
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserControlQueue
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserControlState
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserController
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserFrame
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserHostUrl
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserInput
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserLiveAccess
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserOpenResult
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSurface
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserTab
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserTabClosability
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserTabOwner
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserViewModel
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserViewportZoomState
import si.goat.mobile.features.threads.archivedSideChatIds
import si.goat.mobile.features.threads.detail.ThreadDraftEntry
import si.goat.mobile.features.threads.detail.ThreadDraftStore

/**
 * 1:1 Android parity & regression suite mirroring iOS `MobileSecondarySurfaceParityTests.swift`.
 * Covers Unified Close Grammar, Remote Browser UX redesign, and Side Chat UX redesign.
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class MobileSecondarySurfaceParityTest {

    private class FakeBrowserClient : RemoteBrowserClient {
        val closed = mutableListOf<String>()
        val openedUrls = mutableListOf<String>()
        var failTabId: String? = null

        override suspend fun takeControl(threadId: String, surface: RemoteBrowserSurface, tabId: String?) =
            RemoteBrowserControlState(threadId, surface, tabId, RemoteBrowserController.YOU, canOperate = true)

        override suspend fun releaseControl(threadId: String, surface: RemoteBrowserSurface, tabId: String?) = Unit

        override suspend fun sendInput(
            threadId: String,
            surface: RemoteBrowserSurface,
            tabId: String?,
            generation: Long,
            input: RemoteBrowserInput,
        ) = Unit

        override suspend fun openAddress(threadId: String, tabId: String?, url: String): RemoteBrowserOpenResult {
            openedUrls += url
            return RemoteBrowserOpenResult(
                RemoteBrowserControlState(threadId, RemoteBrowserSurface.BROWSER, tabId, RemoteBrowserController.YOU, canOperate = true),
            )
        }

        override suspend fun openNewTab(threadId: String, url: String): RemoteBrowserOpenResult {
            openedUrls += url
            return RemoteBrowserOpenResult(
                RemoteBrowserControlState(threadId, RemoteBrowserSurface.BROWSER, "tab-new", RemoteBrowserController.YOU, canOperate = true),
                openedTabId = "tab-new",
            )
        }

        override suspend fun closeTab(threadId: String, tabId: String) {
            if (failTabId == tabId) throw IllegalStateException("close failed for $tabId")
            closed += tabId
        }

        override suspend fun emergencyStop(threadId: String, surface: RemoteBrowserSurface, reason: String) = Unit
    }

    private fun browserTest(body: suspend TestScope.() -> Unit) = runTest {
        Dispatchers.setMain(UnconfinedTestDispatcher(testScheduler))
        try {
            body()
        } finally {
            Dispatchers.resetMain()
        }
    }

    private fun TestScope.makeVm(
        client: RemoteBrowserClient,
        tabId: String? = "tab-1",
        controller: RemoteBrowserController = RemoteBrowserController.AGENT,
    ) = RemoteBrowserViewModel(
        client = client,
        initialControl = RemoteBrowserControlState(
            "thr-1", RemoteBrowserSurface.BROWSER, tabId, controller,
            canOperate = controller == RemoteBrowserController.YOU,
        ),
        releaseScope = CoroutineScope(UnconfinedTestDispatcher(testScheduler)),
        controlQueue = RemoteBrowserControlQueue(),
        nowMs = { testScheduler.currentTime },
    )

    @Test
    fun remoteBrowserTabClosabilityTruthTableMatchesIos() {
        val tabs = listOf(
            RemoteBrowserTab("tab-agent", RemoteBrowserTabOwner.AGENT),
            RemoteBrowserTab("tab-person", RemoteBrowserTabOwner.PERSON),
            RemoteBrowserTab("tab-other", RemoteBrowserTabOwner.OTHER),
        )
        assertEquals(
            RemoteBrowserTabClosability.CLOSABLE,
            RemoteBrowserTabClosability.resolve(
                RemoteBrowserSurface.BROWSER, true, true, RemoteBrowserLiveAccess.CONTROL,
                "tab-agent", tabs, ownersReady = true, unavailableReason = null,
            ),
        )
        assertEquals(
            RemoteBrowserTabClosability.BLOCKED_PERSONAL_PC_TAB,
            RemoteBrowserTabClosability.resolve(
                RemoteBrowserSurface.BROWSER, true, true, RemoteBrowserLiveAccess.CONTROL,
                "tab-person", tabs, ownersReady = true, unavailableReason = null,
            ),
        )
        assertEquals(
            RemoteBrowserTabClosability.UNAVAILABLE,
            RemoteBrowserTabClosability.resolve(
                RemoteBrowserSurface.BROWSER, true, true, RemoteBrowserLiveAccess.CONTROL,
                "tab-other", tabs, ownersReady = true, unavailableReason = null,
            ),
        )
        assertEquals(
            RemoteBrowserTabClosability.CLOSABLE,
            RemoteBrowserTabClosability.resolve(
                RemoteBrowserSurface.BROWSER, true, true, RemoteBrowserLiveAccess.CONTROL,
                "tab-7", emptyList(), ownersReady = false, unavailableReason = null,
            ),
        )
        assertEquals(
            RemoteBrowserTabClosability.UNAVAILABLE,
            RemoteBrowserTabClosability.resolve(
                RemoteBrowserSurface.BROWSER, true, true, RemoteBrowserLiveAccess.CONTROL,
                "tab-missing", tabs, ownersReady = true, unavailableReason = null,
            ),
        )
        assertEquals(
            RemoteBrowserTabClosability.UNAVAILABLE,
            RemoteBrowserTabClosability.resolve(
                RemoteBrowserSurface.DESKTOP, true, true, RemoteBrowserLiveAccess.CONTROL,
                "tab-agent", tabs, ownersReady = true, unavailableReason = null,
            ),
        )
        assertEquals(
            RemoteBrowserTabClosability.UNAVAILABLE,
            RemoteBrowserTabClosability.resolve(
                RemoteBrowserSurface.BROWSER, true, true, RemoteBrowserLiveAccess.VIEW,
                "tab-agent", tabs, ownersReady = true, unavailableReason = null,
            ),
        )
        assertEquals(
            RemoteBrowserTabClosability.UNAVAILABLE,
            RemoteBrowserTabClosability.resolve(
                RemoteBrowserSurface.BROWSER, true, true, RemoteBrowserLiveAccess.CONTROL,
                "tab-agent", tabs, ownersReady = true, unavailableReason = "disconnected",
            ),
        )
    }

    @Test
    fun remoteBrowserHostUrlFormattingAndSafeExternalUrl() {
        assertEquals("example.com", RemoteBrowserHostUrl.displayHost("https://example.com/path?token=1"))
        assertEquals("localhost:3000", RemoteBrowserHostUrl.displayHost("http://localhost:3000/app"))
        assertEquals("trygoat.ai", RemoteBrowserHostUrl.displayHost("https://trygoat.ai:443/docs"))
        assertNull(RemoteBrowserHostUrl.displayHost("javascript:alert(1)"))
        assertNull(RemoteBrowserHostUrl.displayHost("   "))
        assertEquals("https://example.com/a", RemoteBrowserHostUrl.safeExternalUrl("https://example.com/a"))
        assertNull(RemoteBrowserHostUrl.safeExternalUrl("file:///etc/passwd"))
    }

    @Test
    fun closeAllAgentTabsSkipsPersonalTabsAndKeepsRemainingOpen() = browserTest {
        val client = FakeBrowserClient()
        val vm = makeVm(client, tabId = "tab-a1")
        vm.onTabs(
            listOf(
                RemoteBrowserTab("tab-a1", RemoteBrowserTabOwner.AGENT),
                RemoteBrowserTab("tab-a2", RemoteBrowserTabOwner.AGENT),
                RemoteBrowserTab("tab-pc", RemoteBrowserTabOwner.PERSON),
            ),
            ownersReady = true,
        )
        assertEquals(2, vm.uiState.value.agentTabs.size)
        assertEquals(RemoteBrowserTabClosability.CLOSABLE, vm.uiState.value.activeTabClosability)

        vm.closeAllAgentTabs()
        runCurrent()

        assertEquals(listOf("tab-a1", "tab-a2"), client.closed)
        assertEquals(listOf("tab-pc"), vm.uiState.value.tabs.map { it.tabId })
        assertEquals("tab-pc", vm.uiState.value.selectedTabId)
        assertEquals(RemoteBrowserTabClosability.BLOCKED_PERSONAL_PC_TAB, vm.uiState.value.activeTabClosability)
        assertTrue(vm.uiState.value.showsTabsSheetTrigger)
    }

    @Test
    fun closeAllAgentTabsPartialFailureAndAllClosedPaths() = browserTest {
        // 1. Partial failure sets errorMessage and keeps leaveRequested = false
        val partialClient = FakeBrowserClient().apply { failTabId = "tab-a2" }
        val partialVm = makeVm(partialClient, tabId = "tab-a1")
        partialVm.onTabs(
            listOf(
                RemoteBrowserTab("tab-a1", RemoteBrowserTabOwner.AGENT),
                RemoteBrowserTab("tab-a2", RemoteBrowserTabOwner.AGENT),
            ),
            ownersReady = true,
        )
        partialVm.closeAllAgentTabs()
        runCurrent()
        assertEquals(listOf("tab-a1"), partialClient.closed)
        assertEquals(listOf("tab-a2"), partialVm.uiState.value.tabs.map { it.tabId })
        assertTrue(partialVm.uiState.value.errorMessage != null)
        assertFalse(partialVm.uiState.value.leaveRequested)

        // 2. Closing all agent tabs with zero personal tabs sets leaveRequested = true
        val allClosedClient = FakeBrowserClient()
        val allClosedVm = makeVm(allClosedClient, tabId = "tab-a1")
        allClosedVm.onTabs(
            listOf(
                RemoteBrowserTab("tab-a1", RemoteBrowserTabOwner.AGENT),
                RemoteBrowserTab("tab-a2", RemoteBrowserTabOwner.AGENT),
            ),
            ownersReady = true,
        )
        allClosedVm.closeAllAgentTabs()
        runCurrent()
        assertTrue(allClosedVm.uiState.value.tabs.isEmpty())
        assertTrue(allClosedVm.uiState.value.leaveRequested)
        assertNull(allClosedVm.uiState.value.errorMessage)
    }

    @Test
    fun knownUrlTrackingInvalidatesOnHistoryTapAndAgentStep() = browserTest {
        val client = FakeBrowserClient()
        val vm = makeVm(client, tabId = "tab-1", controller = RemoteBrowserController.YOU)
        vm.onFrame(RemoteBrowserFrame.Image(seq = 1L, width = 960, height = 600, bytes = byteArrayOf(1, 2, 3)))
        assertNull(vm.uiState.value.activeTabDisplayHost)

        vm.updateAddress("https://trygoat.ai/docs")
        vm.submitAddress()
        runCurrent()
        assertEquals("trygoat.ai", vm.uiState.value.activeTabDisplayHost)

        vm.goBack()
        assertNull(vm.uiState.value.activeTabDisplayHost)

        vm.updateAddress("https://trygoat.ai/forward")
        vm.submitAddress()
        runCurrent()
        assertEquals("trygoat.ai", vm.uiState.value.activeTabDisplayHost)

        vm.goForward()
        assertNull(vm.uiState.value.activeTabDisplayHost)

        vm.updateAddress("http://localhost:3000/preview")
        vm.submitAddress()
        runCurrent()
        assertEquals("localhost:3000", vm.uiState.value.activeTabDisplayHost)

        vm.tap(100.0, 100.0, 390.0, 300.0)
        assertNull(vm.uiState.value.activeTabDisplayHost)

        vm.updateAddress("https://trygoat.ai/agent-step")
        vm.submitAddress()
        runCurrent()
        assertEquals("trygoat.ai", vm.uiState.value.activeTabDisplayHost)

        vm.setAgentStepRunning(true)
        assertNull(vm.uiState.value.activeTabDisplayHost)
    }

    @Test
    fun viewportZoomClampingDoubleTapAndInverseMappingMatchIos() {
        assertFalse(RemoteBrowserViewportZoomState.IDENTITY.showsResetChip)

        val zoomed = RemoteBrowserViewportZoomState.IDENTITY.toggledDoubleTap(200f, 150f, 400f, 300f)
        assertEquals(RemoteBrowserViewportZoomState.DOUBLE_TAP_SCALE, zoomed.scale, 0.001f)
        assertTrue(zoomed.showsResetChip)
        assertEquals("220%", zoomed.zoomPercentLabel)
        assertEquals(RemoteBrowserViewportZoomState.IDENTITY, zoomed.toggledDoubleTap(200f, 150f, 400f, 300f))

        val over = RemoteBrowserViewportZoomState.clamped(10f, 9999f, -9999f, 400f, 300f)
        assertEquals(4f, over.scale, 0.001f)
        assertEquals(600f, over.offsetX, 0.01f)
        assertEquals(-450f, over.offsetY, 0.01f)

        val state = RemoteBrowserViewportZoomState.clamped(2f, 40f, -20f, 400f, 300f)
        val (mappedX, mappedY) = state.inversePoint(340.0, 190.0, 400.0, 300.0)
        assertEquals(250.0, mappedX, 0.05)
        assertEquals(180.0, mappedY, 0.05)
    }

    @Test
    fun browserFloatHiddenCardsAreReversibleViaUnhideAll() {
        BrowserFloatHiddenCards.resetForTest()
        val key = "mac-1|thr-1"
        assertFalse(BrowserFloatHiddenCards.hasHiddenTabs(BrowserFloatHiddenCards.keys.value, key, listOf("tab-1")))

        BrowserFloatHiddenCards.hide(key, "tab-1")
        assertTrue(BrowserFloatHiddenCards.hasHiddenTabs(BrowserFloatHiddenCards.keys.value, key, listOf("tab-1", "tab-2")))
        assertFalse(BrowserFloatHiddenCards.hasHiddenTabs(BrowserFloatHiddenCards.keys.value, key, listOf("tab-2")))

        BrowserFloatHiddenCards.unhideAll(key)
        assertFalse(BrowserFloatHiddenCards.hasHiddenTabs(BrowserFloatHiddenCards.keys.value, key, listOf("tab-1", "tab-2")))
    }

    @Test
    fun archivedSideChatIdsMatchRustGoldenVectors() {
        val cards = listOf(
            RustSideChatCard("sc-open", "m1", "parent", false, true, 100L, RustSideChatState.IDLE, 500L),
            RustSideChatCard("sc-old", "m1", "parent", true, true, 100L, RustSideChatState.IDLE, 200L),
            RustSideChatCard("sc-new", "m1", "parent", true, true, 150L, RustSideChatState.IDLE, 400L),
            RustSideChatCard("sc-tie-a", "m1", "parent", true, true, 100L, RustSideChatState.IDLE, 300L),
            RustSideChatCard("sc-tie-b", "m1", "parent", true, true, 100L, RustSideChatState.IDLE, 300L),
            RustSideChatCard("sc-other-machine", "m2", "parent", true, true, 999L, RustSideChatState.IDLE, 999L),
            RustSideChatCard("sc-other-parent", "m1", "other", true, true, 999L, RustSideChatState.IDLE, 999L),
        )
        assertEquals(listOf("sc-new", "sc-tie-b", "sc-tie-a", "sc-old"), archivedSideChatIds("parent", "m1", cards))
        assertEquals(emptyList<String>(), archivedSideChatIds("   ", "m1", cards))
    }

    @Test
    fun sideChatDraftStorePreservesDraftAcrossCollapseAndReopen() {
        val store = ThreadDraftStore(persistence = null)
        val mainKey = "mac-1::thr-main"
        val sideKey = "mac-1::thr-side"
        store.put(mainKey, ThreadDraftEntry(draftText = "메인 스레드 초안"))
        store.put(sideKey, ThreadDraftEntry(draftText = "사이드 채팅에서 작성 중이던 메모"))
        // Collapsing back to main thread and reopening side chat keeps both drafts intact
        assertEquals("메인 스레드 초안", store.get(mainKey).draftText)
        assertEquals("사이드 채팅에서 작성 중이던 메모", store.get(sideKey).draftText)
    }

    @Test
    fun sideChatHeaderBudgetAdaptsToWidthAndFontScale() {
        assertFalse(ThreadSideChatHeaderBudget.showsLabeledFinish(320f, 1.0f))
        assertTrue(ThreadSideChatHeaderBudget.showsLabeledFinish(375f, 1.0f))
        assertTrue(ThreadSideChatHeaderBudget.showsLabeledFinish(411f, 1.0f))
        assertFalse(ThreadSideChatHeaderBudget.showsLabeledFinish(411f, 1.3f))

        val finishAction = ThreadHeaderAction(
            id = "side-chat-archive",
            accessibilityLabel = "사이드 채팅 끝내기 및 보관",
            icon = ThreadHeaderIcon.FINISH_SIDE_CHAT,
            onClick = {},
        )
        for (width in listOf(320f, 375f, 390f, 411f)) {
            for (scale in listOf(1.0f, 1.2f, 1.3f)) {
                val split = splitThreadHeaderPillActions(
                    actions = listOf(finishAction),
                    widthDp = width,
                    hasLeading = true,
                    hasMenu = true,
                    fontScale = scale,
                )
                assertEquals("width=$width scale=$scale keeps Finish inline", 1, split.visibleActions.size)
                assertTrue("width=$width scale=$scale has zero unexpected overflow", split.overflowActions.isEmpty())
            }
        }
        val thread = listOf(ThreadHeaderIcon.TERMINAL, ThreadHeaderIcon.FILES, ThreadHeaderIcon.GIT).map { ThreadHeaderAction(it.name, it.name, it, onClick = {}) }
        for (hasMenu in listOf(true, false)) {
            val split = splitThreadHeaderPillActions(thread, widthDp = 1024f, hasLeading = true, hasMenu = hasMenu)
            assertEquals("The menu is the second control", listOf("TERMINAL") to listOf("FILES", "GIT"), split.visibleActions.map { it.id } to split.overflowActions.map { it.id })
        }
    }

}
