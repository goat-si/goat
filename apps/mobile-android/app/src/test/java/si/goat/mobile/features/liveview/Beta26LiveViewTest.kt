// discipline-allow: test-bloat-ratio Lifetime and lost-state regressions of services whose production files are in overlay/.
package si.goat.mobile.features.liveview

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import androidx.lifecycle.ViewModelStore
import java.lang.ref.WeakReference
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.features.liveview.overlay.Wave11FText
import si.goat.mobile.Beta22TestScreen
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.rpc.DEVICE_ROUTE_MISSING
import si.goat.mobile.core.rpc.GoatCoreClientWrapper
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewDestination
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewKey
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewSource
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewViewModel
import si.goat.mobile.features.liveview.overlay.BrowserFloatHiddenCards
import si.goat.mobile.features.liveview.overlay.LiveBrowserTabs
import si.goat.mobile.features.liveview.overlay.RecentByKey
import si.goat.mobile.features.liveview.overlay.LiveDevicePreviewSource
import si.goat.mobile.features.liveview.overlay.LiveWave11FThreadServices
import si.goat.mobile.features.liveview.overlay.Wave11FBrowserFloatCard
import si.goat.mobile.features.liveview.overlay.Wave11FBrowserFloatCardModel
import si.goat.mobile.features.liveview.overlay.parseDevicePreviews
import si.goat.mobile.features.liveview.overlay.resolve
import si.goat.mobile.features.liveview.overlay.wave11fServicesFor
import si.goat.mobile.features.liveview.remotebrowser.REMOTE_BROWSER_FINISHED_REASON
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserClient
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserControlState
import si.goat.mobile.features.liveview.remotebrowser.REMOTE_BROWSER_CONTROLS_TAG
import si.goat.mobile.features.liveview.remotebrowser.REMOTE_BROWSER_STAGE_TAG
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserController
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserFrame
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserHandoff
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserStep
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserInput
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserKey
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserLiveAccess
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserOpenResult
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserScreen
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSurface
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserTab
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserTabOwner
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserUiState
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserViewModel
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.WorkspaceTabViewModelsHolder
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.preview.liveview.PreviewDevicePreviewSource

