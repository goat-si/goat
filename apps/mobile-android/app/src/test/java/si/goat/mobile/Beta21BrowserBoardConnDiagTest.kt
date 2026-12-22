package si.goat.mobile

import android.content.Context
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.Modifier
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.ComposeView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ApplicationProvider
import java.util.concurrent.locks.LockSupport
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowLooper
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.DirectFleetBoardUsageUniFfi
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.RustBoardApplyResult
import si.goat.mobile.core.ffi.RustBoardPatch
import si.goat.mobile.core.ffi.RustBoardProjectorHandle
import si.goat.mobile.core.ffi.RustBoardScope
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.MobileWireFfi
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.SupervisorHostState
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.liveview.overlay.Wave11FBoardBinding
import si.goat.mobile.features.liveview.overlay.Wave11FBrowserTab
import si.goat.mobile.features.liveview.overlay.Wave11FPreviewDockStrip
import si.goat.mobile.features.liveview.overlay.Wave11FServices
import si.goat.mobile.features.liveview.overlay.Wave11FText
import si.goat.mobile.features.liveview.overlay.Wave11FThreadServices
import si.goat.mobile.features.liveview.overlay.Wave11FThreadSurfaces
import si.goat.mobile.features.liveview.overlay.browserFloatCursorOffset
import si.goat.mobile.features.liveview.overlay.browserFloatSampleSize
import si.goat.mobile.features.liveview.remotebrowser.AutomationFeedEntry
import si.goat.mobile.features.liveview.remotebrowser.ComputerUseStopClient
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserClient
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserControlQueue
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
import si.goat.mobile.features.pairing.pairing.ConnectionHopResult
import si.goat.mobile.features.pairing.pairing.ConnectionPhase
import si.goat.mobile.features.pairing.pairing.HostConnectionFailure
import si.goat.mobile.features.pairing.pairing.LivePairingHost
import si.goat.mobile.features.pairing.pairing.SavedEnvironment
import si.goat.mobile.features.pairing.pairing.diagnoseHostConnection
import si.goat.mobile.features.threads.board.BoardAuthor
import si.goat.mobile.features.threads.board.BoardEvent
import si.goat.mobile.features.threads.board.BoardEventKind
import si.goat.mobile.features.threads.board.BoardPlanInput
import si.goat.mobile.features.threads.board.BoardPlanView
import si.goat.mobile.features.threads.board.BoardPostInput
import si.goat.mobile.features.threads.board.BoardReceiptState
import si.goat.mobile.features.threads.board.BoardWriteResult
import si.goat.mobile.features.threads.board.MobileWireBoardProjector
import si.goat.mobile.features.threads.board.ProjectedBoardUpdate
import si.goat.mobile.features.threads.board.ThreadBoardBody
import si.goat.mobile.features.threads.board.ThreadBoardClient
import si.goat.mobile.features.threads.board.ThreadBoardViewModel
import si.goat.mobile.features.threads.find.HistorySearchClient
import si.goat.mobile.features.voice.VoiceTranscriber
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator

/**
 * Android Beta .21 lane A14: close a browser tab (P2-97), the browser card's live picture (P2-98), the board's
 * "External content" mark (P2-93) and connection diagnosis details (P2-99).
 */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp")
class Beta21BrowserBoardConnDiagTest {

    // ---- P2-97: close a browser tab ----

    private class BrowserClient : RemoteBrowserClient {
        val closed = mutableListOf<Pair<String, String>>()
        val released = mutableListOf<String?>()
        var closeError: Throwable? = null
        var closeGate: CompletableDeferred<Unit>? = null

        override suspend fun takeControl(threadId: String, surface: RemoteBrowserSurface, tabId: String?) =
            RemoteBrowserControlState(threadId, surface, tabId, RemoteBrowserController.YOU, canOperate = true)

        override suspend fun releaseControl(threadId: String, surface: RemoteBrowserSurface, tabId: String?) {
            released += tabId
        }

        override suspend fun sendInput(
            threadId: String,
            surface: RemoteBrowserSurface,
            tabId: String?,
            generation: Long,
            input: RemoteBrowserInput,
        ) = Unit

        override suspend fun openAddress(threadId: String, tabId: String?, url: String) =
            RemoteBrowserOpenResult(RemoteBrowserControlState(threadId, RemoteBrowserSurface.BROWSER, tabId))