/** Beta .26: Browser, Computer and Phone Use show what is open now, and nothing that was closed. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = android.app.Application::class)
class Beta26LiveViewTest {
    private val context: Context get() = ApplicationProvider.getApplicationContext()

    // ---- Devices ----

    /** What each computer has: a device list, and which of them are open in a thread. */
    private class Computers(override val liveViewDispatcher: CoroutineDispatcher) : GoatCoreClient by PreviewGoatCoreClient(), LiveViewHostRpc {
        val open = mutableMapOf<String, MutableList<String>>()
        val asked = mutableListOf<String>()
        var pictures = 0
        val posts = mutableListOf<Triple<String?, String, JSONObject>>()
        var postAnswer: (String) -> CoreValueResult<String> = { CoreValueResult.Success("{}") }

        override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?): CoreValueResult<String> =
            CoreValueResult.Failure("none", isUnavailable = true)
        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
        override suspend fun performDeviceHttpGet(environmentId: String?, path: String): CoreValueResult<String> {
            asked += environmentId.orEmpty()
            val sessions = open[environmentId] ?: return CoreValueResult.Failure("away", isUnavailable = true)
            val listed = sessions.joinToString { """{"threadId":"t","hostId":"local","deviceId":"$it","platform":"android"}""" }
            return CoreValueResult.Success("""{"devices":[{"id":"Pixel","platform":"android"}],"sessions":[$listed]}""")
        }
        override suspend fun performDeviceHttpPost(environmentId: String?, path: String, bodyJson: String): CoreValueResult<String> {
            posts += Triple(environmentId, path, JSONObject(bodyJson))
            return postAnswer(path).also { if (it is CoreValueResult.Success) open[environmentId]?.remove(JSONObject(bodyJson).optString("deviceId")) }
        }
        override suspend fun fetchDeviceHttpBytes(environmentId: String?, path: String): CoreValueResult<Pair<ByteArray, String>> =
            CoreValueResult.Failure("no picture").also { pictures++ }
    }

    private fun devices(body: suspend TestScope.(Computers, LiveDevicePreviewSource) -> Unit) = runTest {
        val dispatcher = UnconfinedTestDispatcher(testScheduler)
        Dispatchers.setMain(dispatcher)
        try {
            val computers = Computers(dispatcher)
            body(computers, LiveDevicePreviewSource(computers, clockMs = { testScheduler.currentTime }))
        } finally {
            Dispatchers.resetMain()
        }
    }

    @Test
    fun anEmptyListOfOpenDevicesIsEmpty() {
        val devices = """"devices":[{"id":"Pixel","platform":"android"}]"""
        assertTrue(parseDevicePreviews(JSONObject("{$devices,\"sessions\":[]}"), "a::t").isEmpty())
        assertEquals("only an old host leaves the field out", listOf("Pixel"), parseDevicePreviews(JSONObject("{$devices}"), "a::t").map { it.deviceId })
    }

    @Test
    fun theListFollowsTheComputerWhileTheThreadIsOnScreen() = devices { computers, source ->
        computers.open["a"] = mutableListOf("Pixel")
        val shown = source.devicesOf("a::t")
        val watch = source.watchDevices("a::t")
        try {
            runCurrent()
            assertEquals(listOf("Pixel"), shown.value?.map { it.deviceId })
            computers.open["a"]!!.clear()
            advanceTimeBy(10_000L)
            runCurrent()
            assertEquals(emptyList<String>(), shown.value?.map { it.deviceId })
        } finally {
            watch.close()
        }
        val before = computers.asked.size
        advanceTimeBy(60_000L)
        assertEquals("nothing is asked in the background", before, computers.asked.size)
    }

    /** Every read keeps a second connection to the computer open, with its own pings. */
    @Test
    fun aThreadWithoutADeviceIsReadOnceAMinute() = devices { computers, source ->
        computers.open["a"] = mutableListOf()
        val watch = source.watchDevices("a::t")
        try {
            advanceTimeBy(10 * 60_000L)
            assertTrue("${computers.asked.size} reads", computers.asked.size in 9..11)
            // Its agent opens a device: the next step of the agent asks at once, and from then on it is followed closely.
            computers.open["a"]!! += "Pixel"
            source.refreshDevices("a::t")
            advanceTimeBy(1_500L)
            assertEquals(listOf("Pixel"), source.devicesOf("a::t").value?.map { it.deviceId })
            computers.open["a"]!!.clear()
            advanceTimeBy(7_000L)
            assertEquals(emptyList<String>(), source.devicesOf("a::t").value?.map { it.deviceId })
        } finally {
            watch.close()
        }
    }

    @Test
    fun openingAnotherThreadOrADeviceScreenReadsAtOnce() = devices { computers, source ->
        computers.open["a"] = mutableListOf()
        val watches = mutableListOf(source.watchDevices("a::other"))
        try {
            advanceTimeBy(20_000L)
            computers.open["a"]!! += "Pixel"
            watches += source.watchDevices("a::t")
            advanceTimeBy(1_500L)
            assertEquals(listOf("Pixel"), source.devicesOf("a::t").value?.map { it.deviceId })
        } finally {
            watches.forEach { it.close() }
        }
    }

    @Test
    fun oneComputersAnswerNeverChangesAnothers() = devices { computers, source ->
        computers.open["a"] = mutableListOf("Pixel")
        computers.open["b"] = mutableListOf()
        val watches = listOf(source.watchDevices("a::t"), source.watchDevices("b::t"))
        try {
            runCurrent()
            assertEquals(listOf("Pixel"), source.devicesOf("a::t").value?.map { it.deviceId })
            assertEquals(emptyList<String>(), source.devicesOf("b::t").value?.map { it.deviceId })
            source.clientOf("a::t").shutdown(DevicePreviewKey("local", "Pixel"))
            assertEquals("a" to "/api/device/shutdown", computers.posts.single().let { it.first to it.second })
            assertEquals("the list is read again after a shutdown", emptyList<String>(), source.devicesOf("a::t").value?.map { it.deviceId })
        } finally {
            watches.forEach { it.close() }
        }
    }

    @Test
    fun aDeviceLeavesOnlyItsThread() = phone { computers, vm ->
        vm.removeFromThread()
        val (computer, path, body) = computers.posts.single()
        assertEquals("a" to "/api/device/close", computer to path)
        assertEquals(listOf("t", "local", "Pixel"), listOf("threadId", "hostId", "deviceId").map(body::getString))
        assertTrue(vm.uiState.value.previews.isEmpty())
    }

    @Test
    fun aComputerWithoutTheRouteHidesTheAction() = phone { computers, vm ->
        computers.postAnswer = { CoreValueResult.Failure("HTTP 404", isUnavailable = true, errorCode = DEVICE_ROUTE_MISSING) }
        vm.removeFromThread()
        assertFalse(vm.uiState.value.canRemoveFromThread)
        assertEquals(context.getString(R.string.b26_device_remove_unsupported), vm.uiState.value.errorMessage?.resolve(context.resources))
        assertEquals("the device is still there", listOf("Pixel"), vm.uiState.value.previews.map { it.deviceId })
    }

    @Test
    fun anUnreachableComputerKeepsTheActionForAnotherTry() = phone { computers, vm ->
        computers.postAnswer = { CoreValueResult.Failure("away", isUnavailable = true) }
        vm.removeFromThread()
        assertTrue(vm.uiState.value.canRemoveFromThread)
        assertFalse(vm.uiState.value.removing)
        assertNotNull(vm.uiState.value.errorMessage)
    }

    private fun phone(body: suspend TestScope.(Computers, DevicePreviewViewModel) -> Unit) = devices { computers, source ->
        computers.open["a"] = mutableListOf("Pixel")
        val vm = DevicePreviewViewModel(client = source.clientOf("a::t"), threadId = "a::t")
        val feed = source.connect("a::t", vm)
        runCurrent()
        assertEquals(listOf("Pixel"), vm.uiState.value.previews.map { it.deviceId })
        try {
            body(computers, vm)
        } finally {
            feed.close()
        }
    }

    @Test
    fun thePictureComesWhenTheComputerAnswersLater() = devices { computers, source ->
        val vm = DevicePreviewViewModel(client = source.clientOf("a::t"), threadId = "a::t")
        val open = listOf(source.connect("a::t", vm), source.watchDevices("a::t"))
        try {
            advanceTimeBy(1_000L)
            assertEquals("the screen says so, with Retry", Wave11FText.Res(R.string.b26_live_unreachable), vm.uiState.value.loadError)
            // The first quiet try fails as well.
            advanceTimeBy(7_000L)
            computers.open["a"] = mutableListOf("Pixel")
            advanceTimeBy(10_000L)
            runCurrent()
            assertEquals(listOf("Pixel"), vm.uiState.value.previews.map { it.deviceId })
            assertTrue("nobody has to tap Retry", computers.pictures > 0)
        } finally {
            open.forEach { it.close() }
        }
    }

    @Test
    fun anOpenDeviceScreenAsksForTheListOnlyWhileItIsWatched() = devices { computers, source ->
        computers.open["a"] = mutableListOf()
        val vm = DevicePreviewViewModel(client = source.clientOf("a::t"), threadId = "a::t")
        val feed = source.connect("a::t", vm)
        try {
            advanceTimeBy(60_000L)
            assertEquals(1, computers.asked.size)
        } finally {
            feed.close()
        }
        val watches = mutableListOf<String>()
        val shown = PreviewDevicePreviewSource()
        val screen = Beta22TestScreen {
            GoatNativeTheme {
                DevicePreviewDestination(
                    threadId = "a::t",
                    source = object : DevicePreviewSource by shown {
                        override fun watchDevices(threadId: String): AutoCloseable {
                            watches += threadId
                            return AutoCloseable { watches -= threadId }
                        }
                    },
                    onClose = {},
                )
            }
        }
        screen.settle()
        assertEquals(listOf("a::t"), watches)
        screen.close()
        assertTrue(watches.isEmpty())
    }

    // ---- Browser tabs ----

    private fun owner(tab: String, owner: String? = null, closed: Boolean = false) =
        JSONObject().put("type", "browser_tab_owner").put("subId", "s1").put("threadId", "t").put("tabId", tab).put("closed", closed).apply { owner?.let { put("owner", it) } }
    private val listed = JSONObject().put("type", "browser_tab_owners_caught_up").put("subId", "s1").put("threadId", "t").put("tabsComplete", true)

    private fun services(vararg frames: JSONObject) = LiveWave11FThreadServices(PreviewGoatCoreClient()).also { s -> frames.forEach { s.onBrowserTabOwnerFrame("a", it) } }

    @Test
    fun aCloseThatWasLostInALagIsFoundByTheNextList() {
        val tabs = services(owner("one"), owner("two"), listed)
        val shown = tabs.browserTabs("a", "t")
        assertEquals(listOf("one", "two"), shown.value.map { it.tabId })
        // The host dropped frames, among them "one closed", and lists again under the same subscription.
        listOf(JSONObject().put("type", "error").put("code", "owner_stream_lagged").put("subId", "s1"), owner("two"), listed)
            .forEach { tabs.onBrowserTabOwnerFrame("a", it) }
        assertEquals(listOf("two"), shown.value.map { it.tabId })
        tabs.close()
    }

    @Test
    fun aTabNobodyVouchesForIsNotShownAsOpen() {
        val tabs = services(owner("old", "unknown"), owner("mine", "person"), owner("its", "agent"), listed)
        assertEquals(listOf("mine", "its"), tabs.browserTabs("a", "t").value.map { it.tabId })
        assertEquals(listOf(RemoteBrowserTabOwner.PERSON, RemoteBrowserTabOwner.AGENT), tabs.browserTabs("a", "t").value.map { it.owner })
        tabs.close()
    }

    @Test
    fun aTabClosedHereStaysClosedWhenTheHostStillListsIt() {
        val tabs = services(owner("one"), owner("two"), listed)
        tabs.recordBrowserTabClosed("a", "t", "one")
        listOf(owner("one"), owner("two"), listed).forEach { tabs.onBrowserTabOwnerFrame("a", it) }
        assertEquals(listOf("two"), tabs.browserTabs("a", "t").value.map { it.tabId })
        tabs.close()
    }

    private class Page : RemoteBrowserClient {
        val closed = mutableListOf<String>()
        private fun state(threadId: String, tabId: String?) = RemoteBrowserControlState(threadId, RemoteBrowserSurface.BROWSER, tabId)
        override suspend fun takeControl(threadId: String, surface: RemoteBrowserSurface, tabId: String?) = state(threadId, tabId)
        override suspend fun releaseControl(threadId: String, surface: RemoteBrowserSurface, tabId: String?) = Unit
        override suspend fun sendInput(threadId: String, surface: RemoteBrowserSurface, tabId: String?, generation: Long, input: RemoteBrowserInput) = Unit
        override suspend fun pressKey(threadId: String, surface: RemoteBrowserSurface, tabId: String?, generation: Long, key: RemoteBrowserKey) = Unit
        override suspend fun openAddress(threadId: String, tabId: String?, url: String) = RemoteBrowserOpenResult(state(threadId, tabId), tabId)
        override suspend fun openNewTab(threadId: String, url: String) = RemoteBrowserOpenResult(state(threadId, "new"), "new")
        override suspend fun closeTab(threadId: String, tabId: String) { closed += tabId }
        override suspend fun emergencyStop(threadId: String, surface: RemoteBrowserSurface, reason: String) = Unit
    }

    private fun browser(tabId: String? = "one", surface: RemoteBrowserSurface = RemoteBrowserSurface.BROWSER, body: (Page, RemoteBrowserViewModel) -> Unit) =
        runTest(UnconfinedTestDispatcher()) {
            Dispatchers.setMain(UnconfinedTestDispatcher(testScheduler))
            try {
                val page = Page()
                val vm = RemoteBrowserViewModel(page, RemoteBrowserControlState("t", surface, tabId))
                vm.setCapabilities(phoneMayOperate = true, hostAdvertisesControl = true, hostAdvertisesStop = true)
                vm.setLiveAccess(RemoteBrowserLiveAccess.CONTROL)
                body(page, vm)
            } finally {
                Dispatchers.resetMain()
            }
        }

    private fun tabs(vararg ids: String) = ids.map { RemoteBrowserTab(it, RemoteBrowserTabOwner.AGENT) }
    private fun picture(seq: Long = 1L, bytes: ByteArray = ByteArray(0)) = RemoteBrowserFrame.Image(seq = seq, width = 100, height = 80, bytes = bytes)

    @Test
    fun closingATabMovesToTheNextAndTheLastOneLeaves() = browser { page, vm ->
        vm.onTabs(tabs("one", "two", "three"), ownersReady = true)
        vm.selectTab("three")
        vm.onTabs(tabs("one", "two", "three", "xtra"), ownersReady = true)
        assertEquals("a new tab does not take over", "three", vm.uiState.value.selectedTabId)
        vm.closeTab("three")
        assertEquals("one", vm.uiState.value.selectedTabId)
        assertFalse(vm.uiState.value.leaveRequested)
        vm.onTabs(tabs("one"), ownersReady = true)
        vm.closeTab("one")
        assertEquals(listOf("three", "one"), page.closed)
        assertTrue(vm.uiState.value.leaveRequested)
    }

    @Test
    fun aRunThatEndedByItselfIsNotAnEmergencyStop() = browser(tabId = null, surface = RemoteBrowserSurface.DESKTOP) { _, vm ->
        vm.onFrame(RemoteBrowserFrame.Unavailable("stopped"))
        assertEquals(REMOTE_BROWSER_FINISHED_REASON, vm.uiState.value.unavailableReason)
        assertEquals(context.getString(R.string.b26_live_finished), vm.uiState.value.unavailableMessage?.resolve(context.resources))
        vm.setEmergencyStopped(true)
        assertEquals("stopped", vm.uiState.value.unavailableReason)
        vm.setEmergencyStopped(false)
        assertEquals("resumed on the computer", REMOTE_BROWSER_FINISHED_REASON, vm.uiState.value.unavailableReason)
    }

    @Test
    fun theThreadsCardsCrossOnlyHidesItAndNeverClosesThePage() {
        var hides = 0
        var opened = 0
        val card = Wave11FBrowserFloatCardModel("one", null, GoatRoute.ThreadBrowserPreview(GoatThreadRef("a", "t"), "one"))
        val live = RemoteBrowserUiState(RemoteBrowserControlState("t", RemoteBrowserSurface.BROWSER, "one"))
        val screen = Beta22TestScreen {
            GoatNativeTheme { Wave11FBrowserFloatCard(card, live, onOpen = { opened++ }, onHide = { hides++ }) }
        }
        try {
            screen.settle()
            assertEquals(48f to 48f, screen.sizesOf("browser-float-hide").single())
            assertTrue("it says it hides", screen.has(context.getString(R.string.hb_browser_hide_preview)))
            assertFalse("it does not offer to close the tab", screen.has(context.getString(R.string.b21_a14_close_tab)))
            screen.clickTag("browser-float-hide")
            assertEquals(1 to 0, hides to opened)
        } finally {
            screen.close()
        }
    }

    private fun stepView(control: RemoteBrowserController = RemoteBrowserController.NONE, error: String? = null, body: (RemoteBrowserViewModel, Beta22TestScreen) -> Unit) {
        val vm = RemoteBrowserViewModel(Page(), RemoteBrowserControlState("t", RemoteBrowserSurface.BROWSER, "one", control, canOperate = true))
        vm.setCapabilities(phoneMayOperate = true, hostAdvertisesControl = true, hostAdvertisesStop = true)
        vm.setLiveAccess(RemoteBrowserLiveAccess.CONTROL)
        vm.onTabs(tabs("one", "two"), ownersReady = true)
        val step = RemoteBrowserHandoff(GoatThreadRef("a", "t"), "one", MutableStateFlow(RemoteBrowserStep(isOpen = true, canFinish = true)), takeOver = {}) { true }
        step.error = error?.let(Wave11FText::Raw)
        val screen = Beta22TestScreen { GoatNativeTheme { RemoteBrowserScreen(vm, handoff = step) } }
        try { body(vm, screen) } finally { screen.close() }
    }

    private val png = java.io.ByteArrayOutputStream().also {
        android.graphics.Bitmap.createBitmap(100, 80, android.graphics.Bitmap.Config.ARGB_8888).compress(android.graphics.Bitmap.CompressFormat.PNG, 100, it)
    }.toByteArray()

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun doneWaitsForAPictureOfItsTabThatIsReallyShown() = stepView { vm, screen ->
        val done = context.getString(R.string.w4c_handoff_done)
        var seq = 0L
        fun isOffAfter(tab: String, bytes: ByteArray): Boolean {
            vm.selectTab(tab)
            vm.onFrame(picture(++seq, bytes))
            repeat(20) { screen.settle(); Thread.sleep(5) } // discipline-allow: test-fixed-sleep nothing says that a picture was not decoded
            return screen.isOff(done)
        }
        assertTrue("A picture that cannot be read", isOffAfter("one", byteArrayOf(1)))
        assertTrue("Another tab", isOffAfter("two", png))
        val window = screen.windowHeight.toInt()
        screen.showStatusBar(0, keyboard = window - 60)
        assertTrue("No room for it", isOffAfter("one", png))
        vm.selectTab("two")
        screen.showStatusBar(0)
        assertFalse(isOffAfter("one", png))
        vm.onTabs(tabs("two"), ownersReady = true)
        screen.settle()
        assertFalse("The tab closed by itself, as after a sign-in", screen.isOff(done))
    }

    /** 360 dp are left in a split screen, and 540 dp on a phone with its keyboard open. An answer can also have failed. */
    @Test
    @Config(qualifiers = "w411dp-h891dp-mdpi")
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun thePictureStopAndDoneStayOnAShortScreen() {
        val problem = "The computer did not take the answer. ".repeat(6)
        for (left in listOf(295, 320, 360, 540)) for (control in listOf(RemoteBrowserController.NONE, RemoteBrowserController.YOU)) for (error in listOf(null, problem)) stepView(control, error) { vm, screen ->
            vm.apply { onFrame(picture()); setAgentStepRunning(true) }
            screen.showStatusBar(0, keyboard = 891 - left)
            val stop = screen.touchAreaOf(context.getString(R.string.w11f_remote_stop_browser_control))
            val done = screen.touchAreaOf(context.getString(R.string.w4c_handoff_done))
            val picture = screen.boundsOfTag(REMOTE_BROWSER_STAGE_TAG).height
            val controls = screen.boundsOfTag(REMOTE_BROWSER_CONTROLS_TAG)
            val isPinned = left - (if (error == null) 0 else 44) >= 314
            val shown = "$left $control $error: picture $picture, $controls, stop $stop, done $done"
            assertTrue(shown, picture >= (if (isPinned) 88f else 60f) && done.height >= 48f && done.bottom <= left && controls.bottom <= done.top && controls.height >= 48f)
            if (isPinned) assertTrue(shown, stop.height >= 48f && stop.center.y < controls.top)
            screen.click(context.getString(R.string.w11f_remote_tabs))
            screen.click("Browser 2")
            assertEquals("The tabs stay in reach", "two", vm.uiState.value.selectedTabId)
        }
    }

    @Test
    fun liveViewAsksBeforeItClosesATabOnTheComputer() {
        val page = Page()
        val vm = RemoteBrowserViewModel(page, RemoteBrowserControlState("t", RemoteBrowserSurface.BROWSER, "one"))
        vm.setCapabilities(phoneMayOperate = true, hostAdvertisesControl = true, hostAdvertisesStop = true)
        vm.setLiveAccess(RemoteBrowserLiveAccess.CONTROL)
        vm.onTabs(tabs("one", "two"), ownersReady = true)
        vm.onFrame(picture())
        val screen = Beta22TestScreen { GoatNativeTheme { RemoteBrowserScreen(vm) } }
        try {
            screen.settle()
            val close = context.getString(R.string.b21_a14_close_tab)
            val ask = context.getString(R.string.hb_browser_close_tab_title)
            screen.click(context.getString(R.string.w11f_remote_tabs))
            screen.clickTag("remote-browser-sheet-close-one")
            assertTrue("${screen.texts()}", screen.has(ask))
            assertTrue("the menu alone closes nothing", page.closed.isEmpty())
            screen.click(context.getString(R.string.action_cancel))
            assertFalse(screen.has(ask))
            assertTrue(page.closed.isEmpty())
            screen.clickTag("remote-browser-sheet-close-one")
            screen.clickNewest(close)
            screen.settleUntil { page.closed.isNotEmpty() }
            assertEquals(listOf("one"), page.closed)
        } finally {
            screen.close()
        }
    }

    @Test
    fun liveViewWithoutControlAccessOffersNoClose() {
        val vm = RemoteBrowserViewModel(Page(), RemoteBrowserControlState("t", RemoteBrowserSurface.BROWSER, "one"))
        vm.setCapabilities(phoneMayOperate = true, hostAdvertisesControl = true, hostAdvertisesStop = true)
        vm.setLiveAccess(RemoteBrowserLiveAccess.VIEW)
        vm.onTabs(tabs("one"), ownersReady = true)
        assertFalse(vm.uiState.value.canCloseTab)
    }

    /** Holds its listeners as the live client does. */
    private class BoardHost : GoatCoreClient by PreviewGoatCoreClient(), GoatCoreClientWrapper, LiveViewHostRpc {
        override val wrappedCoreClient: GoatCoreClient? = null
        override val liveViewDispatcher = Dispatchers.Unconfined
        val boards = mutableListOf<(JSONObject) -> Unit>()
        val frames = mutableListOf<(String, JSONObject) -> Unit>()
        var answersWhen = CompletableDeferred(Unit)

        override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?): CoreValueResult<String> {
            withContext(NonCancellable) { answersWhen.await() }
            return CoreValueResult.Success("""{"boardAction":{"result":{"boards":[{"summary":{"boardId":"b","epoch":"e","highWater":1}}]}}}""")
        }
        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit
        override fun registerBoardUpdateListener(listener: (JSONObject) -> Unit) = AutoCloseable { boards.remove(listener) }.also { boards += listener }
        override fun registerBrowserTabOwnerListener(listener: (String, JSONObject) -> Unit) = AutoCloseable { frames.remove(listener) }.also { frames += listener }
        override fun registerComputerUseStateListener(listener: (String, JSONObject) -> Unit) = registerBrowserTabOwnerListener(listener)
    }

    private fun usedClient() = WeakReference(BoardHost().also { assertNotNull(wave11fServicesFor(it).thread!!.board("a", "t").value) })

    @Test
    fun aClientNobodyUsesIsCollectedWithItsServices() {
        val client = usedClient()
        for (attempt in 1..50) if (client.get() != null) { System.gc(); System.runFinalization() }
        assertNull(client.get())
    }

    @Test
    fun theLastWindowEndsBoardWorkAndTheNextStillKnowsTabsAndStop() {
        val host = BoardHost()
        val threads = wave11fServicesFor(host).thread as LiveWave11FThreadServices
        fun window() = ViewModelStore().apply { put("w", WorkspaceTabViewModelsHolder().also { it.navigator(GoatNavigationState(), host, false) }) }
        val windows = listOf(window(), window())
        assertNotNull(threads.board("a", "t").value)
        host.frames.toList().forEach { it("a", owner("one")); it("a", JSONObject().put("emergencyStopped", true)) }
        windows[0].clear()
        assertEquals("the other window still shows boards", 1, host.boards.size)
        windows[1].clear()
        assertEquals(0, host.boards.size)

        val next = window()
        assertSame(threads, wave11fServicesFor(host).thread)
        assertEquals(listOf("one"), threads.browserTabs("a", "t").value.map { it.tabId })
        assertEquals(true, threads.emergencyStopped("a").value)
        host.answersWhen = CompletableDeferred()
        val closed = threads.board("a", "t")
        next.clear()
        val wanted = threads.board("a", "t")
        host.answersWhen.complete(Unit)
        assertNull("a lookup of a closed window shows nothing", closed.value)
        assertNotNull(wanted.value)
        assertEquals(1, host.boards.size)
    }

    @Test
    fun whatIsKeptOfThreadsTabsAndHiddenCardsHasALimit() {
        val kept = RecentByKey<Any>(1)
        val shown = kept.getOrPut("shown", ::Any)
        kept.getOrPut("newer", ::Any)
        assertEquals("a frame still finds what a screen shows", setOf("shown", "newer"), kept.entries().map { it.first }.toSet())
        assertSame(shown, kept.getOrPut("shown", ::Any))

        val tabs = LiveBrowserTabs().apply { opened("open", null) }
        repeat(300) { tabs.opened("t$it", null); tabs.closed("t$it") }
        assertEquals(256, tabs.state.value.named.size)
        assertTrue("an open tab is never forgotten", "open" in tabs.state.value.named)
        tabs.accept(owner("t299"))
        assertEquals(listOf("open"), tabs.state.value.open.map { it.tabId })

        BrowserFloatHiddenCards.resetForTest()
        repeat(300) { BrowserFloatHiddenCards.hide("a::t", "t$it") }
        val hidden = BrowserFloatHiddenCards.keys.value
        BrowserFloatHiddenCards.resetForTest()
        assertEquals(256, hidden.size)
        assertTrue(BrowserFloatHiddenCards.isHidden(hidden, "a::t", "t299"))
    }
}