        override suspend fun closeTab(threadId: String, tabId: String) {
            closed += threadId to tabId
            closeGate?.await()
            closeError?.let { throw it }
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

    private fun TestScope.browserViewModel(
        client: RemoteBrowserClient,
        surface: RemoteBrowserSurface = RemoteBrowserSurface.BROWSER,
        tabId: String? = "tab-7",
        controller: RemoteBrowserController = RemoteBrowserController.AGENT,
        viewOnly: Boolean = false,
    ) = RemoteBrowserViewModel(
        client = client,
        initialControl = RemoteBrowserControlState(
            "thr-1", surface, tabId, controller, canOperate = controller == RemoteBrowserController.YOU,
        ),
        releaseScope = CoroutineScope(UnconfinedTestDispatcher(testScheduler)),
        controlQueue = RemoteBrowserControlQueue(),
        nowMs = { testScheduler.currentTime },
        viewOnly = viewOnly,
    )

    private fun image(seq: Long) = RemoteBrowserFrame.Image(seq = seq, width = 960, height = 600, bytes = byteArrayOf(1, 2, 3))

    /** A live host never pushes a tab list into the view model, so the open tab is the only one it knows. */
    @Test
    fun closesTheOpenTabWhenTheHostPushedNoTabList() = browserTest {
        val client = BrowserClient()
        val vm = browserViewModel(client)
        vm.onFrame(image(1L))
        assertTrue(vm.uiState.value.canCloseTab)

        vm.closeTab("tab-7")
        runCurrent()

        assertEquals(listOf("thr-1" to "tab-7"), client.closed)
        assertEquals("windowGone", vm.uiState.value.unavailableReason)
        assertNull(vm.uiState.value.frame)
        assertFalse("a closed tab offers no second close", vm.uiState.value.canCloseTab)

        vm.onFrame(image(2L))
        assertEquals("a late frame of the closed tab stays hidden", "windowGone", vm.uiState.value.unavailableReason)
        assertNull(vm.uiState.value.frame)
    }

    @Test
    fun refusedCloseKeepsTheTabThePictureAndThePhonesControl() = browserTest {
        val client = BrowserClient().apply { closeError = IllegalStateException("The tab stays open.") }
        val vm = browserViewModel(client, controller = RemoteBrowserController.YOU)
        vm.onFrame(image(1L))

        vm.closeTab("tab-7")
        runCurrent()

        val state = vm.uiState.value
        assertEquals(Wave11FText.Raw("The tab stays open."), state.errorMessage)
        assertNull(state.unavailableReason)
        assertNotNull(state.frame)
        assertTrue("the host refused, so the phone keeps control", state.hasControlLease)
        assertTrue(client.released.isEmpty())
        assertTrue("the person can try again", state.canCloseTab)

        client.closeError = IllegalStateException("")
        vm.closeTab("tab-7")
        runCurrent()
        assertEquals(Wave11FText.Res(R.string.b21_a14_close_tab_failed), vm.uiState.value.errorMessage)
    }

    @Test
    fun closesOneTabAtATimeAndIgnoresAFailureForATabTheHostAlreadyReportedClosed() = browserTest {
        val client = BrowserClient().apply { closeGate = CompletableDeferred() }
        val vm = browserViewModel(client)
        vm.closeTab("tab-7")
        vm.closeTab("tab-7")
        runCurrent()
        assertEquals(1, client.closed.size)
        assertEquals("tab-7", vm.uiState.value.closingTabId)
        assertFalse(vm.uiState.value.canCloseTab)

        vm.onFrame(RemoteBrowserFrame.Unavailable("windowGone"))
        client.closeError = IllegalStateException("too late")
        client.closeGate!!.complete(Unit)
        runCurrent()
        assertNull(vm.uiState.value.closingTabId)
        assertNull(vm.uiState.value.errorMessage)
    }

    @Test
    fun closingAListedTabMovesToTheNextOneWithoutReleasingTheClosedTab() = browserTest {
        val client = BrowserClient()
        val vm = browserViewModel(client, tabId = "tab-1", controller = RemoteBrowserController.YOU)
        vm.onTabs(
            listOf(RemoteBrowserTab("tab-1", RemoteBrowserTabOwner.AGENT), RemoteBrowserTab("tab-2", RemoteBrowserTabOwner.AGENT)),
            ownersReady = true,
        )
        vm.closeTab("tab-1")
        runCurrent()
        val state = vm.uiState.value
        assertEquals(listOf("tab-2"), state.tabs.map { it.tabId })
        assertEquals("tab-2", state.selectedTabId)
        assertNull(state.unavailableReason)
        assertFalse(state.hasControlLease)
        assertTrue("the host ended the takeover itself, so no release follows", client.released.isEmpty())
        vm.onFrame(image(3L))
        assertNotNull(vm.uiState.value.frame)
    }

    /** Such a view follows the thread's newest tab, so the tab the control state names may not be the one on screen. */
    @Test
    fun aViewOpenedWithoutATabNeverGuessesWhichOneToClose() = browserTest {
        val client = BrowserClient()
        val vm = browserViewModel(client, tabId = null)
        assertFalse(vm.uiState.value.canCloseTab)
        vm.onControlState(RemoteBrowserControlState("thr-1", RemoteBrowserSurface.BROWSER, "tab-9", RemoteBrowserController.AGENT))
        assertFalse(vm.uiState.value.canCloseTab)
        vm.closeTab("tab-9")
        runCurrent()
        assertTrue(client.closed.isEmpty())
    }

    @Test
    fun closeIsOfferedOnlyWhereTheHostWouldAcceptIt() = browserTest {
        val client = BrowserClient()
        assertFalse(browserViewModel(client, surface = RemoteBrowserSurface.DESKTOP, tabId = null).uiState.value.canCloseTab)
        assertFalse(browserViewModel(client, tabId = null).uiState.value.canCloseTab)

        val vm = browserViewModel(client)
        assertTrue(vm.uiState.value.canCloseTab)
        vm.setLiveAccess(RemoteBrowserLiveAccess.VIEW)
        assertFalse(vm.uiState.value.canCloseTab)
        vm.closeTab("tab-7")
        vm.setLiveAccess(RemoteBrowserLiveAccess.CONTROL)
        vm.setCapabilities(phoneMayOperate = false, hostAdvertisesControl = true, hostAdvertisesStop = true)
        assertFalse(vm.uiState.value.canCloseTab)
        vm.closeTab("tab-7")
        vm.setCapabilities(phoneMayOperate = true, hostAdvertisesControl = true, hostAdvertisesStop = true)
        vm.closeTab("some-other-tab")
        vm.onDisconnected()
        vm.closeTab("tab-7")
        runCurrent()
        assertTrue(client.closed.isEmpty())
    }

    /** The thread's browser card watches the same tab the full screen may control. */
    @Test
    fun aViewOnlyWatcherNeverClaimsOrReleasesThePhonesControl() = browserTest {
        val client = BrowserClient()
        val watcher = browserViewModel(client, viewOnly = true)
        watcher.onControlState(
            RemoteBrowserControlState("thr-1", RemoteBrowserSurface.BROWSER, "tab-7", RemoteBrowserController.YOU, canOperate = true),
        )
        assertFalse(watcher.uiState.value.hasControlLease)
        watcher.cancelAndReleaseControl()
        runCurrent()
        assertTrue(client.released.isEmpty())
    }

    // ---- P2-98: the browser card's live picture ----

    private class CardSource : RemoteBrowserSource {
        override val client = BrowserClient()
        val connected = mutableListOf<Pair<String, RemoteBrowserViewModel>>()
        var open = 0

        override fun connect(threadId: String, viewModel: RemoteBrowserViewModel): AutoCloseable {
            connected += threadId to viewModel
            open += 1
            return AutoCloseable { open -= 1 }
        }
    }

    private class CardThreadServices(tabs: List<Wave11FBrowserTab>) : Wave11FThreadServices {
        val tabFlow = MutableStateFlow(tabs)
        override fun browserTabs(environmentId: String, threadId: String): StateFlow<List<Wave11FBrowserTab>> = tabFlow
        override fun automationFeed(environmentId: String, threadId: String): StateFlow<List<AutomationFeedEntry>> =
            MutableStateFlow(emptyList())
        override val computerUseStop: ComputerUseStopClient? = null
        override fun board(environmentId: String, threadId: String): StateFlow<Wave11FBoardBinding?> = MutableStateFlow(null)
        override val historySearch: HistorySearchClient? = null
        override val voiceTranscriber: VoiceTranscriber? = null
    }

    private class CardScene(
        val source: CardSource,
        val services: CardThreadServices,
        val navigator: GoatNavigator,
        val activity: ComponentActivity,
    )

    private fun cardScene(threadId: String, vararg tabs: Wave11FBrowserTab): CardScene {
        val source = CardSource()
        val services = CardThreadServices(tabs.toList())
        val navigator = GoatNavigator(
            GoatNavigationState(),
            GoatDestinationRegistry().apply { register(GoatRouteName.ThreadBrowserPreview) {} },
        )
        val surfaces = Wave11FThreadSurfaces(Wave11FServices(remoteBrowserSource = source, thread = services), "env-1", threadId)
        val activity = compose {
            CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                GoatNativeTheme { Wave11FPreviewDockStrip(surfaces = surfaces, chips = emptyList()) }
            }
        }
        settle()
        return CardScene(source, services, navigator, activity)
    }

    @Test
    fun browserCardShowsTheLivePictureTheLabelAndTheMachineAndOpensOnTap() {
        val scene = cardScene("thr-1", Wave11FBrowserTab("tab-7", machine = "Mac Studio"))
        assertEquals("the card watches its tab", 1, scene.source.connected.size)
        val (watchedThread, watcher) = scene.source.connected.single()
        assertTrue(watchedThread, watchedThread.endsWith("thr-1") && watchedThread.startsWith("env-1"))
        assertEquals("tab-7", watcher.uiState.value.selectedTabId)
        assertNull("no picture before the first frame", scene.activity.node { it.tag() == PICTURE_TAG })

        watcher.onFrame(image(1L))
        settle()
        assertNotNull("the live frame is drawn", scene.activity.awaitNode { it.tag() == PICTURE_TAG })
        val card = requireNotNull(scene.activity.node { it.label() == "Open live view" })
        val density = scene.activity.resources.displayMetrics.density
        assertTrue("the card keeps RN's thumbnail height", card.boundsInRoot.height / density >= 112f)
        val texts = scene.activity.texts()
        assertTrue(texts.toString(), "Browser" in texts && "in GOAT browser · Mac Studio" in texts)

        watcher.onFrame(RemoteBrowserFrame.Unavailable("private"))
        settle()
        assertNull("a private page shows no picture", scene.activity.node { it.tag() == PICTURE_TAG })

        card.config[SemanticsActions.OnClick].action!!.invoke()
        settle()
        assertEquals("tab-7", (scene.navigator.stack.last().route as GoatRoute.ThreadBrowserPreview).tabId)
    }

    @Test
    fun browserCardStopsWatchingWhenItsTabCloses() {
        val scene = cardScene("thr-1", Wave11FBrowserTab("tab-7"))
        assertEquals(1, scene.source.open)
        scene.services.tabFlow.value = listOf(Wave11FBrowserTab("tab-8"))
        settle()
        assertEquals("tab-8", scene.source.connected.last().second.uiState.value.selectedTabId)
        assertEquals("the old tab's feed closed", 1, scene.source.open)
        scene.services.tabFlow.value = emptyList()
        settle()
        assertEquals(0, scene.source.open)
        assertNull(scene.activity.node { it.label() == "Open live view" })
    }

    /** RN ThreadBrowserFloat.tsx: a thread on another machine keeps the card but streams nothing into it. */
    @Test
    fun browserCardOfARemoteThreadStreamsNothing() {
        val scene = cardScene("goat2-remote:peer-9:thr-1", Wave11FBrowserTab("tab-7", machine = "Mac mini"))
        assertNotNull(scene.activity.node { it.label() == "Open live view" })
        assertTrue(scene.source.connected.isEmpty())
    }

    @Test
    fun browserCardPicksItsDecodeSizeAndCursorSpot() {
        assertEquals(1, browserFloatSampleSize(frameWidth = 960, targetWidthPx = 552))
        assertEquals(2, browserFloatSampleSize(frameWidth = 960, targetWidthPx = 368))
        assertEquals(1, browserFloatSampleSize(frameWidth = 0, targetWidthPx = 552))
        assertEquals(92f to 57.5f, browserFloatCursorOffset(RemoteBrowserCursor(0.5, 0.5), 960, 600))
        assertNull("below the part of the page the card shows", browserFloatCursorOffset(RemoteBrowserCursor(0.5, 0.9), 960, 600))
    }

    // ---- P2-93: the board's "External content" mark ----

    private fun rawEvent(id: String, seq: Int, provenance: JSONObject): JSONObject = JSONObject(
        """{"boardId":"brd_1","epoch":"e1","kind":"progress","to":[],"hop":0,"membershipGeneration":1,"urgent":false,
            "attachmentIds":[],"createdAt":"2026-12-22T00:00:00Z","author":{"kind":"member","memberId":"m1"}}""",
    ).put("eventId", id).put("rootEventId", id).put("seq", seq).put("text", "post $seq").put("provenance", provenance)

    private fun untrusted(source: String) = JSONObject().put("kind", "untrusted_data").put("source", source)

    @Test
    fun boardReadAndUpdatesCarryWhereUntrustedTextCameFrom() {
        val events = org.json.JSONArray()
            .put(rawEvent("ev-1", 1, JSONObject().put("kind", "trusted")))
            .put(rawEvent("ev-2", 2, untrusted("web")))
            .put(rawEvent("ev-3", 3, untrusted("")))
        val raw = JSONObject().put("boardId", "brd_1").put("epoch", "e1").put("highWater", 3).put("events", events)
        val read = requireNotNull(MobileWireBoardProjector.projectBoardReadResult(raw.toString()))
        assertEquals(listOf(false, true, true), read.events.map { it.isExternalContent })
        assertEquals("web", read.events[1].untrustedSource)

        val frame = JSONObject().put("type", "board_update").put("boardId", "brd_1")
            .put("update", JSONObject().put("type", "event").put("event", rawEvent("ev-4", 4, untrusted("mail"))))
        val update = MobileWireBoardProjector.projectBoardUpdate(frame.toString())
        assertEquals("mail", (update as ProjectedBoardUpdate.Event).event.untrustedSource)

        fun projected(source: String?) = MobileWireBoardProjector.decodeEvent(
            JSONObject().put("eventId", "ev-5").put("seq", 5).put("text", "t").put("untrustedSource", source ?: JSONObject.NULL),
        )!!
        assertEquals("the Rust projection names the source directly", "web", projected("web").untrustedSource)
        assertFalse(projected(null).isExternalContent)
    }

    /** The shipped app reads boards through Rust bindings whose Kotlin events carry no source. */
    @Test
    fun aRustProjectionWithoutTheSourceKeepsTheMarkOfTheRawFrame() {
        val raw = JSONObject().put("boardId", "brd_1").put("epoch", "e1").put("highWater", 2).put(
            "events",
            org.json.JSONArray().put(rawEvent("ev-1", 1, JSONObject().put("kind", "trusted"))).put(rawEvent("ev-2", 2, untrusted("web"))),
        )
        val bare = listOf(1L, 2L).map { BoardEvent(it, "ev-$it", BoardAuthor.Member("m1"), BoardEventKind.PROGRESS, "post $it") }
        try {
            DirectFleetBoardUsageUniFfi.boardProjectorFactoryOverride = { BareRustProjector(bare) }
            val native = requireNotNull(MobileWireBoardProjector.projectBoardReadResult(raw.toString()))
            assertEquals(listOf(null, "web"), native.events.map { it.untrustedSource })

            DirectFleetBoardUsageUniFfi.boardProjectorFactoryOverride = null
            MobileWireFfi.setTestAdapter(object : MobileWireFfi.Adapter {
                override fun projectBoardReadResultJson(rawJson: String): String = withoutProvenance(rawJson)
                override fun projectBoardUpdateJson(rawJson: String): String = withoutProvenance(rawJson)
            })
            val read = requireNotNull(MobileWireBoardProjector.projectBoardReadResult(raw.toString()))
            assertEquals(listOf(null, "web"), read.events.map { it.untrustedSource })
            val frame = JSONObject().put("type", "board_update").put("boardId", "brd_1")
                .put("update", JSONObject().put("type", "event").put("event", rawEvent("ev-4", 4, untrusted("mail"))))
            val update = MobileWireBoardProjector.projectBoardUpdate(frame.toString()) as ProjectedBoardUpdate.Event
            assertEquals("mail", update.event.untrustedSource)
        } finally {
            DirectFleetBoardUsageUniFfi.boardProjectorFactoryOverride = null
            MobileWireFfi.resetTestAdapter()
        }
    }

    private fun withoutProvenance(rawJson: String): String = JSONObject(rawJson).apply {
        optJSONArray("events")?.let { events -> for (i in 0 until events.length()) events.getJSONObject(i).remove("provenance") }
        optJSONObject("update")?.optJSONObject("event")?.remove("provenance")
    }.toString()

    private class BareRustProjector(private val events: List<BoardEvent>) : RustBoardProjectorHandle {
        override fun resetSnapshotJson(scope: RustBoardScope, snapshotJson: String) = RustBoardPatch(
            boardId = "brd_1", epoch = "e1", revision = 1L, highWaterSeq = 2L, activeMemberCount = 0, readOnly = false, tombstoned = false,
            events = events, receipts = emptyMap(), members = emptyList(), channels = emptyList(), plan = BoardPlanView(),
        )
        override fun applyUpdateJson(scope: RustBoardScope, updateJson: String): RustBoardApplyResult? = null
        override fun drainPatch(scope: RustBoardScope, fromRevision: Long): RustBoardPatch? = null
        override fun markRead(scope: RustBoardScope, seq: Long) = false
        override fun removeScope(scope: RustBoardScope) = true
        override fun revision(scope: RustBoardScope): Long? = null
        override fun scopeCount() = 0
    }

    @Test
    @Config(sdk = [34], qualifiers = "w411dp-h1600dp")
    fun boardTimelineMarksOnlyExternalPosts() {
        val vm = ThreadBoardViewModel(client = NoBoardClient, boardId = "brd_1")
        fun post(seq: Long, source: String?) = BoardEvent(
            seq = seq, eventId = "ev-$seq", author = BoardAuthor.Member("m1"), kind = BoardEventKind.PROGRESS,
            text = "post $seq", untrustedSource = source,
        )
        vm.applySnapshot(events = listOf(post(1L, null), post(2L, "web")), receipts = emptyMap(), memberships = emptyList(), activeCount = 0)
        val activity = compose {
            GoatNativeTheme {
                Box(Modifier.fillMaxWidth().height(1600.dp)) { ThreadBoardBody(viewModel = vm, onOpenEvent = {}, wide = false) }
            }
        }
        settle()
        assertEquals(1, activity.texts().count { it == "External content" })
        val external = requireNotNull(activity.node { it.label() == "Go to #2" })
        assertEquals("a screen reader hears the mark", "External content", external.config.getOrNull(SemanticsProperties.StateDescription))
        val trusted = requireNotNull(activity.node { it.label() == "Go to #1" })
        assertNull(trusted.config.getOrNull(SemanticsProperties.StateDescription))
    }

    private object NoBoardClient : ThreadBoardClient {
        override suspend fun ack(boardId: String, eventId: String, state: BoardReceiptState) = BoardWriteResult.Ok
        override suspend fun post(boardId: String, input: BoardPostInput, clientRequestId: String) = BoardWriteResult.Ok
        override suspend fun updatePlan(boardId: String, input: BoardPlanInput) = BoardWriteResult.Ok
        override fun reload(boardId: String) = Unit
    }

    // ---- P2-99: connection diagnosis details ----

    private class HostStore(private val direct: Boolean = false, private val phoneKeyGone: Boolean = false) : SecureSecretStore {
        override fun contains(key: String) = getString(key) != null
        override fun remove(key: String) = true
        override fun putString(key: String, value: String) = true
        override fun getString(key: String): String? = when (key) {
            CutoverPairedMachineStore.KEY_PAIRED_HOSTS -> {
                val host = JSONObject().put("environmentId", "a").put("label", "Alpha").put("nodeId", "a").put("remoteNoisePubB64", "A")
                if (direct) host.put("direct", org.json.JSONArray().put("192.168.1.9:47021")).put("routeKind", "DIRECT_LAN")
                if (phoneKeyGone) host.put("phoneKeyRef", "goat.pen.key.gone")
                org.json.JSONArray().put(host).toString()
            }
            CutoverPairedMachineStore.KEY_ACTIVE_HOST_ID -> "a"
            "goat.pen.key.gone" -> null
            else -> "native"
        }
    }

    private class Link(val bridge: FakeNativeClientBridge, val client: LiveGoatCoreClient) {
        private var revision = 0L
        val row: SavedEnvironment get() = client.pairingHost.connections.value.environments.single { it.environmentId == "a" }

        fun connect() = socket(connected = true, closeCode = null)

        fun close(code: Int, reason: String, refusal: String? = null) {
            bridge.emitCloseDetail("a", bridge.openedManagedSockets.last().second.socketId, code, reason, refusal)
            socket(connected = false, closeCode = code)
        }

        private fun socket(connected: Boolean, closeCode: Int?) = bridge.emitChange(
            NativeClientChange(
                kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = "a",
                socketId = bridge.openedManagedSockets.last().second.socketId,
                connected = connected, attachmentEpoch = 1L, closeCode = closeCode, revision = ++revision,
            ),
        )
    }

    /** Runs [body] and always disconnects: a machine left retrying keeps the test clock busy forever. */
    private fun linkTest(
        store: HostStore = HostStore(),
        bridge: FakeNativeClientBridge = FakeNativeClientBridge(),
        body: suspend TestScope.(Link) -> Unit,
    ) = runTest {
        val link = link(store, bridge)
        // The shipped client (CutoverGatedGoatCoreClient) always subscribes, page open or not.
        val subscriber = backgroundScope.launch(UnconfinedTestDispatcher(testScheduler)) { link.client.pairingHost.connections.collect {} }
        try {
            body(link)
        } finally {
            subscriber.cancel()
            link.client.disconnectHost("a")
        }
    }

    private fun TestScope.link(store: HostStore, bridge: FakeNativeClientBridge): Link {
        bridge.rpcResponder = { true to "{}" }
        val client = LiveGoatCoreClient(
            penChannel = PenChannel.DEV, bridge = bridge, secretStore = store,
            ioDispatcher = UnconfinedTestDispatcher(testScheduler), clockMs = { testScheduler.currentTime + 1_700_000_000_000L },
        )
        client.pairingHost
        runCurrent()
        return Link(bridge, client)
    }

    @Test
    fun aDroppedMachineNamesWhatFailedAndWhenItRetries() = linkTest(HostStore(direct = true)) { link ->
        assertNull("a first dial has not failed yet", link.row.diagnosis)
        link.connect()
        runCurrent()
        assertEquals(ConnectionPhase.CONNECTED, link.row.phase)
        assertNull(link.row.diagnosis)

        link.close(1006, "drop")
        val row = link.row
        val diagnosis = requireNotNull(row.diagnosis)
        assertEquals("This device can't reach GOAT on Alpha", diagnosis.headline)
        assertEquals(listOf("This device", "GOAT on Alpha"), diagnosis.hops.map { it.label })
        assertEquals(
            "nothing proved where the drop happened, so the earlier hop stays unchecked",
            listOf(ConnectionHopResult.UNCHECKED, ConnectionHopResult.FAILED), diagnosis.hops.map { it.result },
        )
        assertEquals("Check this device's internet connection.", diagnosis.steps.first())
        val facts = diagnosis.facts.toMap()
        assertEquals("transport_closed", facts["Cause"])
        assertEquals("1", facts["Attempts"])
        assertTrue(facts.toString(), facts.getValue("Next retry").startsWith("2023-11-14T22:13:2"))
        assertEquals("Direct LAN", facts["Route"])
        assertEquals(BuildConfig.VERSION_NAME, facts["App version"])
        assertTrue(row.connectionFailed)
        assertEquals(1, row.retryAttempt)
        assertNull("the troubleshooting guide covers GOAT Connect routes only", diagnosis.moreInfoUrl)
        assertTrue(
            diagnosis.copyText,
            diagnosis.copyText.startsWith(
                "GOAT connection to Alpha: This device can't reach GOAT on Alpha\n\nThis device: not checked\nGOAT on Alpha: FAILED\n\nCause: ",
            ),
        )
    }

    @Test
    fun theDiagnosisStaysWhileARetryRunsAndGoesOnceConnected() = linkTest { link ->
        val dials = link.bridge.openedManagedSockets.size
        link.close(1006, "drop")
        testScheduler.advanceTimeBy(1_100L)
        runCurrent()
        assertEquals(listOf("This device", "Pen relay", "GOAT on Alpha"), requireNotNull(link.row.diagnosis).hops.map { it.label })

        testScheduler.advanceTimeBy(5_000L)
        runCurrent()
        assertTrue("the retry dialed", link.bridge.openedManagedSockets.size > dials)
        assertEquals(ConnectionPhase.RECONNECTING, link.row.phase)
        assertNull("no next retry while one runs", requireNotNull(link.row.diagnosis).facts.toMap()["Next retry"])

        link.connect()
        runCurrent()
        assertNull(link.row.diagnosis)
        assertFalse(link.row.connectionFailed)
        link.client.disconnectHost("a")
        assertNull("a machine the person disconnected did not fail", link.row.diagnosis)
    }

    /** A repeating timer would keep the shipped client busy for as long as the app runs. */
    @Test
    fun aWaitingMachineIsNotReadAgainAndAgain() = linkTest { link ->
        var reads = 0
        val host = LivePairingHost(
            scope = backgroundScope,
            // Offline and waiting: only an offline machine asks the supervisor.
            workspaceFlow = MutableStateFlow(link.client.workspace.value),
            pairingController = LiveGoatCoreClientPairing(
                bridge = FakeNativeClientBridge(), penChannel = PenChannel.DEV, secretStore = HostStore(),
                onPairingState = {}, onHostPaired = {}, onOpenManagedSocket = { _, _ -> },
            ).apply { loadPersistedHosts() },
            cloudAuth = link.client.cloudAuthController,
            isConnected = { true },
            isAuthExpired = { false },
            onSelectHost = { CoreActionResult.Accepted },
            onReconnectHost = { CoreActionResult.Accepted },
            onForgetHost = { CoreActionResult.Accepted },
            supervisorStateFor = { reads += 1; SupervisorHostState.Backoff(1, Long.MAX_VALUE, "transport_closed") },
        )
        backgroundScope.launch { host.connections.collect {} }
        testScheduler.advanceTimeBy(5_000L)
        runCurrent()
        val settled = reads
        assertTrue("the machine was read at all", settled > 0)
        testScheduler.advanceTimeBy(600_000L)
        runCurrent()
        assertEquals(settled, reads)
    }

    @Test
    fun aRefusedPhoneIsToldToPairAgain() = linkTest { link ->
        link.close(4401, "unlisted", "unlisted")
        val diagnosis = requireNotNull(link.row.diagnosis)
        assertEquals("GOAT on Alpha did not accept this device", diagnosis.headline)
        assertTrue(diagnosis.steps.toString(), diagnosis.steps.any { it.contains("pair this phone with it again") })
        assertEquals(ConnectionPhase.ERROR, link.row.phase)
    }

    @Test
    fun aTimeoutBlamesNeitherSide() {
        val diagnosis = diagnoseHostConnection(
            host = "Alpha", routeKind = ConnectionRouteKind.PEN_RELAY, refused = false,
            failure = HostConnectionFailure("pending_dial_timeout", 2, null), dialFailure = null,
        )!!
        assertEquals("This device can't reach GOAT on Alpha", diagnosis.headline)
        assertEquals("Check this device's internet connection.", diagnosis.steps.first())
        assertEquals("pending_dial_timeout", diagnosis.facts.toMap()["Cause"])
    }

    @Test
    fun aRelayLimitNamesTheRelay() = linkTest { link ->
        link.close(4430, "over_cap", "ERR_PEN_OVER_CAP")
        testScheduler.advanceTimeBy(1_100L)
        runCurrent()
        val diagnosis = requireNotNull(link.row.diagnosis)
        assertEquals("The relay is limiting connections to Alpha", diagnosis.headline)
        assertEquals(
            listOf(ConnectionHopResult.OK, ConnectionHopResult.FAILED, ConnectionHopResult.UNCHECKED), diagnosis.hops.map { it.result },
        )
        assertEquals("ERR_PEN_OVER_CAP", diagnosis.facts.toMap()["Cause"])
    }

    @Test
    fun aDialThatFailsOnThePhoneShowsItsCodeAndNeverTheRawError() = linkTest(
        bridge = FakeNativeClientBridge().apply {
            openManagedSocketError = IllegalStateException("ERR_PEN_DIAL_FAILED: private-detail 10.0.0.7")
        },
    ) { link ->
        link.client.pairingHost.reconnectEnvironment("a")
        val diagnosis = requireNotNull(link.row.diagnosis)
        assertEquals("ERR_PEN_DIAL_FAILED", diagnosis.facts.toMap()["Error"])
        assertEquals("This device could not prepare the connection", diagnosis.headline)
        assertEquals("nothing left the phone", ConnectionHopResult.FAILED, diagnosis.hops.first().result)
        assertTrue(diagnosis.hops.drop(1).all { it.result == ConnectionHopResult.UNCHECKED })
        assertFalse(diagnosis.toString(), "private-detail" in diagnosis.toString())
    }

    @Test
    fun aMissingPhoneKeyIsNotBlamedOnTheMachine() = linkTest(HostStore(phoneKeyGone = true)) { link ->
        link.client.pairingHost.reconnectEnvironment("a")
        val diagnosis = requireNotNull(link.row.diagnosis)
        assertEquals("This device could not prepare the connection", diagnosis.headline)
        assertEquals(ConnectionHopResult.FAILED, diagnosis.hops.first().result)
        assertEquals(listOf("Pair this phone with Alpha again."), diagnosis.steps)
    }

    // ---- Korean copy ----

    @Test
    @Config(sdk = [34], qualifiers = "ko")
    fun newCopyHasKorean() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        assertEquals("탭 닫기", context.getString(R.string.b21_a14_close_tab))
        assertEquals("외부 콘텐츠", context.getString(R.string.b21_a14_external_content))
        assertEquals("브라우저 탭을 닫지 못했어요", context.getString(R.string.b21_a14_close_tab_failed))
    }

    // ---- Compose helpers ----

    /**
     * Each test drives its own recomposer: under Robolectric the process-wide one can stop getting frames after another
     * Compose test in the same JVM (app/build.gradle.kts, isolatedComposeRobolectricPatterns).
     */
    private val frames = BroadcastFrameClock()
    private val composeScope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined + frames)
    private var frameTimeNanos = 0L

    private fun compose(content: @Composable () -> Unit): ComponentActivity {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().get()
        val recomposer = Recomposer(composeScope.coroutineContext)
        composeScope.launch { recomposer.runRecomposeAndApplyChanges() }
        activity.setContentView(ComposeView(activity).apply { setParentCompositionContext(recomposer); setContent(content) })
        return activity
    }

    @After
    fun stopComposing() = composeScope.cancel()

    private fun settle() = repeat(4) {
        ShadowLooper.idleMainLooper()
        Snapshot.sendApplyNotifications()
        frameTimeNanos += 16_000_000L
        frames.sendFrame(frameTimeNanos)
    }

    private fun composeRoots(view: View): List<RootForTest> = when (view) {
        is ViewRootForTest -> listOf(view)
        is ViewGroup -> (0 until view.childCount).flatMap { composeRoots(view.getChildAt(it)) }
        else -> emptyList()
    }

    private fun ComponentActivity.nodes(): List<SemanticsNode> {
        fun walk(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::walk)
        return composeRoots(window.decorView).flatMap { walk(it.semanticsOwner.unmergedRootSemanticsNode) }
    }

    private fun ComponentActivity.node(matches: (SemanticsNode) -> Boolean): SemanticsNode? = nodes().firstOrNull(matches)
    /** The picture decodes off the main thread: polls (up to 10 s) until it is drawn. */
    private fun ComponentActivity.awaitNode(matches: (SemanticsNode) -> Boolean): SemanticsNode? {
        repeat(1_000) {
            settle()
            node(matches)?.let { return it }
            LockSupport.parkNanos(10_000_000L)
        }
        return null
    }

    private fun ComponentActivity.texts(): List<String> =
        nodes().flatMap { node -> node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } }
    private fun SemanticsNode.label(): String? = config.getOrNull(SemanticsProperties.ContentDescription)?.firstOrNull()
    private fun SemanticsNode.tag(): String? = config.getOrNull(SemanticsProperties.TestTag)

    private companion object {
        const val PICTURE_TAG = "browser-float-picture"
    }
}
