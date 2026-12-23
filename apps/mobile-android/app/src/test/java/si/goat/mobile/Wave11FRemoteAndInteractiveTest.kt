package si.goat.mobile

import si.goat.mobile.R
import si.goat.mobile.features.liveview.remotebrowser.*
import java.io.File
import java.util.Locale
import kotlin.math.pow
import kotlin.math.sqrt
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import si.goat.mobile.navigation.registerWorkspaceDestinations
import si.goat.mobile.features.threads.find.ConversationFindEntry
import si.goat.mobile.features.threads.find.ConversationFindMatch
import si.goat.mobile.features.threads.find.ConversationFindState
import si.goat.mobile.features.threads.find.FIND_EXCERPT_RADIUS
import si.goat.mobile.features.threads.find.FIND_QUERY_MAX_LENGTH
import si.goat.mobile.features.threads.find.FIND_SETTLE_MS
import si.goat.mobile.features.threads.find.findAccessibilityLabel
import si.goat.mobile.features.threads.find.findConversationMatches
import si.goat.mobile.features.threads.find.findCounterText
import si.goat.mobile.features.threads.find.findExcerpt
import si.goat.mobile.features.threads.find.findNoResultsText
import si.goat.mobile.features.threads.find.foldFindText
import si.goat.mobile.features.threads.find.initialFindIndex
import si.goat.mobile.features.threads.find.plainFindText
import si.goat.mobile.features.threads.find.wrapFindIndex
import si.goat.mobile.features.liveview.devicepreview.DeviceHardwareButton
import si.goat.mobile.features.liveview.devicepreview.DeviceInput
import si.goat.mobile.features.liveview.devicepreview.DeviceLiveAccess
import si.goat.mobile.features.liveview.devicepreview.DeviceOrientation
import si.goat.mobile.features.liveview.devicepreview.DevicePlatform
import si.goat.mobile.features.liveview.devicepreview.DevicePreview
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewCapabilities
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewClient
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewKey
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewKind
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewViewModel
import si.goat.mobile.features.liveview.devicepreview.DeviceTouchPhase
import si.goat.mobile.features.liveview.devicepreview.PHYSICAL_IOS_APP_SWITCHER_SWIPE
import si.goat.mobile.features.liveview.devicepreview.PHYSICAL_IOS_POLL_INTERVAL_MS
import si.goat.mobile.features.liveview.devicepreview.PHYSICAL_IOS_POLL_TIMEOUT_MS
import si.goat.mobile.features.liveview.devicepreview.deviceHardwareInput
import si.goat.mobile.features.liveview.devicepreview.deviceLiveAccessMessage
import si.goat.mobile.features.liveview.devicepreview.devicePreviewCapabilities
import si.goat.mobile.features.liveview.devicepreview.devicePreviewKind
import si.goat.mobile.features.liveview.devicepreview.mapPhysicalIosTap
import si.goat.mobile.features.liveview.devicepreview.normalizeDeviceFramePoint
import si.goat.mobile.features.liveview.devicepreview.physicalIosRetryDelayMs
import si.goat.mobile.features.liveview.devicepreview.remapIosTouch
import si.goat.mobile.features.liveview.devicepreview.selectDevicePreview
import si.goat.mobile.features.liveview.devicepreview.threadDevicePreviews
import si.goat.mobile.features.liveview.remotebrowser.NormalizedPoint
import si.goat.mobile.features.liveview.remotebrowser.REMOTE_BROWSER_MAX_URL_CODE_POINTS
import si.goat.mobile.features.liveview.remotebrowser.REMOTE_BROWSER_PRIVACY_REASON
import si.goat.mobile.features.liveview.remotebrowser.REMOTE_BROWSER_RELEASE_RETRY_DELAYS_MS
import si.goat.mobile.features.liveview.remotebrowser.REMOTE_BROWSER_RESUME_ON_DESKTOP
import si.goat.mobile.features.liveview.remotebrowser.REMOTE_BROWSER_STOPPED_STATUS
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserAddressError
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserAddressResult
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserClient
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserControlState
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserController
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserCursor
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserFrame
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserInput
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserLiveAccess
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserMouseButton
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserOpenResult
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSurface
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserTab
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserTabOwner
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserViewModel
import si.goat.mobile.features.liveview.remotebrowser.ViewportPoint
import si.goat.mobile.features.liveview.remotebrowser.containFit
import si.goat.mobile.features.liveview.remotebrowser.describeRemoteBrowserUnavailable
import si.goat.mobile.features.liveview.remotebrowser.mapRemoteBrowserTouch
import si.goat.mobile.features.liveview.remotebrowser.normalizeRemoteBrowserController
import si.goat.mobile.features.liveview.remotebrowser.parseRemoteBrowserAddress
import si.goat.mobile.features.liveview.remotebrowser.remoteBrowserLiveAccessMessage
import si.goat.mobile.features.liveview.remotebrowser.remoteBrowserReasonBlocksTakeControl
import si.goat.mobile.features.liveview.remotebrowser.remoteBrowserReleaseRetryDelayMs
import si.goat.mobile.features.liveview.remotebrowser.remoteBrowserStopDisclosure
import si.goat.mobile.features.liveview.remotebrowser.remoteBrowserTabTitle
import si.goat.mobile.features.liveview.remotebrowser.remoteBrowserTapEvents
import si.goat.mobile.features.liveview.remotebrowser.resolveRemoteBrowserViewport
import si.goat.mobile.features.liveview.remotebrowser.selectRemoteBrowserTabs
import si.goat.mobile.features.liveview.remotebrowser.shouldDrawRemoteBrowserCursor
import si.goat.mobile.features.liveview.remotebrowser.toViewportPoint
import si.goat.mobile.features.threads.board.BOARD_CHANNEL_ALL
import si.goat.mobile.features.threads.board.BOARD_CHANNEL_MAIN
import si.goat.mobile.features.threads.board.BoardAttentionKind
import si.goat.mobile.features.threads.board.BoardSteerRecipient
import si.goat.mobile.features.threads.board.BOARD_STEER_HELD_NOTICE
import si.goat.mobile.features.threads.board.boardMemberDisplay
import si.goat.mobile.features.threads.board.BOARD_PLAN_CONFLICT_MESSAGE
import si.goat.mobile.features.threads.board.BoardGoal
import si.goat.mobile.features.threads.board.BoardMemberOrigin
import si.goat.mobile.features.threads.board.BoardMemberStatus
import si.goat.mobile.features.threads.board.BoardOutcome
import si.goat.mobile.features.threads.board.BoardOutcomeStatus
import si.goat.mobile.features.threads.board.BoardPlanInput
import si.goat.mobile.features.threads.board.BoardPlanOutcomeInput
import si.goat.mobile.features.threads.board.BoardPlanView
import si.goat.mobile.features.threads.board.boardMemberAlias
import si.goat.mobile.features.threads.board.boardMemberStatus
import si.goat.mobile.features.threads.board.boardOutcomeStatusLabel
import si.goat.mobile.features.threads.board.BoardAuthor
import si.goat.mobile.features.threads.board.BoardChannel
import si.goat.mobile.features.threads.board.BoardEvent
import si.goat.mobile.features.threads.board.BoardEventKind
import si.goat.mobile.features.threads.board.BoardMembership
import si.goat.mobile.features.threads.board.BoardPostAttempts
import si.goat.mobile.features.threads.board.BoardPostInput
import si.goat.mobile.features.threads.board.BoardPostKind
import si.goat.mobile.features.threads.board.BoardPresence
import si.goat.mobile.features.threads.board.BoardReceiptState
import si.goat.mobile.features.threads.board.BoardWriteResult
import si.goat.mobile.features.threads.board.ThreadBoardClient
import si.goat.mobile.features.threads.board.ThreadBoardViewModel
import si.goat.mobile.features.threads.board.advanceBoardReceipt
import si.goat.mobile.features.threads.board.boardAttentionKind
import si.goat.mobile.features.threads.board.boardChannels
import si.goat.mobile.features.threads.board.boardEventsForChannel
import si.goat.mobile.features.threads.board.boardMenuSubtitle
import si.goat.mobile.features.threads.board.boardNeedsYouCount
import si.goat.mobile.features.threads.board.boardPresence
import si.goat.mobile.features.threads.board.boardResolveErrorMessage
import si.goat.mobile.features.threads.board.boardStaleBadge
import si.goat.mobile.features.threads.board.boardStaleHeader
import si.goat.mobile.features.threads.board.isBoardAttentionEntryStale
import si.goat.mobile.features.threads.board.isBoardAttentionItemStale
import si.goat.mobile.features.threads.board.parseBoardWakeId
import si.goat.mobile.features.threads.board.projectBoardAttention
import si.goat.mobile.features.liveview.overlay.Wave11FText
import si.goat.mobile.features.voice.VOICE_RECORDING_LIMIT_SECONDS
import si.goat.mobile.features.voice.VOICE_SPACELESS_LANGUAGES
import si.goat.mobile.features.voice.VOICE_WAVEFORM_SAMPLES
import si.goat.mobile.features.voice.VoiceDraftBinding
import si.goat.mobile.features.voice.VoiceDraftSnapshot
import si.goat.mobile.features.voice.VoiceErrorAction
import si.goat.mobile.features.voice.VoiceInputMessages
import si.goat.mobile.features.voice.VoiceInputState
import si.goat.mobile.features.voice.VoiceInputViewModel
import si.goat.mobile.features.voice.VoiceLocation
import si.goat.mobile.features.voice.VoicePermission
import si.goat.mobile.features.voice.VoicePhase
import si.goat.mobile.features.voice.VoiceTranscriptCommit
import si.goat.mobile.features.voice.VoiceTranscriber
import si.goat.mobile.features.voice.VoiceTranscriptionException
import si.goat.mobile.features.voice.formatVoiceRecordingTime
import si.goat.mobile.features.voice.resolveVoiceTranscriptCommit
import si.goat.mobile.features.voice.voiceMeterLevel
import si.goat.mobile.features.voice.voicePresentation

/**
 * Wave 11F remote browser, device preview, voice, find, and board.
 * T-RB-7 covers browser pan-to-wheel. Desktop scroll stays null.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave11FRemoteAndInteractiveTest {

    @Before
    fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
    }

    @After
    fun tearDown() {
        Dispatchers.resetMain()
    }


    @Test
    fun t_RB_1_containFitPillarboxClampAndViewportRound() {
        val fitted = containFit(200.0, 100.0, 100.0, 100.0)
        assertEquals(50.0, fitted!!.left, 0.0)
        assertEquals(0.0, fitted.top, 0.0)
        assertEquals(100.0, fitted.width, 0.0)
        assertEquals(100.0, fitted.height, 0.0)

        val center = mapRemoteBrowserTouch(200.0, 100.0, 100.0, 100.0, 50.0, 50.0)
        assertEquals(NormalizedPoint(0.0, 0.5), center)
        assertEquals(ViewportPoint(0, 50), toViewportPoint(center!!, 100, 100))

        val leftBar = mapRemoteBrowserTouch(200.0, 100.0, 100.0, 100.0, 0.0, 50.0)
        assertEquals(NormalizedPoint(0.0, 0.5), leftBar)
        assertEquals(ViewportPoint(0, 50), toViewportPoint(leftBar!!, 100, 100))

        val rightBar = mapRemoteBrowserTouch(200.0, 100.0, 100.0, 100.0, 200.0, 50.0)
        assertEquals(NormalizedPoint(1.0, 0.5), rightBar)
        assertEquals(ViewportPoint(100, 50), toViewportPoint(rightBar!!, 100, 100))

        assertNull(mapRemoteBrowserTouch(200.0, 100.0, 100.0, 100.0, Double.NaN, 50.0))
        assertNull(mapRemoteBrowserTouch(Double.NaN, 100.0, 100.0, 100.0, 50.0, 50.0))
        assertNull(containFit(0.0, 100.0, 100.0, 100.0))
        assertNull(toViewportPoint(NormalizedPoint(0.0, 0.5), 0, 100))
        assertNull(toViewportPoint(NormalizedPoint(0.0, 0.5), 100, -1))

        val filled = containFit(200.0, 100.0, null, null)
        assertEquals(0.0, filled!!.left, 0.0)
        assertEquals(0.0, filled.top, 0.0)
        assertEquals(200.0, filled.width, 0.0)
        assertEquals(100.0, filled.height, 0.0)
        assertEquals(NormalizedPoint(0.25, 0.5), mapRemoteBrowserTouch(200.0, 100.0, null, null, 50.0, 50.0))

        assertEquals(ViewportPoint(1, 3), toViewportPoint(NormalizedPoint(0.125, 0.625), 4, 4))
        assertEquals(ViewportPoint(-1, 0), toViewportPoint(NormalizedPoint(-0.375, 0.0), 4, 4))

        val control = browserControl(viewportWidth = 80, viewportHeight = 40)
        val frame = jpeg(width = 10, height = 20, viewportWidth = 8, viewportHeight = 4)
        assertEquals(80 to 40, resolveRemoteBrowserViewport(control, frame))
        assertEquals(8 to 4, resolveRemoteBrowserViewport(control.copy(viewportWidth = null, viewportHeight = null), frame))
        assertEquals(
            10 to 20,
            resolveRemoteBrowserViewport(
                control.copy(viewportWidth = 0, viewportHeight = 0),
                jpeg(width = 10, height = 20, viewportWidth = null, viewportHeight = null),
            ),
        )
        assertNull(
            resolveRemoteBrowserViewport(
                control.copy(viewportWidth = 0, viewportHeight = 0),
                jpeg(width = 0, height = 0, viewportWidth = 0, viewportHeight = 0),
            ),
        )
    }


    @Test
    fun t_RB_2_parseRemoteBrowserAddress() {
        assertEquals(8192, REMOTE_BROWSER_MAX_URL_CODE_POINTS)
        assertUrl("  example.com ", "https://example.com/")
        assertUrl("localhost:3000/app", "http://localhost:3000/app")
        assertUrl("HTTP://Example.com", "http://example.com/")
        assertUrl("user:pw@example.com", "https://example.com/")
        assertUrl("app.localhost:5173", "http://app.localhost:5173/")
        assertUrl("127.0.0.1:9", "http://127.0.0.1:9/")
        assertUrl("[::1]:8080", "http://[::1]:8080/")
        listOf(
            "javascript:alert(1)",
            "JAVASCRIPT:alert(1)",
            "file:///etc/passwd",
            "data:text/html,x",
            "blob:x",
            "about:blank",
            "chrome://settings",
            "ftp://x",
            "mailto:a@b",
            "hello world",
        ).forEach { input -> assertRejected(input, RemoteBrowserAddressError.UNSUPPORTED) }
        assertRejected("   ", RemoteBrowserAddressError.EMPTY)
        assertNull(RemoteBrowserAddressError.EMPTY.message)
        assertEquals(Wave11FText.Res(R.string.w11f_remote_address_unsupported), RemoteBrowserAddressError.UNSUPPORTED.message)
        assertEquals(Wave11FText.Res(R.string.w11f_remote_address_too_long), RemoteBrowserAddressError.TOO_LONG.message)
        assertRejected("example.com/" + "a".repeat(8200), RemoteBrowserAddressError.TOO_LONG)
    }

    @Test
    fun t_RB_3_tabSelectionAndWindowGone() {
        assertEquals("Browser 1", remoteBrowserTabTitle("Browser", 0))
        assertEquals("Browser 2", remoteBrowserTabTitle("Browser", 1))
        val tabs = listOf(
            RemoteBrowserTab("m", RemoteBrowserTabOwner.PERSON),
            RemoteBrowserTab("z", RemoteBrowserTabOwner.AGENT),
            RemoteBrowserTab("a", RemoteBrowserTabOwner.PERSON),
            RemoteBrowserTab("b", RemoteBrowserTabOwner.AGENT),
        )
        val ready = selectRemoteBrowserTabs(tabs, ownersReady = true, previousSelected = "m")
        assertEquals(listOf("b", "z", "a", "m"), ready.tabs.map { it.tabId })
        assertEquals("m", ready.selectedTabId)
        assertEquals("b", selectRemoteBrowserTabs(tabs, true, "missing").selectedTabId)
        val cold = selectRemoteBrowserTabs(tabs, ownersReady = false, previousSelected = "keep")
        assertEquals(emptyList<String>(), cold.tabs.map { it.tabId })
        assertEquals("keep", cold.selectedTabId)

        val vm = RemoteBrowserViewModel(FakeRemoteBrowserClient(), browserControl(tabId = "keep"))
        vm.onTabs(listOf(RemoteBrowserTab("keep", RemoteBrowserTabOwner.PERSON)), ownersReady = true)
        assertEquals("keep", vm.uiState.value.selectedTabId)
        vm.onTabs(tabs, ownersReady = false)
        assertEquals(emptyList<String>(), vm.uiState.value.tabs.map { it.tabId })
        assertEquals("keep", vm.uiState.value.selectedTabId)
        assertNull(vm.uiState.value.unavailableReason)
        vm.onFrame(jpeg())
        vm.onTabs(emptyList(), ownersReady = true)
        assertNull(vm.uiState.value.frame)
        assertNull(vm.uiState.value.selectedTabId)
        assertEquals("windowGone", vm.uiState.value.unavailableReason)
        assertEquals(Wave11FText.Res(R.string.w11f_remote_unavailable_tab_closed), vm.uiState.value.unavailableMessage)
        assertFalse(vm.uiState.value.canTakeControl)

        val preserved = RemoteBrowserViewModel(FakeRemoteBrowserClient(), browserControl(tabId = null))
        preserved.onFrame(RemoteBrowserFrame.Unavailable("private"))
        preserved.onTabs(emptyList(), ownersReady = true)
        assertEquals("private", preserved.uiState.value.unavailableReason)
    }

    @Test
    fun t_RB_4_tapGatingAndLease() {
        assertEquals(RemoteBrowserController.YOU, normalizeRemoteBrowserController("you"))
        assertEquals(RemoteBrowserController.AGENT, normalizeRemoteBrowserController("agent"))
        assertEquals(RemoteBrowserController.ANOTHER_VIEWER, normalizeRemoteBrowserController("anotherViewer"))
        assertEquals(RemoteBrowserController.ANOTHER_VIEWER, normalizeRemoteBrowserController("another-viewer"))
        assertEquals(RemoteBrowserController.NONE, normalizeRemoteBrowserController(null))
        assertEquals(RemoteBrowserController.NONE, normalizeRemoteBrowserController(""))
        assertEquals(RemoteBrowserController.NONE, normalizeRemoteBrowserController("person"))

        val denied = FakeRemoteBrowserClient()
        val cannotOperate = RemoteBrowserViewModel(
            denied,
            browserControl(controller = RemoteBrowserController.YOU, canOperate = false),
        )
        cannotOperate.onFrame(jpeg())
        assertEquals(emptyList<RemoteBrowserInput>(), cannotOperate.tap(200.0, 100.0, 50.0, 50.0))
        assertEquals(0, denied.inputs.size)
        cannotOperate.goBack()
        cannotOperate.goForward()
        cannotOperate.reload()
        assertEquals(0, denied.inputs.size)

        val viewerClient = FakeRemoteBrowserClient()
        val viewer = RemoteBrowserViewModel(
            viewerClient,
            browserControl(controller = RemoteBrowserController.ANOTHER_VIEWER, canOperate = true),
        )
        assertFalse(viewer.uiState.value.canTakeControl)
        viewer.takeControl()
        assertEquals(0, viewerClient.takes.size)

        val client = FakeRemoteBrowserClient()
        val vm = RemoteBrowserViewModel(
            client,
            browserControl(controller = RemoteBrowserController.YOU, canOperate = true, generation = 7),
        )
        assertEquals(emptyList<RemoteBrowserInput>(), vm.tap(200.0, 100.0, 50.0, 50.0))
        assertEquals(0, client.inputs.size)
        vm.onFrame(jpeg())
        val sent = vm.tap(200.0, 100.0, 50.0, 50.0)
        val down = sent[0] as RemoteBrowserInput.Mouse
        val up = sent[1] as RemoteBrowserInput.Mouse
        assertEquals(remoteBrowserTapEvents(ViewportPoint(0, 50)), sent)
        assertEquals(RemoteBrowserInput.Mouse.Action.DOWN, down.action)
        assertEquals(0, down.x)
        assertEquals(50, down.y)
        assertEquals(RemoteBrowserMouseButton.LEFT, down.button)
        assertEquals(1, down.buttons)
        assertEquals(1, down.clickCount)
        assertEquals(0, down.modifiers)
        assertEquals(RemoteBrowserInput.Mouse.Action.UP, up.action)
        assertEquals(0, up.x)
        assertEquals(50, up.y)
        assertEquals(0, up.buttons)
        assertEquals(1, up.clickCount)
        assertEquals(2, client.inputs.size)
        assertEquals(7L, client.inputs[0].generation)
        assertEquals(7L, client.inputs[1].generation)
        assertEquals("thread-1", client.inputs[0].threadId)
        assertEquals("tab-a", client.inputs[0].tabId)
        assertEquals(RemoteBrowserSurface.BROWSER, client.inputs[0].surface)
        vm.goBack()
        vm.goForward()
        vm.reload()
        assertEquals(RemoteBrowserInput.HistoryBack, client.inputs[2].input)
        assertEquals(RemoteBrowserInput.HistoryForward, client.inputs[3].input)
        assertEquals(RemoteBrowserInput.Reload, client.inputs[4].input)

        vm.setCapabilities(phoneMayOperate = false, hostAdvertisesControl = true, hostAdvertisesStop = false)
        assertFalse(vm.uiState.value.canInteract)
        assertEquals(RemoteBrowserController.NONE, vm.uiState.value.control.controller)
        assertTrue(client.releases.isNotEmpty())
        val afterRevoke = client.inputs.size
        assertEquals(emptyList<RemoteBrowserInput>(), vm.tap(200.0, 100.0, 50.0, 50.0))
        assertEquals(afterRevoke, client.inputs.size)
    }


    @Test
    fun t_RB_5_privacyCurtainCopyAndSelectTabRelease() {
        assertEquals("private", REMOTE_BROWSER_PRIVACY_REASON)
        val copy = listOf(
            Triple("private", RemoteBrowserSurface.BROWSER, Wave11FText.Res(R.string.w11f_remote_unavailable_private)),
            Triple("private", RemoteBrowserSurface.DESKTOP, Wave11FText.Res(R.string.w11f_remote_unavailable_private)),
            Triple("paused", RemoteBrowserSurface.BROWSER, Wave11FText.Res(R.string.w11f_remote_unavailable_person_in_control)),
            Triple("person_in_control", RemoteBrowserSurface.DESKTOP, Wave11FText.Res(R.string.w11f_remote_unavailable_person_in_control)),
            Triple("stopped", RemoteBrowserSurface.DESKTOP, Wave11FText.Res(R.string.w11f_remote_computer_use_stopped)),
            Triple("stopped", RemoteBrowserSurface.BROWSER, Wave11FText.Res(R.string.w11f_remote_unavailable_stopped)),
            Triple("windowGone", RemoteBrowserSurface.BROWSER, Wave11FText.Res(R.string.w11f_remote_unavailable_tab_closed)),
            Triple("windowGone", RemoteBrowserSurface.DESKTOP, Wave11FText.Res(R.string.w11f_remote_unavailable_window_closed)),
            Triple("windowUnknown", RemoteBrowserSurface.BROWSER, Wave11FText.Res(R.string.w11f_remote_unavailable_waiting_tab)),
            Triple("windowUnknown", RemoteBrowserSurface.DESKTOP, Wave11FText.Res(R.string.w11f_remote_unavailable_waiting_window)),
            Triple("screenRecordingNotGranted", RemoteBrowserSurface.BROWSER, Wave11FText.Res(R.string.w11f_remote_unavailable_screen_recording)),
            Triple("appNotApproved", RemoteBrowserSurface.DESKTOP, Wave11FText.Res(R.string.w11f_remote_unavailable_app_not_approved)),
            Triple("host_unsupported", RemoteBrowserSurface.BROWSER, Wave11FText.Res(R.string.w11f_remote_unavailable_browser_not_enabled)),
            Triple("unsupported", RemoteBrowserSurface.BROWSER, Wave11FText.Res(R.string.w11f_remote_unavailable_browser_not_enabled)),
            Triple("host_unsupported", RemoteBrowserSurface.DESKTOP, Wave11FText.Res(R.string.w11f_remote_unavailable_not_supported)),
            Triple("unsupported", RemoteBrowserSurface.DESKTOP, Wave11FText.Res(R.string.w11f_remote_unavailable_not_supported)),
            Triple("remote_unsupported", RemoteBrowserSurface.BROWSER, Wave11FText.Res(R.string.w11f_remote_unavailable_remote_unsupported)),
            Triple("permission_denied", RemoteBrowserSurface.BROWSER, Wave11FText.Res(R.string.w11f_remote_unavailable_permission_denied)),
            Triple("not_authorized", RemoteBrowserSurface.DESKTOP, Wave11FText.Res(R.string.w11f_remote_unavailable_permission_denied)),
            Triple("live_access_off", RemoteBrowserSurface.BROWSER, Wave11FText.Res(R.string.w11f_remote_live_access_off_browser)),
            Triple("live_access_off", RemoteBrowserSurface.DESKTOP, Wave11FText.Res(R.string.w11f_remote_live_access_off_desktop)),
            Triple("live_access_view_only", RemoteBrowserSurface.BROWSER, Wave11FText.Res(R.string.w11f_remote_live_access_view_only_browser)),
            Triple("live_access_view_only", RemoteBrowserSurface.DESKTOP, Wave11FText.Res(R.string.w11f_remote_live_access_view_only_desktop)),
            Triple("live_access_revoked", RemoteBrowserSurface.BROWSER, Wave11FText.Res(R.string.w11f_remote_live_access_revoked)),
            Triple("disconnected", RemoteBrowserSurface.BROWSER, Wave11FText.Res(R.string.w11f_remote_unavailable_disconnected)),
            Triple("not-a-known-reason", RemoteBrowserSurface.DESKTOP, Wave11FText.Res(R.string.w11f_remote_unavailable_load_failed)),
        )
        copy.forEach { (reason, surface, expected) ->
            assertEquals(expected, describeRemoteBrowserUnavailable(reason, surface))
        }
        assertEquals(
            Wave11FText.Res(R.string.w11f_remote_live_access_off_browser),
            remoteBrowserLiveAccessMessage(RemoteBrowserLiveAccess.OFF, RemoteBrowserSurface.BROWSER),
        )
        assertEquals(
            Wave11FText.Res(R.string.w11f_remote_live_access_view_only_desktop),
            remoteBrowserLiveAccessMessage(RemoteBrowserLiveAccess.VIEW, RemoteBrowserSurface.DESKTOP),
        )
        assertNull(remoteBrowserLiveAccessMessage(RemoteBrowserLiveAccess.CONTROL, RemoteBrowserSurface.BROWSER))

        val client = FakeRemoteBrowserClient()
        val vm = RemoteBrowserViewModel(
            client,
            browserControl(controller = RemoteBrowserController.YOU, canOperate = true, tabId = "a"),
        )
        vm.onTabs(
            listOf(
                RemoteBrowserTab("a", RemoteBrowserTabOwner.AGENT),
                RemoteBrowserTab("b", RemoteBrowserTabOwner.PERSON),
            ),
            ownersReady = true,
        )
        val frame = jpeg()
        vm.onFrame(frame)
        assertTrue(vm.uiState.value.frame!!.bytes.contentEquals(frame.bytes))
        vm.onFrame(RemoteBrowserFrame.Unavailable("private"))
        assertNull(vm.uiState.value.frame)
        assertTrue(vm.uiState.value.isPrivacyCurtainVisible)
        assertEquals(Wave11FText.Res(R.string.w11f_remote_unavailable_private), vm.uiState.value.unavailableMessage)

        vm.onFrame(jpeg())
        vm.selectTab("missing")
        assertTrue(vm.uiState.value.frame != null)
        assertEquals(0, client.releases.size)
        vm.selectTab("b")
        assertNull(vm.uiState.value.frame)
        assertNull(vm.uiState.value.unavailableReason)
        assertEquals("b", vm.uiState.value.selectedTabId)
        assertEquals(RemoteBrowserController.NONE, vm.uiState.value.control.controller)
        assertEquals(1, client.releases.size)
        assertEquals("thread-1", client.releases[0].threadId)
        assertEquals(RemoteBrowserSurface.BROWSER, client.releases[0].surface)
        assertEquals("a", client.releases[0].tabId)
    }


    @Test
    fun t_RB_6_emergencyStop() {
        assertEquals(
            Wave11FText.Res(R.string.w11f_remote_stop_disclosure_local),
            remoteBrowserStopDisclosure(null),
        )
        assertEquals(
            Wave11FText.Res(R.string.w11f_remote_stop_disclosure_machine, "Mac mini"),
            remoteBrowserStopDisclosure("Mac mini"),
        )
        assertEquals(Wave11FText.Res(R.string.w11f_remote_resume_on_desktop), REMOTE_BROWSER_RESUME_ON_DESKTOP)
        assertEquals(Wave11FText.Res(R.string.w11f_remote_browser_control_stopped), REMOTE_BROWSER_STOPPED_STATUS)

        val hidden = FakeRemoteBrowserClient()
        val hiddenVm = RemoteBrowserViewModel(hidden, browserControl(controller = RemoteBrowserController.YOU, canOperate = true))
        assertFalse(hiddenVm.uiState.value.showStop)
        hiddenVm.emergencyStop()
        assertEquals(0, hidden.stops.size)
        assertEquals(0, hidden.releases.size)
        hiddenVm.setCapabilities(true, true, false)
        hiddenVm.emergencyStop()
        assertEquals(0, hidden.stops.size)

        val parallel = FakeRemoteBrowserClient()
        parallel.stopGate = CompletableDeferred()
        parallel.releaseGate = CompletableDeferred()
        val parallelVm = leasedBrowser(parallel)
        val kept = jpeg()
        parallelVm.onFrame(kept)
        parallelVm.setCapabilities(true, true, true)
        parallelVm.setRemoteMachineName("Mac mini")
        assertEquals("Mac mini", parallelVm.uiState.value.remoteMachineName)
        parallelVm.setAgentStepRunning(true)
        assertTrue(parallelVm.uiState.value.showStop)
        parallelVm.emergencyStop()
        assertEquals(1, parallel.stops.size)
        assertEquals(1, parallel.releases.size)
        assertEquals("Browser control stop requested from mobile live view", parallel.stops[0].reason)
        assertTrue(parallelVm.uiState.value.stopInFlight)
        assertEquals(RemoteBrowserController.NONE, parallelVm.uiState.value.control.controller)
        parallel.stopGate!!.complete(Unit)
        parallel.releaseGate!!.complete(Unit)
        assertFalse(parallelVm.uiState.value.stopInFlight)
        assertTrue(parallelVm.uiState.value.browserStopped)
        assertFalse(parallelVm.uiState.value.showStop)
        assertNull(parallelVm.uiState.value.statusNotice)
        assertNull(parallelVm.uiState.value.errorMessage)
        assertTrue(parallelVm.uiState.value.frame!!.bytes.contentEquals(kept.bytes))
        parallel.takeResult = browserControl(controller = RemoteBrowserController.YOU, canOperate = true, generation = 11)
        parallelVm.takeControl()
        assertFalse(parallelVm.uiState.value.browserStopped)
        assertEquals(11L, parallelVm.uiState.value.control.generation)
        assertTrue(parallelVm.uiState.value.showStop)

        val stopFails = FakeRemoteBrowserClient()
        stopFails.stopError = IllegalStateException("boom")
        stopFails.releaseError = IllegalStateException("release boom")
        val stopFailVm = leasedBrowser(stopFails)
        stopFailVm.onFrame(jpeg())
        stopFailVm.setCapabilities(true, true, true)
        stopFailVm.emergencyStop()
        assertEquals(1, stopFails.stops.size)
        assertEquals(1, stopFails.releases.size)
        assertEquals(Wave11FText.Res(R.string.w11f_remote_could_not_stop_browser_control), stopFailVm.uiState.value.errorMessage)
        assertFalse(stopFailVm.uiState.value.browserStopped)
        assertFalse(stopFailVm.uiState.value.stopInFlight)

        val releaseFails = FakeRemoteBrowserClient()
        releaseFails.releaseError = IllegalStateException("still held")
        val releaseFailVm = leasedBrowser(releaseFails)
        val releaseFrame = jpeg()
        releaseFailVm.onFrame(releaseFrame)
        releaseFailVm.setCapabilities(true, true, true)
        releaseFailVm.emergencyStop()
        assertEquals(Wave11FText.Res(R.string.w11f_remote_stopped_control_may_be_held), releaseFailVm.uiState.value.errorMessage)
        assertTrue(releaseFailVm.uiState.value.browserStopped)
        assertTrue(releaseFailVm.uiState.value.frame!!.bytes.contentEquals(releaseFrame.bytes))
        assertFalse(releaseFailVm.uiState.value.showStop)

        val desktopClient = FakeRemoteBrowserClient()
        val desktop = RemoteBrowserViewModel(
            desktopClient,
            browserControl(controller = RemoteBrowserController.YOU, canOperate = true, surface = RemoteBrowserSurface.DESKTOP),
        ) { 5_000L }
        desktop.onFrame(jpeg())
        desktop.setCapabilities(true, true, true)
        desktop.emergencyStop()
        assertEquals("Emergency stop requested from mobile live view", desktopClient.stops.single().reason)
        assertEquals(RemoteBrowserSurface.DESKTOP, desktopClient.stops.single().surface)
        assertNull(desktop.uiState.value.frame)
        assertEquals("stopped", desktop.uiState.value.unavailableReason)
        assertEquals(Wave11FText.Res(R.string.w11f_remote_computer_use_stopped), desktop.uiState.value.unavailableMessage)
        assertTrue(desktop.uiState.value.desktopStopped)
        assertFalse(desktop.uiState.value.showStop)
        assertEquals(5_000L, desktop.uiState.value.stopAckAtMs)
        desktop.onFrame(jpeg(capturedAtMs = 5_000L))
        assertNull(desktop.uiState.value.frame)
        assertTrue(desktop.uiState.value.desktopStopped)
        desktop.onFrame(jpeg(capturedAtMs = 5_001L))
        assertFalse(desktop.uiState.value.desktopStopped)
        assertNull(desktop.uiState.value.unavailableReason)
        assertTrue(desktop.uiState.value.frame != null)

        val desktopFail = FakeRemoteBrowserClient()
        desktopFail.stopError = IllegalStateException("no")
        val desktopFailVm = RemoteBrowserViewModel(
            desktopFail,
            browserControl(controller = RemoteBrowserController.YOU, canOperate = true, surface = RemoteBrowserSurface.DESKTOP),
        )
        desktopFailVm.setCapabilities(true, true, true)
        desktopFailVm.emergencyStop()
        assertEquals(Wave11FText.Res(R.string.w11f_remote_could_not_stop_computer_use), desktopFailVm.uiState.value.errorMessage)
        assertFalse(desktopFailVm.uiState.value.desktopStopped)

        val disconnected = FakeRemoteBrowserClient()
        val disconnectedVm = leasedBrowser(disconnected)
        disconnectedVm.setCapabilities(true, true, true)
        disconnectedVm.onDisconnected()
        assertEquals("disconnected", disconnectedVm.uiState.value.unavailableReason)
        assertFalse(disconnectedVm.uiState.value.showStop)
        disconnectedVm.emergencyStop()
        assertEquals(0, disconnected.stops.size)
    }

    @Test
    fun t_RB_7_scrollPanToWheel() {
        val client = FakeRemoteBrowserClient()
        val vm = RemoteBrowserViewModel(
            client,
            browserControl(
                controller = RemoteBrowserController.YOU,
                canOperate = true,
                viewportWidth = 200,
                viewportHeight = 200,
            ),
        )
        vm.onFrame(jpeg(width = 100, height = 100))
        assertNull(vm.scroll(100.0, 100.0, 40.0, 40.0, 40.0, 40.0, 47.0, 40.0))
        assertEquals(0, client.inputs.size)

        val wheel = vm.scroll(100.0, 100.0, 50.0, 50.0, 50.0, 50.0, 50.0, 30.0)
        val up = wheel as RemoteBrowserInput.Wheel
        assertEquals(0.0, up.deltaX, 0.0)
        assertEquals(40.0, up.deltaY, 0.0)
        assertEquals(100, up.x)
        assertEquals(60, up.y)
        assertEquals(up, client.inputs.single().input)
        assertEquals(3L, client.inputs.single().generation)

        val boundary = vm.scroll(100.0, 100.0, 10.0, 10.0, 10.0, 10.0, 18.0, 10.0) as RemoteBrowserInput.Wheel
        assertEquals(-16.0, boundary.deltaX, 0.0)
        assertEquals(0.0, boundary.deltaY, 0.0)

        val desktopClient = FakeRemoteBrowserClient()
        val desktop = RemoteBrowserViewModel(
            desktopClient,
            browserControl(
                controller = RemoteBrowserController.YOU,
                canOperate = true,
                surface = RemoteBrowserSurface.DESKTOP,
                viewportWidth = 200,
                viewportHeight = 200,
            ),
        )
        desktop.onFrame(jpeg(width = 100, height = 100))
        assertNull(desktop.scroll(100.0, 100.0, 50.0, 50.0, 50.0, 50.0, 50.0, 20.0))
        assertEquals(0, desktopClient.inputs.size)

        val idleClient = FakeRemoteBrowserClient()
        val idle = RemoteBrowserViewModel(
            idleClient,
            browserControl(viewportWidth = 200, viewportHeight = 200),
        )
        idle.onFrame(jpeg(width = 100, height = 100))
        assertNull(idle.scroll(100.0, 100.0, 50.0, 50.0, 50.0, 50.0, 50.0, 20.0))
        assertEquals(0, idleClient.inputs.size)
    }

    @Test
    fun t_RB_8_releaseRetryBackoff() {
        assertEquals(listOf(250L, 500L, 1000L, 2000L, 4000L, 5000L), REMOTE_BROWSER_RELEASE_RETRY_DELAYS_MS)
        listOf(250L, 500L, 1000L, 2000L, 4000L, 5000L, 5000L).forEachIndexed { attempt, delay ->
            assertEquals(delay, remoteBrowserReleaseRetryDelayMs(attempt))
        }
        val dispatcher = StandardTestDispatcher()
        Dispatchers.setMain(dispatcher)
        runTest(dispatcher) {
            val client = FakeRemoteBrowserClient()
            client.releaseError = IllegalStateException("release failed")
            val vm = RemoteBrowserViewModel(client, browserControl(controller = RemoteBrowserController.YOU, canOperate = true))
            vm.releaseControl()
            dispatcher.scheduler.runCurrent()
            assertEquals(1, client.releases.size)
            assertEquals(1, vm.uiState.value.pendingReleaseCount)
            assertFalse(vm.uiState.value.canTakeControl)
            assertEquals(RemoteBrowserController.NONE, vm.uiState.value.control.controller)
            dispatcher.scheduler.advanceTimeBy(249)
            dispatcher.scheduler.runCurrent()
            assertEquals(1, client.releases.size)
            dispatcher.scheduler.advanceTimeBy(1)
            dispatcher.scheduler.runCurrent()
            assertEquals(2, client.releases.size)
            assertEquals(1, vm.uiState.value.pendingReleaseCount)
            assertFalse(vm.uiState.value.canTakeControl)
            client.releaseError = null
            dispatcher.scheduler.advanceTimeBy(500)
            dispatcher.scheduler.runCurrent()
            assertEquals(3, client.releases.size)
            assertEquals(0, vm.uiState.value.pendingReleaseCount)
            assertTrue(vm.uiState.value.canTakeControl)

            val cancelClient = FakeRemoteBrowserClient()
            cancelClient.releaseError = IllegalStateException("release failed")
            val cancelVm = RemoteBrowserViewModel(
                cancelClient,
                browserControl(controller = RemoteBrowserController.YOU, canOperate = true),
            )
            cancelVm.onFrame(jpeg())
            cancelVm.releaseControl()
            dispatcher.scheduler.runCurrent()
            assertEquals(1, cancelClient.releases.size)
            cancelVm.onDisconnected()
            dispatcher.scheduler.runCurrent()
            dispatcher.scheduler.advanceTimeBy(30_000)
            dispatcher.scheduler.runCurrent()
            assertEquals(1, cancelClient.releases.size)
            assertEquals(0, cancelVm.uiState.value.pendingReleaseCount)
            assertEquals("disconnected", cancelVm.uiState.value.unavailableReason)
            assertNull(cancelVm.uiState.value.frame)
            assertFalse(cancelVm.uiState.value.control.canOperate)
        }
    }


    @Test
    fun t_RB_9_statusNoticeAndTextDraft() {
        val another = RemoteBrowserViewModel(
            FakeRemoteBrowserClient(),
            browserControl(controller = RemoteBrowserController.ANOTHER_VIEWER),
        )
        another.setCapabilities(false, false, false)
        another.setLiveAccess(RemoteBrowserLiveAccess.VIEW)
        assertEquals(Wave11FText.Res(R.string.w11f_remote_another_viewer_in_control), another.uiState.value.statusNotice)

        val permission = RemoteBrowserViewModel(FakeRemoteBrowserClient(), browserControl())
        permission.setCapabilities(false, false, false)
        permission.setLiveAccess(RemoteBrowserLiveAccess.VIEW)
        assertEquals(Wave11FText.Res(R.string.w11f_remote_no_permission_take_control), permission.uiState.value.statusNotice)

        val host = RemoteBrowserViewModel(FakeRemoteBrowserClient(), browserControl())
        host.setCapabilities(true, false, false)
        assertEquals(Wave11FText.Res(R.string.w11f_remote_live_control_not_enabled), host.uiState.value.statusNotice)
        host.onFrame(RemoteBrowserFrame.Unavailable("private"))
        assertNull(host.uiState.value.statusNotice)

        val viewBrowser = RemoteBrowserViewModel(FakeRemoteBrowserClient(), browserControl())
        viewBrowser.setLiveAccess(RemoteBrowserLiveAccess.VIEW)
        assertEquals(
            Wave11FText.Res(R.string.w11f_remote_live_access_view_only_browser),
            viewBrowser.uiState.value.statusNotice,
        )
        val viewDesktop = RemoteBrowserViewModel(
            FakeRemoteBrowserClient(),
            browserControl(surface = RemoteBrowserSurface.DESKTOP),
        )
        viewDesktop.setLiveAccess(RemoteBrowserLiveAccess.VIEW)
        assertEquals(
            Wave11FText.Res(R.string.w11f_remote_live_access_view_only_desktop),
            viewDesktop.uiState.value.statusNotice,
        )
        assertNull(RemoteBrowserViewModel(FakeRemoteBrowserClient(), browserControl()).uiState.value.statusNotice)

        val stopped = FakeRemoteBrowserClient()
        val stoppedVm = leasedBrowser(stopped)
        stoppedVm.setCapabilities(true, true, true)
        stoppedVm.emergencyStop()
        assertTrue(stoppedVm.uiState.value.browserStopped)
        assertNull(stoppedVm.uiState.value.statusNotice)
        stoppedVm.setLiveAccess(RemoteBrowserLiveAccess.VIEW)
        assertTrue(stoppedVm.uiState.value.browserStopped)
        assertEquals(
            Wave11FText.Res(R.string.w11f_remote_live_access_view_only_browser),
            stoppedVm.uiState.value.statusNotice,
        )

        val client = FakeRemoteBrowserClient()
        val vm = RemoteBrowserViewModel(client, browserControl())
        vm.updateTextDraft("hello")
        vm.sendTextDraft()
        assertEquals(0, client.inputs.size)
        assertEquals("hello", vm.uiState.value.textDraft)
        vm.onControlState(browserControl(controller = RemoteBrowserController.YOU, canOperate = true, generation = 4))
        vm.sendTextDraft()
        val textInput = client.inputs.single()
        assertEquals(RemoteBrowserInput.Text("hello"), textInput.input)
        assertEquals(4L, textInput.generation)
        assertEquals("", vm.uiState.value.textDraft)
        vm.sendTextDraft()
        assertEquals(1, client.inputs.size)
        vm.updateTextDraft(" ")
        vm.sendTextDraft()
        assertEquals(RemoteBrowserInput.Text(" "), client.inputs[1].input)
        assertEquals("", vm.uiState.value.textDraft)
    }

    @Test
    fun t_RB_10_takeControlBlockedReasons() {
        val blocked = listOf(
            "disconnected",
            "host_unsupported",
            "remote_unsupported",
            "permission_denied",
            "stopped",
            "windowGone",
            "live_access_off",
            "live_access_view_only",
            "live_access_revoked",
            "live_access_custom",
        )
        blocked.forEach { reason ->
            assertTrue(remoteBrowserReasonBlocksTakeControl(reason))
            val client = FakeRemoteBrowserClient()
            val vm = RemoteBrowserViewModel(client, browserControl())
            vm.onFrame(RemoteBrowserFrame.Unavailable(reason))
            assertTrue(vm.uiState.value.takeControlBlocked)
            assertFalse(vm.uiState.value.canTakeControl)
            vm.takeControl()
            assertEquals(0, client.takes.size)
        }
        assertFalse(remoteBrowserReasonBlocksTakeControl(null))
        assertFalse(remoteBrowserReasonBlocksTakeControl("private"))
        assertFalse(remoteBrowserReasonBlocksTakeControl("paused"))
        assertFalse(remoteBrowserReasonBlocksTakeControl("live_access"))

        val allowed = FakeRemoteBrowserClient()
        val allowedVm = RemoteBrowserViewModel(allowed, browserControl())
        allowedVm.onFrame(RemoteBrowserFrame.Unavailable("private"))
        assertFalse(allowedVm.uiState.value.takeControlBlocked)
        assertTrue(allowedVm.uiState.value.canTakeControl)
        allowed.takeError = IllegalStateException("host refused")
        allowedVm.takeControl()
        assertEquals(1, allowed.takes.size)
        assertEquals(Wave11FText.Raw("host refused"), allowedVm.uiState.value.errorMessage)
        assertFalse(allowedVm.uiState.value.takeInFlight)

        val blank = FakeRemoteBrowserClient()
        blank.takeError = IllegalStateException("   ")
        val blankVm = RemoteBrowserViewModel(blank, browserControl())
        blankVm.takeControl()
        assertEquals(Wave11FText.Res(R.string.w11f_remote_could_not_take_control), blankVm.uiState.value.errorMessage)

        val inflight = FakeRemoteBrowserClient()
        inflight.takeGate = CompletableDeferred()
        val inflightVm = RemoteBrowserViewModel(inflight, browserControl())
        inflightVm.takeControl()
        assertTrue(inflightVm.uiState.value.takeInFlight)
        assertFalse(inflightVm.uiState.value.canTakeControl)
        inflightVm.takeControl()
        assertEquals(1, inflight.takes.size)
        inflight.takeGate!!.complete(browserControl(controller = RemoteBrowserController.YOU, canOperate = true))
        assertFalse(inflightVm.uiState.value.takeInFlight)
        assertTrue(inflightVm.uiState.value.hasControlLease)
        assertFalse(inflightVm.uiState.value.browserStopped)
    }


    @Test
    fun t_RB_11_submitAddressAndOpenedTab() {
        val idleClient = FakeRemoteBrowserClient()
        val idle = RemoteBrowserViewModel(idleClient, browserControl())
        idle.updateAddress("example.com")
        idle.submitAddress()
        assertEquals(0, idleClient.opens.size)
        assertNull(idle.uiState.value.addressError)
        assertEquals("example.com", idle.uiState.value.addressText)

        val leased = FakeRemoteBrowserClient()
        val vm = leasedBrowser(leased)
        vm.updateAddress("   ")
        vm.submitAddress()
        assertEquals(0, leased.opens.size)
        vm.updateAddress("hello world")
        vm.submitAddress()
        assertEquals(0, leased.opens.size)
        assertEquals(Wave11FText.Res(R.string.w11f_remote_address_unsupported), vm.uiState.value.addressError)
        leased.openError = IllegalStateException("  ")
        vm.updateAddress("example.com")
        vm.submitAddress()
        assertEquals(1, leased.opens.size)
        assertEquals(Wave11FText.Res(R.string.w11f_remote_could_not_open_address), vm.uiState.value.errorMessage)
        assertFalse(vm.uiState.value.addressOpening)
        leased.openError = IllegalStateException("host down")
        vm.submitAddress()
        assertEquals(Wave11FText.Raw("host down"), vm.uiState.value.errorMessage)

        val switchClient = FakeRemoteBrowserClient()
        switchClient.openGate = CompletableDeferred()
        val switchVm = RemoteBrowserViewModel(
            switchClient,
            browserControl(controller = RemoteBrowserController.YOU, canOperate = true, tabId = "a"),
        )
        switchVm.onTabs(
            listOf(
                RemoteBrowserTab("a", RemoteBrowserTabOwner.AGENT),
                RemoteBrowserTab("b", RemoteBrowserTabOwner.PERSON),
            ),
            ownersReady = true,
        )
        switchVm.onFrame(jpeg())
        switchVm.updateAddress("  example.com  ")
        switchVm.submitAddress()
        assertTrue(switchVm.uiState.value.addressOpening)
        assertEquals("https://example.com/", switchClient.opens.single().url)
        switchClient.openGate!!.complete(
            RemoteBrowserOpenResult(
                control = browserControl(controller = RemoteBrowserController.YOU, canOperate = true, tabId = "b", generation = 9),
                openedTabId = "b",
            ),
        )
        assertFalse(switchVm.uiState.value.addressOpening)
        assertNull(switchVm.uiState.value.addressError)
        assertEquals("b", switchVm.uiState.value.selectedTabId)
        assertEquals(listOf("a", "b"), switchVm.uiState.value.tabs.map { it.tabId })
        assertNull(switchVm.uiState.value.frame)
        assertTrue(switchClient.releases.isNotEmpty())
        assertEquals(9L, switchVm.uiState.value.control.generation)

        val stayClient = FakeRemoteBrowserClient()
        val stay = leasedBrowser(stayClient)
        stay.onTabs(
            listOf(
                RemoteBrowserTab("a", RemoteBrowserTabOwner.AGENT),
                RemoteBrowserTab("b", RemoteBrowserTabOwner.PERSON),
            ),
            ownersReady = true,
        )
        val stayFrame = jpeg(bytes = byteArrayOf(4, 5, 6))
        stay.onFrame(stayFrame)
        val releasesBefore = stayClient.releases.size
        stayClient.openResult = RemoteBrowserOpenResult(
            control = browserControl(controller = RemoteBrowserController.YOU, canOperate = true, tabId = "a"),
            openedTabId = "missing",
        )
        stay.updateAddress("example.com")
        stay.submitAddress()
        assertEquals("a", stay.uiState.value.selectedTabId)
        assertEquals(listOf("a", "b"), stay.uiState.value.tabs.map { it.tabId })
        assertTrue(stay.uiState.value.frame!!.bytes.contentEquals(stayFrame.bytes))
        assertEquals(releasesBefore, stayClient.releases.size)

        val coldClient = FakeRemoteBrowserClient()
        val cold = leasedBrowser(coldClient)
        cold.onTabs(listOf(RemoteBrowserTab("a", RemoteBrowserTabOwner.AGENT)), ownersReady = false)
        cold.onFrame(jpeg())
        coldClient.openResult = RemoteBrowserOpenResult(
            control = browserControl(controller = RemoteBrowserController.YOU, canOperate = true),
            openedTabId = "new-tab",
        )
        cold.updateAddress("example.com")
        cold.submitAddress()
        assertEquals("new-tab", cold.uiState.value.selectedTabId)
        assertTrue(cold.uiState.value.tabs.isEmpty())
        assertNull(cold.uiState.value.frame)
    }

    @Test
    fun t_RB_12_cursorPredicate() {
        val visible = RemoteBrowserCursor(0.25, 0.75, "moving")
        assertTrue(shouldDrawRemoteBrowserCursor(visible, interacting = false, unavailableReason = null))
        assertTrue(shouldDrawRemoteBrowserCursor(RemoteBrowserCursor(0.0, 1.0, null), false, null))
        assertFalse(shouldDrawRemoteBrowserCursor(null, false, null))
        assertFalse(shouldDrawRemoteBrowserCursor(visible, interacting = true, unavailableReason = null))
        assertFalse(shouldDrawRemoteBrowserCursor(visible, false, "private"))
        assertFalse(shouldDrawRemoteBrowserCursor(RemoteBrowserCursor(0.2, 0.2, "hidden"), false, null))
        assertFalse(shouldDrawRemoteBrowserCursor(RemoteBrowserCursor(0.2, 0.2, "yielded"), false, null))
        assertFalse(shouldDrawRemoteBrowserCursor(RemoteBrowserCursor(-0.01, 0.2, null), false, null))
        assertFalse(shouldDrawRemoteBrowserCursor(RemoteBrowserCursor(1.01, 0.2, null), false, null))
        assertFalse(shouldDrawRemoteBrowserCursor(RemoteBrowserCursor(Double.NaN, 0.2, null), false, null))

        val left = jpeg(cursor = visible)
        val right = jpeg(bytes = byteArrayOf(1, 2, 3), cursor = RemoteBrowserCursor(0.25, 0.75, "moving"))
        assertEquals(left, right)
        assertEquals(left.hashCode(), right.hashCode())
        assertFalse(left == jpeg(cursor = RemoteBrowserCursor(0.9, 0.1, "moving")))
        assertFalse(left == jpeg(bytes = byteArrayOf(9), cursor = visible))

        val vm = RemoteBrowserViewModel(FakeRemoteBrowserClient(), browserControl())
        vm.onFrame(left)
        assertTrue(vm.uiState.value.showsCursor)
        vm.onControlState(browserControl(controller = RemoteBrowserController.YOU, canOperate = true))
        assertTrue(vm.uiState.value.canInteract)
        assertFalse(vm.uiState.value.showsCursor)
    }

    @Test
    fun t_RB_13_liveAccessOff() {
        val client = FakeRemoteBrowserClient()
        val vm = leasedBrowser(client)
        vm.onFrame(jpeg())
        vm.setLiveAccess(RemoteBrowserLiveAccess.OFF)
        assertEquals("live_access_off", vm.uiState.value.unavailableReason)
        assertNull(vm.uiState.value.frame)
        assertEquals(
            Wave11FText.Res(R.string.w11f_remote_live_access_off_browser),
            vm.uiState.value.unavailableMessage,
        )
        assertNull(vm.uiState.value.statusNotice)
        assertFalse(vm.uiState.value.canTakeControl)
        assertTrue(vm.uiState.value.showsAddressBar)
        assertFalse(vm.uiState.value.canInteract)
        assertEquals(RemoteBrowserController.NONE, vm.uiState.value.control.controller)
        assertTrue(client.releases.isNotEmpty())
        vm.onFrame(jpeg(seq = 2))
        assertNull(vm.uiState.value.frame)
        assertEquals("live_access_off", vm.uiState.value.unavailableReason)
        vm.setLiveAccess(RemoteBrowserLiveAccess.CONTROL)
        assertNull(vm.uiState.value.unavailableReason)
        assertTrue(vm.uiState.value.showsAddressBar)
        assertTrue(vm.uiState.value.canTakeControl)
        assertFalse(vm.uiState.value.canInteract)

        val desktop = RemoteBrowserViewModel(FakeRemoteBrowserClient(), browserControl(surface = RemoteBrowserSurface.DESKTOP))
        desktop.setLiveAccess(RemoteBrowserLiveAccess.OFF)
        assertEquals(Wave11FText.Res(R.string.w11f_remote_live_access_off_desktop), desktop.uiState.value.unavailableMessage)
        assertFalse(desktop.uiState.value.showsAddressBar)

        val viewed = leasedBrowser(FakeRemoteBrowserClient())
        val viewedFrame = jpeg(bytes = byteArrayOf(7, 7))
        viewed.onFrame(viewedFrame)
        viewed.setLiveAccess(RemoteBrowserLiveAccess.VIEW)
        assertTrue(viewed.uiState.value.frame!!.bytes.contentEquals(viewedFrame.bytes))
        assertEquals(
            Wave11FText.Res(R.string.w11f_remote_live_access_view_only_browser),
            viewed.uiState.value.statusNotice,
        )
        assertFalse(viewed.uiState.value.showsAddressBar)
        assertFalse(viewed.uiState.value.canInteract)
        viewed.onFrame(jpeg(bytes = byteArrayOf(8, 8), seq = 3))
        assertTrue(viewed.uiState.value.frame!!.bytes.contentEquals(byteArrayOf(8, 8)))

        val curtain = RemoteBrowserViewModel(FakeRemoteBrowserClient(), browserControl())
        curtain.onFrame(RemoteBrowserFrame.Unavailable("private"))
        curtain.setLiveAccess(RemoteBrowserLiveAccess.CONTROL)
        assertEquals("private", curtain.uiState.value.unavailableReason)
    }


    @Test
    fun t_DP_1_kindCapabilitiesAndHardware() {
        assertEquals(DevicePreviewKind.IOS_SIMULATOR, devicePreviewKind(DevicePlatform.IOS, physical = false))
        assertEquals(DevicePreviewKind.IOS_PHYSICAL, devicePreviewKind(DevicePlatform.IOS, physical = true))
        assertEquals(DevicePreviewKind.ANDROID_EMULATOR, devicePreviewKind(DevicePlatform.ANDROID, physical = false))
        assertEquals(DevicePreviewKind.ANDROID_PHYSICAL, devicePreviewKind(DevicePlatform.ANDROID, physical = true))
        assertEquals(
            DevicePreviewCapabilities(canRotate = true, canShutdown = true, canBack = false, usesHubStream = true, isPhysicalIos = false),
            devicePreviewCapabilities(DevicePreviewKind.IOS_SIMULATOR, hasDeviceRecord = true),
        )
        assertEquals(
            DevicePreviewCapabilities(canRotate = false, canShutdown = false, canBack = false, usesHubStream = false, isPhysicalIos = true),
            devicePreviewCapabilities(DevicePreviewKind.IOS_PHYSICAL, hasDeviceRecord = true),
        )
        assertEquals(
            DevicePreviewCapabilities(canRotate = false, canShutdown = true, canBack = true, usesHubStream = true, isPhysicalIos = false),
            devicePreviewCapabilities(DevicePreviewKind.ANDROID_EMULATOR, hasDeviceRecord = true),
        )
        assertEquals(
            DevicePreviewCapabilities(canRotate = false, canShutdown = false, canBack = true, usesHubStream = true, isPhysicalIos = false),
            devicePreviewCapabilities(DevicePreviewKind.ANDROID_PHYSICAL, hasDeviceRecord = true),
        )
        listOf(DevicePreviewKind.IOS_SIMULATOR, DevicePreviewKind.IOS_PHYSICAL, DevicePreviewKind.ANDROID_EMULATOR, DevicePreviewKind.ANDROID_PHYSICAL).forEach { kind ->
            assertFalse(devicePreviewCapabilities(kind, hasDeviceRecord = false).canShutdown)
            assertEquals(DeviceInput.Button(DeviceHardwareButton.HOME), deviceHardwareInput(kind, DeviceHardwareButton.HOME))
        }
        assertEquals(DeviceInput.Button(DeviceHardwareButton.APP_SWITCHER), deviceHardwareInput(DevicePreviewKind.IOS_SIMULATOR, DeviceHardwareButton.APP_SWITCHER))
        assertEquals(DeviceInput.Button(DeviceHardwareButton.ROTATE), deviceHardwareInput(DevicePreviewKind.IOS_SIMULATOR, DeviceHardwareButton.ROTATE))
        assertNull(deviceHardwareInput(DevicePreviewKind.IOS_SIMULATOR, DeviceHardwareButton.BACK))
        assertEquals(PHYSICAL_IOS_APP_SWITCHER_SWIPE, deviceHardwareInput(DevicePreviewKind.IOS_PHYSICAL, DeviceHardwareButton.APP_SWITCHER))
        assertNull(deviceHardwareInput(DevicePreviewKind.IOS_PHYSICAL, DeviceHardwareButton.BACK))
        assertNull(deviceHardwareInput(DevicePreviewKind.IOS_PHYSICAL, DeviceHardwareButton.ROTATE))
        assertEquals(DeviceInput.Button(DeviceHardwareButton.BACK), deviceHardwareInput(DevicePreviewKind.ANDROID_EMULATOR, DeviceHardwareButton.BACK))
        assertEquals(DeviceInput.Button(DeviceHardwareButton.APP_SWITCHER), deviceHardwareInput(DevicePreviewKind.ANDROID_EMULATOR, DeviceHardwareButton.APP_SWITCHER))
        assertNull(deviceHardwareInput(DevicePreviewKind.ANDROID_EMULATOR, DeviceHardwareButton.ROTATE))
        assertEquals(DeviceInput.Button(DeviceHardwareButton.BACK), deviceHardwareInput(DevicePreviewKind.ANDROID_PHYSICAL, DeviceHardwareButton.BACK))
        assertEquals(DeviceInput.Button(DeviceHardwareButton.APP_SWITCHER), deviceHardwareInput(DevicePreviewKind.ANDROID_PHYSICAL, DeviceHardwareButton.APP_SWITCHER))
        assertNull(deviceHardwareInput(DevicePreviewKind.ANDROID_PHYSICAL, DeviceHardwareButton.ROTATE))
    }

    @Test
    fun t_DP_2_keysSelectionAndNames() {
        val named = devicePreview(name = "  Pixel  ", version = " 14 ", hostLabel = " Studio ")
        assertEquals(Wave11FText.Raw("Pixel"), named.displayName)
        assertEquals("14 · Studio", named.description)
        assertEquals(Wave11FText.Res(R.string.w11f_device_screen_ios_simulator), named.screenLabel)
        assertEquals(DevicePreviewKind.IOS_SIMULATOR, named.kind)
        assertEquals(Wave11FText.Res(R.string.w11f_device_default_iphone), devicePreview(platform = DevicePlatform.IOS, physical = true, name = null).displayName)
        assertEquals(Wave11FText.Res(R.string.w11f_device_screen_iphone), devicePreview(platform = DevicePlatform.IOS, physical = true).screenLabel)
        assertEquals(Wave11FText.Res(R.string.w11f_device_default_ios_simulator), devicePreview(name = "   ").displayName)
        assertEquals(Wave11FText.Res(R.string.w11f_device_default_android_physical), devicePreview(platform = DevicePlatform.ANDROID, physical = true, name = "").displayName)
        assertEquals(Wave11FText.Res(R.string.w11f_device_screen_android_physical), devicePreview(platform = DevicePlatform.ANDROID, physical = true).screenLabel)
        assertEquals(Wave11FText.Res(R.string.w11f_device_default_android_emulator), devicePreview(platform = DevicePlatform.ANDROID, physical = false, name = null).displayName)
        assertEquals(Wave11FText.Res(R.string.w11f_device_screen_android_emulator), devicePreview(platform = DevicePlatform.ANDROID, physical = false).screenLabel)
        assertEquals("Studio", devicePreview(version = " ", hostLabel = "Studio").description)
        assertEquals("", devicePreview(version = " ", hostLabel = "  ").description)

        val left = devicePreview(hostId = "h1", deviceId = "d")
        val right = devicePreview(hostId = "h2", deviceId = "d")
        assertFalse(left.key == right.key)
        val otherThread = devicePreview(threadId = "other", deviceId = "x")
        assertEquals(listOf(left, right), threadDevicePreviews(listOf(otherThread, left, right), "thread-1"))
        assertEquals(right, selectDevicePreview(listOf(left, right), right.key))
        assertEquals(left, selectDevicePreview(listOf(left, right), DevicePreviewKey("missing", "d")))
        assertEquals(left, selectDevicePreview(listOf(left, right), null))
        assertNull(selectDevicePreview(emptyList(), null))

        val client = FakeDevicePreviewClient()
        val vm = DevicePreviewViewModel(client, "thread-1")
        vm.setDevices(listOf(left, right, otherThread))
        assertEquals(listOf(left.key, right.key), vm.uiState.value.previews.map { it.key })
        assertEquals(left.key, vm.uiState.value.selectedKey)
        vm.onFrame(byteArrayOf(1), 2, 3)
        vm.selectDevice(DevicePreviewKey("nope", "nope"))
        assertEquals(left.key, vm.uiState.value.selectedKey)
        assertTrue(vm.uiState.value.frame!!.contentEquals(byteArrayOf(1)))
        vm.selectDevice(right.key)
        assertEquals(right.key, vm.uiState.value.selectedKey)
        assertNull(vm.uiState.value.frame)
        assertFalse(vm.uiState.value.inputConnected)
        vm.onFrame(byteArrayOf(2), 2, 3)
        vm.setDevices(listOf(right, left))
        assertEquals(right.key, vm.uiState.value.selectedKey)
        assertTrue(vm.uiState.value.frame!!.contentEquals(byteArrayOf(2)))
        vm.setDevices(listOf(left))
        assertEquals(left.key, vm.uiState.value.selectedKey)
        assertNull(vm.uiState.value.frame)
    }

    @Test
    fun t_DP_3_normalizeDeviceFramePoint() {
        val inside = normalizeDeviceFramePoint(100.0, 0.0, 100.0, 200.0, 150.0, 50.0)
        assertEquals(0.5, inside!!.x, 0.0)
        assertEquals(0.25, inside.y, 0.0)
        val clamped = normalizeDeviceFramePoint(100.0, 0.0, 100.0, 200.0, -10.0, 500.0)
        assertEquals(0.0, clamped!!.x, 0.0)
        assertEquals(1.0, clamped.y, 0.0)
        assertNull(normalizeDeviceFramePoint(0.0, 0.0, 0.0, 200.0, 1.0, 1.0))
        assertNull(normalizeDeviceFramePoint(0.0, 0.0, 100.0, Double.NaN, 1.0, 1.0))
    }

    @Test
    fun t_DP_4_remapIosTouch() {
        val point = normalizeDeviceFramePoint(0.0, 0.0, 100.0, 100.0, 25.0, 75.0)!!
        assertEquals(0.25, point.x, 0.0)
        assertEquals(0.75, point.y, 0.0)
        val left = remapIosTouch(point, DeviceOrientation.LANDSCAPE_LEFT, portraitFramebuffer = true)
        assertEquals(0.75, left.x, 0.0)
        assertEquals(0.75, left.y, 0.0)
        val right = remapIosTouch(point, DeviceOrientation.LANDSCAPE_RIGHT, portraitFramebuffer = true)
        assertEquals(0.25, right.x, 0.0)
        assertEquals(0.25, right.y, 0.0)
        val upside = remapIosTouch(point, DeviceOrientation.PORTRAIT_UPSIDE_DOWN, portraitFramebuffer = true)
        assertEquals(0.75, upside.x, 0.0)
        assertEquals(0.25, upside.y, 0.0)
        val portrait = remapIosTouch(point, DeviceOrientation.PORTRAIT, portraitFramebuffer = true)
        assertEquals(0.25, portrait.x, 0.0)
        assertEquals(0.75, portrait.y, 0.0)
        val flat = remapIosTouch(point, DeviceOrientation.LANDSCAPE_LEFT, portraitFramebuffer = false)
        assertEquals(0.25, flat.x, 0.0)
        assertEquals(0.75, flat.y, 0.0)
    }


    @Test
    fun t_DP_4b_viewModelRemapUsesScreenSize() {
        val client = FakeDevicePreviewClient()
        val vm = DevicePreviewViewModel(client, "thread-1")
        vm.setDevices(listOf(devicePreview(platform = DevicePlatform.IOS, physical = false)))
        vm.onFrame(byteArrayOf(1), 10, 20)
        vm.onOrientation(DeviceOrientation.LANDSCAPE_LEFT)
        assertEquals(0, vm.uiState.value.screenWidth)
        assertEquals(0, vm.uiState.value.screenHeight)
        assertTrue(vm.uiState.value.canControl)
        val unmapped = DeviceInput.Touch(DeviceTouchPhase.BEGIN, 0.25, 0.75)
        assertEquals(unmapped, vm.touch(DeviceTouchPhase.BEGIN, 0.0, 0.0, 100.0, 100.0, 25.0, 75.0))
        assertEquals(unmapped, client.inputs.last().second)
        vm.onScreenSize(100, 100)
        val remapped = DeviceInput.Touch(DeviceTouchPhase.BEGIN, 0.75, 0.75)
        assertEquals(remapped, vm.touch(DeviceTouchPhase.BEGIN, 0.0, 0.0, 100.0, 100.0, 25.0, 75.0))
        vm.onScreenSize(200, 100)
        assertEquals(unmapped, vm.touch(DeviceTouchPhase.BEGIN, 0.0, 0.0, 100.0, 100.0, 25.0, 75.0))
        vm.onScreenSize(0, 0)
        assertEquals(unmapped, vm.touch(DeviceTouchPhase.BEGIN, 0.0, 0.0, 100.0, 100.0, 25.0, 75.0))
        vm.onScreenSize(100, 200)
        vm.onOrientation(DeviceOrientation.PORTRAIT)
        assertEquals(unmapped, vm.touch(DeviceTouchPhase.BEGIN, 0.0, 0.0, 100.0, 100.0, 25.0, 75.0))

        val androidClient = FakeDevicePreviewClient()
        val android = DevicePreviewViewModel(androidClient, "thread-1")
        android.setDevices(listOf(devicePreview(platform = DevicePlatform.ANDROID, physical = false, deviceId = "emu")))
        android.onFrame(byteArrayOf(1), 10, 20)
        android.onScreenSize(100, 200)
        android.onOrientation(DeviceOrientation.LANDSCAPE_LEFT)
        assertEquals(unmapped, android.touch(DeviceTouchPhase.BEGIN, 0.0, 0.0, 100.0, 100.0, 25.0, 75.0))
        assertEquals(unmapped, androidClient.inputs.single().second)
    }

    @Test
    fun t_DP_5_physicalTapAndAppSwitcher() {
        val tap = mapPhysicalIosTap(200.0, 100.0, 100.0, 100.0, 50.0, 50.0)
        assertEquals(0.0, tap!!.x, 0.0)
        assertEquals(0.5, tap.y, 0.0)
        val third = mapPhysicalIosTap(300.0, 100.0, 100.0, 100.0, 100.0 + (100.0 / 3.0), 50.0)
        assertEquals("0.3333", String.format(Locale.US, "%.4f", third!!.x))
        assertEquals("0.5000", String.format(Locale.US, "%.4f", third.y))
        assertNull(mapPhysicalIosTap(200.0, 100.0, 100.0, 100.0, Double.NaN, 0.0))
        assertEquals(DeviceInput.Swipe(0.5, 0.98, 0.5, 0.55, 450), PHYSICAL_IOS_APP_SWITCHER_SWIPE)

        val client = FakeDevicePreviewClient()
        val vm = DevicePreviewViewModel(client, "thread-1")
        vm.setDevices(listOf(devicePreview(platform = DevicePlatform.IOS, physical = true, deviceId = "phone")))
        vm.onFrame(byteArrayOf(1), 100, 100)
        assertTrue(vm.uiState.value.canControl)
        assertNull(vm.touch(DeviceTouchPhase.BEGIN, 0.0, 0.0, 100.0, 100.0, 10.0, 10.0))
        assertEquals(0, client.inputs.size)
        val swipe = vm.pressButton(DeviceHardwareButton.APP_SWITCHER)
        assertEquals(PHYSICAL_IOS_APP_SWITCHER_SWIPE, swipe)
        assertEquals(PHYSICAL_IOS_APP_SWITCHER_SWIPE, client.inputs.single().second)
        assertNull(vm.pressButton(DeviceHardwareButton.BACK))
        assertNull(vm.pressButton(DeviceHardwareButton.ROTATE))
        assertEquals(DeviceInput.Button(DeviceHardwareButton.HOME), vm.pressButton(DeviceHardwareButton.HOME))
        val physical = vm.tapPhysical(200.0, 100.0, 50.0, 50.0)
        assertEquals(DeviceInput.Tap(0.0, 0.5), physical)
        vm.onFrame(byteArrayOf(1), 0, 0)
        assertEquals(DeviceInput.Tap(0.5, 0.25), vm.tapPhysical(100.0, 200.0, 50.0, 50.0))
        vm.setLiveAccess(DeviceLiveAccess.VIEW)
        assertNull(vm.pressButton(DeviceHardwareButton.HOME))
    }

    @Test
    fun t_DP_6_failClosedMount() {
        assertEquals(
            Wave11FText.Res(R.string.w11f_device_live_access_off),
            deviceLiveAccessMessage(DeviceLiveAccess.OFF),
        )
        assertEquals(
            Wave11FText.Res(R.string.w11f_device_live_access_view_only),
            deviceLiveAccessMessage(DeviceLiveAccess.VIEW),
        )
        assertNull(deviceLiveAccessMessage(DeviceLiveAccess.CONTROL))
        val vm = DevicePreviewViewModel(FakeDevicePreviewClient(), "thread-1")
        vm.setDevices(listOf(devicePreview()))
        vm.onFrame(byteArrayOf(3, 4), 8, 9)
        assertTrue(vm.uiState.value.frame!!.contentEquals(byteArrayOf(3, 4)))
        assertTrue(vm.uiState.value.inputConnected)
        assertTrue(vm.uiState.value.isStreamMounted)
        vm.setForeground(false)
        assertNull(vm.uiState.value.frame)
        assertFalse(vm.uiState.value.inputConnected)
        assertEquals(0, vm.uiState.value.frameWidth)
        assertEquals(0, vm.uiState.value.frameHeight)
        assertFalse(vm.uiState.value.isStreamMounted)
        vm.onFrame(byteArrayOf(5), 1, 1)
        assertNull(vm.uiState.value.frame)
        vm.setForeground(true)
        vm.onFrame(byteArrayOf(6), 2, 2)
        assertTrue(vm.uiState.value.frame!!.contentEquals(byteArrayOf(6)))
        vm.setLiveAccess(DeviceLiveAccess.OFF)
        assertEquals(
            Wave11FText.Res(R.string.w11f_device_live_access_off),
            vm.uiState.value.blockReason,
        )
        assertFalse(vm.uiState.value.isStreamMounted)
        assertNull(vm.uiState.value.frame)
        vm.onFrame(byteArrayOf(7), 2, 2)
        assertNull(vm.uiState.value.frame)
        vm.setLiveAccess(DeviceLiveAccess.VIEW)
        assertNull(vm.uiState.value.blockReason)
        assertTrue(vm.uiState.value.isStreamMounted)
        assertTrue(vm.uiState.value.isViewOnly)
        vm.onFrame(byteArrayOf(8), 4, 4)
        assertTrue(vm.uiState.value.frame!!.contentEquals(byteArrayOf(8)))
        assertTrue(vm.uiState.value.inputConnected)
        assertFalse(vm.uiState.value.canControl)
        assertNull(vm.touch(DeviceTouchPhase.BEGIN, 0.0, 0.0, 100.0, 100.0, 10.0, 10.0))
    }

    @Test
    fun t_DP_7_streamErrorKeepsFrameAndRetryDelay() {
        assertEquals(600L, PHYSICAL_IOS_POLL_INTERVAL_MS)
        assertEquals(10_000L, PHYSICAL_IOS_POLL_TIMEOUT_MS)
        assertEquals(1000L, physicalIosRetryDelayMs(1))
        assertEquals(2000L, physicalIosRetryDelayMs(2))
        assertEquals(4000L, physicalIosRetryDelayMs(3))
        assertEquals(10000L, physicalIosRetryDelayMs(10))
        val vm = DevicePreviewViewModel(FakeDevicePreviewClient(), "thread-1")
        vm.setDevices(listOf(devicePreview()))
        vm.onFrame(byteArrayOf(9, 9), 3, 4)
        vm.onStreamError("Device stream failed.")
        assertTrue(vm.uiState.value.frame!!.contentEquals(byteArrayOf(9, 9)))
        assertEquals(3, vm.uiState.value.frameWidth)
        assertEquals(4, vm.uiState.value.frameHeight)
        assertFalse(vm.uiState.value.inputConnected)
        assertEquals(1, vm.uiState.value.consecutiveErrors)
        assertEquals(Wave11FText.Raw("Device stream failed."), vm.uiState.value.errorMessage)
        vm.onStreamError("still down")
        assertTrue(vm.uiState.value.frame!!.contentEquals(byteArrayOf(9, 9)))
        assertEquals(2, vm.uiState.value.consecutiveErrors)
        assertEquals(Wave11FText.Raw("still down"), vm.uiState.value.errorMessage)
    }

    @Test
    fun t_DP_8_shutdownFailureCopy() {
        val blocked = FakeDevicePreviewClient()
        val physical = DevicePreviewViewModel(blocked, "thread-1")
        physical.setDevices(listOf(devicePreview(platform = DevicePlatform.IOS, physical = true)))
        physical.shutdown()
        assertEquals(0, blocked.shutdowns.size)

        val client = FakeDevicePreviewClient()
        val vm = DevicePreviewViewModel(client, "thread-1")
        vm.setDevices(listOf(devicePreview(platform = DevicePlatform.ANDROID, physical = false, hasDeviceRecord = true)))
        vm.setLiveAccess(DeviceLiveAccess.VIEW)
        vm.shutdown()
        assertEquals(0, client.shutdowns.size)
        vm.setLiveAccess(DeviceLiveAccess.CONTROL)
        client.shutdownError = IllegalStateException("boom")
        vm.shutdown()
        assertEquals(1, client.shutdowns.size)
        assertEquals(Wave11FText.Res(R.string.w11f_device_could_not_shut_down), vm.uiState.value.errorMessage)
        assertFalse(vm.uiState.value.shuttingDown)
    }


    @Test
    fun t_VI_1_nullTranscriber() {
        val vm = VoiceInputViewModel(null, FakeDraft(draft("Hello", 5, 5)), "auto", VoiceLocation.ThisDevice)
        try {
            vm.start()
            assertEquals(VoicePhase.ERROR, vm.state.value.phase)
            assertEquals(VoiceInputMessages.NOT_AVAILABLE, vm.state.value.error)
            assertEquals(Wave11FText.Res(R.string.w11f_voice_err_not_available), vm.state.value.error)
            assertNull(vm.state.value.errorAction)
            assertFalse(vm.state.value.blocksSubmission)
        } finally {
            vm.cancel()
        }
    }

    @Test
    fun t_VI_2_permissionDenied() {
        val vms = mutableListOf<VoiceInputViewModel>()
        try {
            val settings = FakeTranscriber()
            settings.permission = VoicePermission(granted = false, canAskAgain = false)
            val settingsVm = voiceVm(settings)
            vms += settingsVm
            settingsVm.start()
            assertEquals(VoicePhase.ERROR, settingsVm.state.value.phase)
            assertEquals(VoiceInputMessages.MIC_REQUIRED, settingsVm.state.value.error)
            assertEquals(VoiceErrorAction.SETTINGS, settingsVm.state.value.errorAction)
            assertEquals(0, settings.records.size)
            assertEquals(0, settings.prepares.size)

            val retry = FakeTranscriber()
            retry.permission = VoicePermission(granted = false, canAskAgain = true)
            val retryVm = voiceVm(retry)
            vms += retryVm
            retryVm.start()
            assertEquals(VoiceInputMessages.MIC_REQUIRED, retryVm.state.value.error)
            assertEquals(VoiceErrorAction.RETRY, retryVm.state.value.errorAction)

            val busy = FakeTranscriber()
            busy.prepareError = VoiceTranscriptionException("voice-operation-busy")
            val busyVm = voiceVm(busy)
            vms += busyVm
            busyVm.start()
            assertEquals(VoiceInputMessages.BUSY, busyVm.state.value.error)
            assertEquals(VoiceErrorAction.RETRY, busyVm.state.value.errorAction)

            val locale = FakeTranscriber()
            locale.prepareError = VoiceTranscriptionException("unsupported-locale")
            val localeVm = voiceVm(locale)
            vms += localeVm
            localeVm.start()
            assertEquals(VoiceInputMessages.UNSUPPORTED_LOCALE, localeVm.state.value.error)
            assertEquals(VoiceErrorAction.RETRY, localeVm.state.value.errorAction)

            val other = FakeTranscriber()
            other.prepareError = IllegalStateException("x")
            val otherVm = voiceVm(other)
            vms += otherVm
            otherVm.start()
            assertEquals(VoiceInputMessages.PREPARE_FAILED, otherVm.state.value.error)
            assertEquals(VoiceErrorAction.RETRY, otherVm.state.value.errorAction)
        } finally {
            vms.forEach { it.cancel() }
        }
    }

    @Test
    fun t_VI_3_recordLimitAndIgnoredSecondStart() {
        val transcriber = FakeTranscriber()
        val vm = voiceVm(transcriber)
        val failed = FakeTranscriber()
        failed.recordError = IllegalStateException("mic")
        val failedVm = voiceVm(failed)
        try {
            vm.start()
            assertEquals(VoicePhase.RECORDING, vm.state.value.phase)
            assertEquals(listOf(300), transcriber.records)
            assertEquals(300, VOICE_RECORDING_LIMIT_SECONDS)
            assertEquals(listOf("auto"), transcriber.prepares)
            assertEquals(VoiceLocation.ThisDevice, vm.state.value.location)
            vm.start()
            assertEquals(listOf(300), transcriber.records)
            assertEquals(VoicePhase.RECORDING, vm.state.value.phase)
            vm.cancel()
            assertEquals(VoicePhase.IDLE, vm.state.value.phase)
            failedVm.start()
            assertEquals(VoicePhase.ERROR, failedVm.state.value.phase)
            assertEquals(VoiceInputMessages.START_FAILED, failedVm.state.value.error)
            assertEquals(VoiceErrorAction.RETRY, failedVm.state.value.errorAction)
            assertEquals(0, failed.records.size)
        } finally {
            vm.cancel()
            failedVm.cancel()
        }
    }


    @Test
    fun t_VI_4_transcriptMerge() {
        assertEquals(
            VoiceTranscriptCommit.Committed("Hello world", 11),
            resolveVoiceTranscriptCommit(draft("Hello", 5, 5), draft("Hello", 5, 5), "world", "en"),
        )
        assertEquals(
            VoiceTranscriptCommit.Committed("Yo", 2),
            resolveVoiceTranscriptCommit(draft("Hi", 0, 2), draft("Hi", 0, 2), "Yo", "en"),
        )
        assertEquals(
            VoiceTranscriptCommit.Committed("こんにちは世界", 7),
            resolveVoiceTranscriptCommit(draft("こんにちは", 5, 5), draft("こんにちは", 5, 5), "世界", "ja"),
        )
        assertEquals(
            VoiceTranscriptCommit.Committed("こんにちは世界", 7),
            resolveVoiceTranscriptCommit(draft("こんにちは", 5, 5), draft("こんにちは", 5, 5), "世界", "ja-JP"),
        )
        assertEquals(
            VoiceTranscriptCommit.Committed("안녕 하세요", 6),
            resolveVoiceTranscriptCommit(draft("안녕", 2, 2), draft("안녕", 2, 2), "하세요", "ko"),
        )
        assertEquals(
            VoiceTranscriptCommit.Committed("Hi world", 8),
            resolveVoiceTranscriptCommit(draft("Hi", 2, 2), draft("Hi", 2, 2), "world", "auto"),
        )
        assertEquals(
            VoiceTranscriptCommit.Committed("Hi안녕", 4),
            resolveVoiceTranscriptCommit(draft("Hi", 2, 2), draft("Hi", 2, 2), "안녕", "auto"),
        )
        assertEquals(
            VoiceTranscriptCommit.Committed("안녕하세요", 5),
            resolveVoiceTranscriptCommit(draft("안녕", 2, 2), draft("안녕", 2, 2), "하세요", "auto"),
        )
        assertEquals(
            VoiceTranscriptCommit.Committed("Hi world there", 8),
            resolveVoiceTranscriptCommit(draft("Hi there", 2, 2), draft("Hi there", 2, 2), "world", "en"),
        )
        assertEquals(
            VoiceTranscriptCommit.Committed("Yo (x", 3),
            resolveVoiceTranscriptCommit(draft("(x", 0, 0), draft("(x", 0, 0), "Yo", "en"),
        )
        assertEquals(VoiceTranscriptCommit.Stale, resolveVoiceTranscriptCommit(draft("Hello", 5, 5), null, "world", "en"))
        assertEquals(
            VoiceTranscriptCommit.Stale,
            resolveVoiceTranscriptCommit(draft("Hello", 5, 5), draft("Hello", 5, 5).copy(revision = 9), "world", "en"),
        )
        assertEquals(VoiceTranscriptCommit.Empty, resolveVoiceTranscriptCommit(draft("Hello", 5, 5), draft("Hello", 5, 5), "   ", "en"))

        val draftBinding = FakeDraft(draft("Hello", 5, 5))
        val transcriber = FakeTranscriber()
        transcriber.transcript = "world"
        val vm = VoiceInputViewModel(transcriber, draftBinding, "en", VoiceLocation.ThisDevice)
        try {
            vm.start()
            vm.stopAndCommit()
            assertEquals(listOf("Hello world" to 11), draftBinding.commits)
            assertEquals(VoicePhase.IDLE, vm.state.value.phase)
            assertEquals(listOf("rec://1"), transcriber.released)
        } finally {
            vm.cancel()
        }
    }

    @Test
    fun t_VI_5_staleAndNoSpeech() {
        val staleDraft = FakeDraft(draft("Hello", 5, 5))
        val staleTranscriber = FakeTranscriber()
        val staleVm = VoiceInputViewModel(staleTranscriber, staleDraft, "en")
        val emptyDraft = FakeDraft(draft("Hello", 5, 5))
        val emptyTranscriber = FakeTranscriber()
        emptyTranscriber.transcript = "   "
        val emptyVm = VoiceInputViewModel(emptyTranscriber, emptyDraft, "en")
        try {
            staleVm.start()
            staleDraft.snapshot = draft("Hello!", 6, 6)
            staleVm.stopAndCommit()
            assertEquals(VoicePhase.ERROR, staleVm.state.value.phase)
            assertEquals(VoiceInputMessages.STALE, staleVm.state.value.error)
            assertEquals(VoiceErrorAction.RETRY, staleVm.state.value.errorAction)
            assertTrue(staleDraft.commits.isEmpty())

            emptyVm.start()
            emptyVm.stopAndCommit()
            assertEquals(VoicePhase.ERROR, emptyVm.state.value.phase)
            assertEquals(VoiceInputMessages.NO_SPEECH, emptyVm.state.value.error)
            assertEquals(VoiceErrorAction.RETRY, emptyVm.state.value.errorAction)
            assertTrue(emptyDraft.commits.isEmpty())
            assertEquals(listOf("rec://1"), emptyTranscriber.released)
        } finally {
            staleVm.cancel()
            emptyVm.cancel()
        }
    }

    @Test
    fun t_VI_6_cancelAndBackground() {
        val recording = FakeTranscriber()
        val recordingDraft = FakeDraft(draft("Hello", 5, 5))
        val recordingVm = VoiceInputViewModel(recording, recordingDraft, "en")
        val errorVm = VoiceInputViewModel(null, FakeDraft(draft("Hello", 5, 5)))
        val background = FakeTranscriber()
        val backgroundVm = voiceVm(background)
        val preparing = FakeTranscriber()
        preparing.prepareGate = CompletableDeferred()
        val preparingVm = voiceVm(preparing)
        try {
            recordingVm.start()
            recordingVm.cancel()
            assertEquals(VoicePhase.IDLE, recordingVm.state.value.phase)
            assertTrue(recordingDraft.commits.isEmpty())
            assertEquals(1, recording.stopCount)
            assertEquals(listOf("rec://1"), recording.released)

            errorVm.start()
            assertEquals(VoicePhase.ERROR, errorVm.state.value.phase)
            errorVm.cancel()
            assertEquals(VoicePhase.IDLE, errorVm.state.value.phase)
            assertNull(errorVm.state.value.error)

            backgroundVm.start()
            backgroundVm.onAppBackground()
            assertEquals(VoicePhase.ERROR, backgroundVm.state.value.phase)
            assertEquals(VoiceInputMessages.INTERRUPTED, backgroundVm.state.value.error)
            assertEquals(VoiceErrorAction.RETRY, backgroundVm.state.value.errorAction)
            assertEquals(1, background.stopCount)
            assertEquals(listOf("rec://1"), background.released)

            preparingVm.start()
            assertEquals(VoicePhase.PREPARING, preparingVm.state.value.phase)
            preparingVm.onAppBackground()
            assertEquals(VoicePhase.ERROR, preparingVm.state.value.phase)
            assertEquals(VoiceInputMessages.BACKGROUND, preparingVm.state.value.error)
            assertEquals(VoiceErrorAction.RETRY, preparingVm.state.value.errorAction)
            preparing.prepareGate!!.complete(Unit)
            assertEquals(VoicePhase.ERROR, preparingVm.state.value.phase)
            assertEquals(0, preparing.records.size)
        } finally {
            recordingVm.cancel()
            errorVm.cancel()
            backgroundVm.cancel()
            preparingVm.cancel()
        }
    }

    @Test
    fun t_VI_7_meterTimeAndPresentation() {
        assertEquals(0.0, voiceMeterLevel(null), 0.0)
        assertEquals(0.0, voiceMeterLevel(Double.NaN), 0.0)
        assertEquals(0.0, voiceMeterLevel(-60.0), 0.0)
        assertEquals(0.0, voiceMeterLevel(-100.0), 0.0)
        assertEquals(1.0, voiceMeterLevel(0.0), 0.0)
        assertEquals(1.0, voiceMeterLevel(5.0), 0.0)
        val expected = sqrt((10.0.pow(-20.0 / 20.0) - 10.0.pow(-3.0)) / (1.0 - 10.0.pow(-3.0)))
        assertEquals(expected, voiceMeterLevel(-20.0), 1e-12)
        assertTrue(voiceMeterLevel(-20.0) > 0.0 && voiceMeterLevel(-20.0) < 1.0)
        assertEquals("1:05", formatVoiceRecordingTime(65.9))
        assertEquals("0:59", formatVoiceRecordingTime(59.9))
        assertEquals("1:00", formatVoiceRecordingTime(60.0))
        assertEquals("0:00", formatVoiceRecordingTime(0.0))
        assertEquals("0:00", formatVoiceRecordingTime(-4.0))
        assertEquals(64, VOICE_WAVEFORM_SAMPLES)
        assertEquals(setOf("ja", "zh", "cmn", "yue", "th", "lo", "km", "my"), VOICE_SPACELESS_LANGUAGES)
        assertFalse(VoiceInputState(VoicePhase.IDLE).blocksSubmission)
        assertTrue(VoiceInputState(VoicePhase.PREPARING).blocksSubmission)
        assertTrue(VoiceInputState(VoicePhase.RECORDING).blocksSubmission)
        assertTrue(VoiceInputState(VoicePhase.TRANSCRIBING).blocksSubmission)
        assertFalse(VoiceInputState(VoicePhase.ERROR).blocksSubmission)

        val idle = voicePresentation(VoiceInputState())
        assertTrue(idle.showMic)
        assertTrue(idle.showSend)
        assertFalse(idle.showCancel)
        assertFalse(idle.showConfirm)
        assertFalse(idle.confirmEnabled)
        assertNull(idle.status)
        val preparingState = voicePresentation(VoiceInputState(phase = VoicePhase.PREPARING))
        assertFalse(preparingState.showMic)
        assertFalse(preparingState.showSend)
        assertTrue(preparingState.showCancel)
        assertTrue(preparingState.showConfirm)
        assertFalse(preparingState.confirmEnabled)
        assertEquals(Wave11FText.Res(R.string.w11f_voice_preparing), preparingState.status)
        assertNull(preparingState.destination)
        val transcribing = voicePresentation(
            VoiceInputState(phase = VoicePhase.TRANSCRIBING, location = VoiceLocation.Remote("Mac")),
        )
        assertEquals(Wave11FText.Res(R.string.w11f_voice_transcribing), transcribing.status)
        assertEquals(Wave11FText.Res(R.string.w11f_voice_on_label, "Mac"), transcribing.destination)
        assertFalse(transcribing.confirmEnabled)
        assertTrue(transcribing.showCancel)
        assertTrue(transcribing.showConfirm)
        assertFalse(transcribing.showSend)
        val noLocation = voicePresentation(
            VoiceInputState(phase = VoicePhase.RECORDING, elapsedSeconds = 65.9, location = null),
        )
        assertEquals(Wave11FText.Res(R.string.w11f_voice_recording_time, "1:05"), noLocation.status)
        assertNull(noLocation.destination)
        val error = voicePresentation(VoiceInputState(phase = VoicePhase.ERROR, error = VoiceInputMessages.NO_SPEECH))
        assertEquals(VoiceInputMessages.NO_SPEECH, error.status)
        assertNull(error.destination)
        assertTrue(error.showMic)
        assertTrue(error.showSend)

        val vm = voiceVm(FakeTranscriber())
        try {
            vm.start()
            vm.onElapsed(65.9)
            vm.onMeter(-20.0)
            val presented = voicePresentation(vm.state.value)
            assertEquals(Wave11FText.Res(R.string.w11f_voice_recording_time, "1:05"), presented.status)
            assertEquals(Wave11FText.Res(R.string.w11f_voice_on_this_device), presented.destination)
            assertTrue(presented.confirmEnabled)
            assertTrue(presented.showCancel)
            assertTrue(presented.showConfirm)
            assertFalse(presented.showMic)
            assertFalse(presented.showSend)
            assertEquals(65.9, vm.state.value.elapsedSeconds, 0.0)
            assertEquals(expected, vm.state.value.level, 1e-12)
        } finally {
            vm.cancel()
        }
    }

    @Test
    fun t_VI_8_processWideSession() {
        val firstTranscriber = FakeTranscriber()
        val first = voiceVm(firstTranscriber)
        val secondTranscriber = FakeTranscriber()
        val second = voiceVm(secondTranscriber)
        try {
            first.start()
            assertEquals(VoicePhase.RECORDING, first.state.value.phase)
            second.start()
            assertEquals(VoicePhase.ERROR, second.state.value.phase)
            assertEquals(VoiceInputMessages.ALREADY_ACTIVE, second.state.value.error)
            assertEquals(VoiceErrorAction.RETRY, second.state.value.errorAction)
            assertEquals(VoicePhase.RECORDING, first.state.value.phase)
            assertEquals(0, secondTranscriber.records.size)
            first.cancel()
            assertEquals(VoicePhase.IDLE, first.state.value.phase)
            second.start()
            assertEquals(VoicePhase.RECORDING, second.state.value.phase)
            assertEquals(listOf(300), secondTranscriber.records)
        } finally {
            first.cancel()
            second.cancel()
        }
    }


    @Test
    fun t_CF_1_blankQuery() {
        val entries = listOf(ConversationFindEntry("m0", "ab"), ConversationFindEntry("m1", "aba"))
        assertEquals(0, findConversationMatches(entries, "").size)
        assertEquals(0, findConversationMatches(entries, "   ").size)
        assertEquals("", findCounterText("", 0, 3))
        assertEquals("", findCounterText("   ", 0, 0))
        assertNull(findAccessibilityLabel("   ", 0, 3))
    }

    @Test
    fun t_CF_2_wrapAndCounter() {
        val entries = listOf(ConversationFindEntry("m0", "ab"), ConversationFindEntry("m1", "aba"))
        val matches = findConversationMatches(entries, "a")
        assertEquals(3, matches.size)
        assertEquals("m0", matches[0].entryId)
        assertEquals(0, matches[0].occurrence)
        assertEquals(0, matches[0].offset)
        assertEquals(1, matches[0].length)
        assertEquals("ab", matches[0].plain)
        assertEquals("m1", matches[1].entryId)
        assertEquals(0, matches[1].occurrence)
        assertEquals(0, matches[1].offset)
        assertEquals("m1", matches[2].entryId)
        assertEquals(1, matches[2].occurrence)
        assertEquals(2, matches[2].offset)
        assertEquals(2, initialFindIndex(matches, null))
        assertEquals(0, initialFindIndex(emptyList(), "m0"))
        val settled = ConversationFindState(query = "a").settle(matches)
        assertEquals(2, settled.index)
        assertEquals("3/3", findCounterText(settled.query, settled.index, matches.size))
        assertEquals(Wave11FText.Res(R.string.w11f_find_match_of, 3, 3), findAccessibilityLabel(settled.query, settled.index, matches.size))
        val next = settled.step(1, matches.size)
        assertEquals(0, next.index)
        assertEquals("1/3", findCounterText("a", next.index, matches.size))
        assertEquals(2, next.step(-1, matches.size).index)
        assertEquals(0, wrapFindIndex(2, 1, 3))
        assertEquals(2, wrapFindIndex(0, -1, 3))
        assertEquals(0, wrapFindIndex(5, 1, 0))
        assertEquals(Wave11FText.Res(R.string.w11f_find_no_results_loaded), findNoResultsText(true))
        assertEquals(Wave11FText.Res(R.string.w11f_find_no_results), findNoResultsText(false))
        assertEquals("0/0", findCounterText("a", 0, 0))
    }

    @Test
    fun t_CF_2b_untrimmedQueryLength() {
        val spaced = findConversationMatches(listOf(ConversationFindEntry("e", "xx a yy")), " a ")
        assertEquals(1, spaced.size)
        assertEquals(3, spaced[0].length)
        assertEquals(2, spaced[0].offset)
        assertEquals(0, findConversationMatches(listOf(ConversationFindEntry("e", "a")), " a ").size)
        assertEquals(0, findConversationMatches(listOf(ConversationFindEntry("e", ""), ConversationFindEntry("f", "a")), "   ").size)
    }

    @Test
    fun t_CF_3_folding() {
        assertEquals("don't", foldFindText("DON\u2019T"))
        assertEquals("σοσ", foldFindText("ΣΟΣ"))
        assertEquals("σοσ", foldFindText("σος"))
        assertEquals("istanbul", foldFindText("İstanbul"))
        assertEquals("İstanbul".length, foldFindText("İstanbul").length)
        assertEquals("i", foldFindText("İ"))
        val curly = findConversationMatches(listOf(ConversationFindEntry("e", "DON\u2019T")), "don't")
        assertEquals(1, curly.size)
        assertEquals(5, curly[0].length)
        val sigma = findConversationMatches(listOf(ConversationFindEntry("e", "ΣΟΣ")), "σος")
        assertEquals(1, sigma.size)
        assertEquals(3, sigma[0].length)
        val dotted = findConversationMatches(listOf(ConversationFindEntry("e", "i")), "İ")
        assertEquals(1, dotted.size)
        assertEquals(1, dotted[0].length)
        assertEquals(0, dotted[0].offset)
    }

    @Test
    fun t_CF_4_hangulNoDecomposition() {
        val matches = findConversationMatches(listOf(ConversationFindEntry("e", "안녕하세요 안녕")), "안녕")
        assertEquals(2, matches.size)
        assertEquals(0, matches[0].offset)
        assertEquals(0, matches[0].occurrence)
        assertEquals(6, matches[1].offset)
        assertEquals(1, matches[1].occurrence)
        assertEquals(2, matches[0].length)
        assertEquals(0, findConversationMatches(listOf(ConversationFindEntry("e", "\u1100\u1161\u11A8")), "각").size)
        assertEquals(0, findConversationMatches(listOf(ConversationFindEntry("e", "\u1100\u1161")), "\uAC00").size)
    }

    @Test
    fun t_CF_5_plainFindText() {
        assertEquals("Hello world", plainFindText("**Hello** [world](https://x.y)"))
        assertEquals(0, findConversationMatches(listOf(ConversationFindEntry("e", "**Hello** [world](https://x.y)")), "https").size)
        assertEquals(1, findConversationMatches(listOf(ConversationFindEntry("e", "**Hello** [world](https://x.y)")), "world").size)
        assertEquals("Title", plainFindText("# Title"))
        assertEquals("code\nHello", plainFindText("```js\ncode\n**Hello**"))
        assertEquals("picture", plainFindText("![picture](https://img)"))
    }

    @Test
    fun t_CF_6_stateSettleAndStartEntry() {
        assertEquals(32, FIND_EXCERPT_RADIUS)
        assertEquals(200, FIND_QUERY_MAX_LENGTH)
        assertEquals(120L, FIND_SETTLE_MS)
        val entries = listOf(ConversationFindEntry("m0", "ab"), ConversationFindEntry("m1", "aba"))
        val matches = findConversationMatches(entries, "a")
        val started = ConversationFindState(query = "a", startEntryId = "m0").settle(matches)
        assertEquals(0, started.index)
        assertTrue(started.isSettled)
        val manual = started.step(1, matches.size)
        assertTrue(manual.manual)
        assertEquals(1, manual.index)
        val kept = manual.settle(matches)
        assertEquals(1, kept.index)
        assertTrue(kept.manual)
        val clamped = ConversationFindState(query = "a", settledQuery = "a", index = 5, manual = true).settle(matches)
        assertEquals(2, clamped.index)
        val cleared = kept.withQuery("b".repeat(250))
        assertEquals(200, cleared.query.length)
        assertEquals("b".repeat(200), cleared.query)
        assertNull(cleared.startEntryId)
        assertFalse(cleared.manual)
        assertFalse(cleared.isSettled)
        val pending = ConversationFindState(startEntryId = "m0").withQuery("food")
        assertNull(pending.startEntryId)
        assertFalse(pending.manual)
        val stepped = pending.step(-1, 4)
        assertEquals(0, stepped.index)
        assertFalse(stepped.manual)
        assertEquals(0, ConversationFindState(query = "a", settledQuery = "a", manual = true).settle(emptyList()).index)
    }

    @Test
    fun t_CF_7_excerpt() {
        val plain = "y".repeat(40) + "HIT" + " \n\t " + "z".repeat(40)
        val excerpt = findExcerpt(ConversationFindMatch("e", 0, 40, 3, plain))
        assertEquals("…" + "y".repeat(32), excerpt.before)
        assertEquals("HIT", excerpt.match)
        assertEquals(" " + "z".repeat(28) + "…", excerpt.after)
        val short = findExcerpt(ConversationFindMatch("e", 0, 6, 5, "Hello world"))
        assertEquals("Hello ", short.before)
        assertEquals("world", short.match)
        assertEquals("", short.after)
    }


    @Test
    fun t_TB_1_attentionClassification() {
        assertNull(boardAttentionKind(boardEvent(author = BoardAuthor.Person, kind = BoardEventKind.ASK, urgent = true)))
        assertEquals(BoardAttentionKind.BLOCKED, boardAttentionKind(boardEvent(kind = BoardEventKind.BLOCKED, urgent = false)))
        assertEquals(BoardAttentionKind.BLOCKED, boardAttentionKind(boardEvent(kind = BoardEventKind.BLOCKED, urgent = true)))
        assertEquals(BoardAttentionKind.URGENT, boardAttentionKind(boardEvent(kind = BoardEventKind.ASK, urgent = true)))
        assertEquals(BoardAttentionKind.ASK, boardAttentionKind(boardEvent(kind = BoardEventKind.ASK, urgent = false)))
        assertEquals(BoardAttentionKind.URGENT, boardAttentionKind(boardEvent(kind = BoardEventKind.INSTRUCTION, urgent = true)))
        assertNull(boardAttentionKind(boardEvent(author = BoardAuthor.System, kind = BoardEventKind.SYSTEM, urgent = true)))
        assertEquals(BoardAttentionKind.EMERGENCY, boardAttentionKind(boardEvent(author = BoardAuthor.System, kind = BoardEventKind.EMERGENCY)))
        assertNull(boardAttentionKind(boardEvent(kind = BoardEventKind.PROGRESS)))
        assertNull(boardAttentionKind(boardEvent(kind = BoardEventKind.DONE)))
        assertEquals(BoardAttentionKind.URGENT, boardAttentionKind(boardEvent(kind = BoardEventKind.ANSWER, urgent = true)))
        assertEquals(BoardAttentionKind.EMERGENCY, boardAttentionKind(boardEvent(kind = BoardEventKind.EMERGENCY)))
        assertEquals(BoardAttentionKind.URGENT, boardAttentionKind(boardEvent(kind = BoardEventKind.DECISION_REF, urgent = true)))
        assertNull(boardAttentionKind(boardEvent(kind = BoardEventKind.OTHER)))
    }

    @Test
    fun t_TB_2_groupingAndSort() {
        val events = listOf(
            boardEvent(seq = 5, id = "e5", kind = BoardEventKind.EMERGENCY, root = "r"),
            boardEvent(seq = 9, id = "e9", kind = BoardEventKind.ASK, root = "r"),
            boardEvent(seq = 10, id = "e10", kind = BoardEventKind.EMERGENCY, root = "late"),
            boardEvent(seq = 1, id = "e1", kind = BoardEventKind.ASK, root = "early"),
            boardEvent(seq = 4, id = "eb", kind = BoardEventKind.ASK, root = "b"),
            boardEvent(seq = 4, id = "ea", kind = BoardEventKind.ASK, root = "a"),
        )
        val items = projectBoardAttention(events, emptyMap())
        assertEquals(listOf("r", "late", "early", "a", "b"), items.map { it.rootEventId })
        val grouped = items.first { it.rootEventId == "r" }
        assertEquals(BoardAttentionKind.EMERGENCY, grouped.highest)
        assertEquals(5L, grouped.firstSeq)
        assertEquals(9L, grouped.latestSeq)
        assertEquals(listOf("e5", "e9"), grouped.entries.map { it.eventId })
        assertEquals(listOf(BoardAttentionKind.EMERGENCY, BoardAttentionKind.ASK), grouped.entries.map { it.kind })
        assertEquals(BoardAttentionKind.EMERGENCY, items.first { it.rootEventId == "late" }.highest)
        assertEquals(10L, items.first { it.rootEventId == "late" }.firstSeq)
    }

    @Test
    fun t_TB_3_receiptsAndAnswers() {
        assertEquals(BoardReceiptState.READ, advanceBoardReceipt(BoardReceiptState.POSTED, BoardReceiptState.READ))
        assertEquals(BoardReceiptState.READ, advanceBoardReceipt(BoardReceiptState.READ, BoardReceiptState.QUEUED))
        assertEquals(BoardReceiptState.RESOLVED, advanceBoardReceipt(BoardReceiptState.READ, BoardReceiptState.RESOLVED))
        assertEquals(BoardReceiptState.QUEUED, advanceBoardReceipt(null, BoardReceiptState.QUEUED))
        val ask = boardEvent(seq = 1, id = "ask", kind = BoardEventKind.ASK, root = "r")
        assertEquals(1, projectBoardAttention(listOf(ask), mapOf("ask" to BoardReceiptState.READ)).size)
        assertEquals(0, projectBoardAttention(listOf(ask), mapOf("ask" to BoardReceiptState.RESOLVED)).size)
        val answer = boardEvent(seq = 2, id = "ans", kind = BoardEventKind.ANSWER, root = "r", replyTo = "ask")
        assertEquals(0, projectBoardAttention(listOf(ask, answer), emptyMap()).size)

        val vm = ThreadBoardViewModel(FakeThreadBoardClient(), "board-1")
        vm.applySnapshot(listOf(ask), emptyMap(), emptyList(), 0)
        vm.applyReceipt("ask", BoardReceiptState.READ)
        assertEquals(BoardReceiptState.READ, vm.uiState.value.receipts["ask"])
        assertEquals(1, vm.uiState.value.attention.size)
        vm.applyReceipt("ask", BoardReceiptState.QUEUED)
        assertEquals(BoardReceiptState.READ, vm.uiState.value.receipts["ask"])
        vm.applyReceipt("ask", BoardReceiptState.RESOLVED)
        assertEquals(0, vm.uiState.value.attention.size)
    }

    @Test
    fun t_TB_4_staleNeedsYouAndBadges() {
        assertEquals(BoardPresence.UNKNOWN, boardPresence(BoardAuthor.Person, emptyList()))
        assertEquals(BoardPresence.UNKNOWN, boardPresence(BoardAuthor.System, emptyList()))
        assertEquals(BoardPresence.UNKNOWN, boardPresence(BoardAuthor.Member("m"), emptyList()))
        assertEquals(
            BoardPresence.ACTIVE,
            boardPresence(BoardAuthor.Member("m"), listOf(BoardMembership("m", false), BoardMembership("m", true))),
        )
        assertEquals(BoardPresence.DEPARTED, boardPresence(BoardAuthor.Member("m"), listOf(BoardMembership("m", false))))
        assertEquals(Wave11FText.Res(R.string.w11f_board_left_or_finished_count, 3), boardStaleHeader(3))

        val finishedEvents = listOf(
            boardEvent(seq = 4, id = "ask", kind = BoardEventKind.ASK, root = "done-root"),
            boardEvent(seq = 8, id = "done", kind = BoardEventKind.DONE, root = "done-root"),
        )
        val finished = projectBoardAttention(finishedEvents, emptyMap())
        assertEquals(1, finished.size)
        assertTrue(isBoardAttentionItemStale(finished[0], finishedEvents, emptyList()))
        assertTrue(isBoardAttentionEntryStale(finished[0].entries[0], finishedEvents, emptyList()))
        assertEquals(Wave11FText.Res(R.string.w11f_board_finished), boardStaleBadge(finished[0], finishedEvents, emptyList()))
        assertEquals(0, boardNeedsYouCount(finished, finishedEvents, emptyList()))

        val emergencyEvents = listOf(
            boardEvent(seq = 4, id = "em", kind = BoardEventKind.EMERGENCY, root = "em-root"),
            boardEvent(seq = 8, id = "done", kind = BoardEventKind.DONE, root = "em-root"),
        )
        val emergency = projectBoardAttention(emergencyEvents, emptyMap())
        assertFalse(isBoardAttentionEntryStale(emergency[0].entries[0], emergencyEvents, emptyList()))
        assertFalse(isBoardAttentionItemStale(emergency[0], emergencyEvents, emptyList()))
        assertNull(boardStaleBadge(emergency[0], emergencyEvents, emptyList()))
        assertEquals(1, boardNeedsYouCount(emergency, emergencyEvents, emptyList()))

        val departedEvents = listOf(boardEvent(seq = 2, id = "left", kind = BoardEventKind.ASK, root = "left-root"))
        val departedMembers = listOf(BoardMembership("m1", false))
        val departed = projectBoardAttention(departedEvents, emptyMap())
        assertTrue(isBoardAttentionItemStale(departed[0], departedEvents, departedMembers))
        assertEquals(Wave11FText.Res(R.string.w11f_board_left_the_board), boardStaleBadge(departed[0], departedEvents, departedMembers))

        val bothEvents = listOf(
            boardEvent(seq = 2, id = "ask", kind = BoardEventKind.ASK, root = "both"),
            boardEvent(seq = 6, id = "done", kind = BoardEventKind.DONE, root = "both"),
        )
        val both = projectBoardAttention(bothEvents, emptyMap())
        assertEquals(Wave11FText.Res(R.string.w11f_board_left_the_board), boardStaleBadge(both[0], bothEvents, departedMembers))

        val mixedEvents = listOf(
            boardEvent(seq = 1, id = "em", kind = BoardEventKind.EMERGENCY, root = "mix"),
            boardEvent(seq = 2, id = "ask", kind = BoardEventKind.ASK, root = "mix"),
        )
        val mixed = projectBoardAttention(mixedEvents, emptyMap())
        assertFalse(isBoardAttentionItemStale(mixed[0], mixedEvents, departedMembers))
        assertNull(boardStaleBadge(mixed[0], mixedEvents, departedMembers))
        assertEquals(1, boardNeedsYouCount(mixed, mixedEvents, departedMembers))

        val combined = emergency + departed
        val combinedEvents = emergencyEvents + departedEvents
        assertEquals(1, boardNeedsYouCount(combined, combinedEvents, departedMembers))

        val vm = ThreadBoardViewModel(FakeThreadBoardClient(), "board-1")
        vm.applySnapshot(combinedEvents, emptyMap(), departedMembers, activeCount = 4)
        assertEquals(1, vm.uiState.value.needsYou)
        assertEquals(1, vm.uiState.value.liveAttention.size)
        assertEquals(1, vm.uiState.value.staleAttention.size)
        assertEquals(
            listOf(
                Wave11FText.Res(R.string.w11f_board_need_you_count, 1),
                Wave11FText.Res(R.string.w11f_board_active_count, 4),
            ),
            vm.uiState.value.menuSubtitle,
        )
    }


    @Test
    fun t_TB_5_resolveAndClearStale() {
        val events = listOf(
            boardEvent(seq = 1, id = "e1", kind = BoardEventKind.ASK, root = "r"),
            boardEvent(seq = 2, id = "e2", kind = BoardEventKind.BLOCKED, root = "r"),
            boardEvent(seq = 3, id = "e3", kind = BoardEventKind.ASK, root = "r"),
        )
        val client = FakeThreadBoardClient()
        client.ackResults.add(BoardWriteResult.Ok)
        client.ackResults.add(BoardWriteResult.Refused("forbidden", null))
        val vm = ThreadBoardViewModel(client, "board-1")
        vm.applySnapshot(events, emptyMap(), emptyList(), 0)
        vm.resolve("r")
        assertEquals(listOf("e1", "e2"), client.acks.map { it.eventId })
        assertEquals(listOf(BoardReceiptState.RESOLVED, BoardReceiptState.RESOLVED), client.acks.map { it.state })
        assertEquals("board-1", client.acks[0].boardId)
        assertEquals(BoardReceiptState.RESOLVED, vm.uiState.value.receipts["e1"])
        assertNull(vm.uiState.value.receipts["e2"])
        assertEquals(
            Wave11FText.Res(R.string.w11f_board_resolve_forbidden),
            vm.uiState.value.errorMessage,
        )
        assertFalse(vm.uiState.value.resolvingRoots.contains("r"))

        val gated = FakeThreadBoardClient()
        gated.ackGate = CompletableDeferred()
        val gatedVm = ThreadBoardViewModel(gated, "board-1")
        gatedVm.applySnapshot(listOf(boardEvent(seq = 1, id = "only", kind = BoardEventKind.ASK, root = "r")), emptyMap(), emptyList(), 0)
        gatedVm.resolve("r")
        assertTrue(gatedVm.uiState.value.resolvingRoots.contains("r"))
        assertEquals(listOf("only"), gated.acks.map { it.eventId })
        gated.ackGate!!.complete(BoardWriteResult.Ok)
        assertFalse(gatedVm.uiState.value.resolvingRoots.contains("r"))
        assertEquals(BoardReceiptState.RESOLVED, gatedVm.uiState.value.receipts["only"])

        val denied = FakeThreadBoardClient()
        val deniedVm = ThreadBoardViewModel(denied, "board-1", canWrite = false)
        deniedVm.applySnapshot(events, emptyMap(), emptyList(), 0)
        deniedVm.resolve("r")
        deniedVm.clearAllStale()
        assertEquals(0, denied.acks.size)
        assertEquals(Wave11FText.Res(R.string.w11f_board_resolve_failed), deniedVm.uiState.value.errorMessage)
        assertEquals(Wave11FText.Res(R.string.w11f_board_resolve_failed), boardResolveErrorMessage("unavailable"))
        assertEquals(
            Wave11FText.Res(R.string.w11f_board_resolve_forbidden),
            boardResolveErrorMessage("forbidden"),
        )

        val staleEvents = listOf(
            boardEvent(seq = 1, id = "s1", kind = BoardEventKind.ASK, root = "b", author = BoardAuthor.Member("m1")),
            boardEvent(seq = 2, id = "s2", kind = BoardEventKind.ASK, root = "a", author = BoardAuthor.Member("m2")),
            boardEvent(seq = 3, id = "s3", kind = BoardEventKind.ASK, root = "c", author = BoardAuthor.Member("m3")),
            boardEvent(seq = 4, id = "live", kind = BoardEventKind.EMERGENCY, root = "live", author = BoardAuthor.Member("m1")),
        )
        val memberships = listOf(BoardMembership("m1", false), BoardMembership("m2", false), BoardMembership("m3", false))
        val clearClient = FakeThreadBoardClient()
        clearClient.ackResults.add(BoardWriteResult.Ok)
        clearClient.ackResults.add(BoardWriteResult.Refused("nope", null))
        val clearVm = ThreadBoardViewModel(clearClient, "board-1")
        clearVm.applySnapshot(staleEvents, emptyMap(), memberships, 1)
        clearVm.clearAllStale()
        assertEquals(listOf("s1", "s2"), clearClient.acks.map { it.eventId })
        assertEquals(BoardReceiptState.RESOLVED, clearVm.uiState.value.receipts["s1"])
        assertNull(clearVm.uiState.value.receipts["s2"])
        assertEquals(Wave11FText.Res(R.string.w11f_board_resolve_failed), clearVm.uiState.value.errorMessage)
    }

    @Test
    fun t_TB_6_postAttemptsAndDraft() {
        var serial = 0
        val attempts = BoardPostAttempts { "id-" + (++serial) }
        val base = BoardPostInput(
            kind = BoardPostKind.INSTRUCTION,
            text = "go",
            to = listOf("a"),
            replyTo = "ask",
            urgent = false,
            channel = null,
            outcomeId = "o",
        )
        assertEquals("id-1", attempts.idFor(base))
        assertEquals("id-1", attempts.idFor(base))
        assertEquals("id-2", attempts.idFor(base.copy(to = listOf("b"))))
        val edited = base.copy(text = "edited")
        val editedId = attempts.idFor(edited)
        assertEquals("id-3", editedId)
        attempts.onAcked(base, "id-1")
        assertEquals(editedId, attempts.idFor(edited))
        attempts.onAcked(edited, editedId)
        assertEquals("id-4", attempts.idFor(edited))
        assertEquals("id-5", attempts.idFor(edited.copy(urgent = true)))
        assertEquals("id-6", attempts.idFor(edited.copy(outcomeId = "other")))

        var request = 0
        val client = FakeThreadBoardClient()
        val vm = ThreadBoardViewModel(client, "board-1", newRequestId = { "req-" + (++request) })
        vm.updateDraft("  hello  ")
        vm.post()
        assertEquals(0, client.posts.size)
        assertNull(vm.uiState.value.selectedMemberId)
        vm.applySnapshot(emptyList(), emptyMap(), listOf(BoardMembership("m1", true), BoardMembership("m2", true)), 2)
        assertEquals("m1", vm.uiState.value.selectedMemberId)
        vm.updateDraft("   ")
        vm.post()
        assertEquals(0, client.posts.size)
        vm.updateDraft("  hello  ")
        vm.post()
        val first = client.posts.single()
        assertEquals("hello", first.input.text)
        assertEquals(BoardPostKind.INSTRUCTION, first.input.kind)
        assertEquals(listOf("m1"), first.input.to)
        assertNull(first.input.channel)
        assertEquals("req-1", first.clientRequestId)
        assertEquals("", vm.uiState.value.draft)

        client.postResult = BoardWriteResult.Refused("no", "nope")
        vm.updateDraft("  hello  ")
        vm.post()
        assertEquals("req-2", client.posts[1].clientRequestId)
        assertEquals("  hello  ", vm.uiState.value.draft)
        assertTrue(vm.uiState.value.showsTryAgain)
        vm.post()
        assertEquals("req-2", client.posts[2].clientRequestId)
        vm.updateDraft("other")
        assertFalse(vm.uiState.value.showsTryAgain)
        vm.post()
        assertEquals("req-3", client.posts[3].clientRequestId)

        client.postResult = BoardWriteResult.Ok
        client.postGate = CompletableDeferred()
        vm.updateDraft("wait")
        vm.post()
        assertTrue(vm.uiState.value.sending)
        assertFalse(vm.uiState.value.canSend)
        val posted = client.posts.size
        vm.post()
        assertEquals(posted, client.posts.size)
        client.postGate!!.complete(BoardWriteResult.Ok)
        assertFalse(vm.uiState.value.sending)
        assertEquals("", vm.uiState.value.draft)
    }

    @Test
    fun t_TB_7_channelsMenuAndWake() {
        assertEquals("all", BOARD_CHANNEL_ALL)
        assertEquals("main", BOARD_CHANNEL_MAIN)
        assertEquals(emptyList<String>(), boardChannels(emptyList()))
        assertEquals(emptyList<String>(), boardChannels(listOf(BoardChannel("main", 5))))
        assertEquals(
            listOf("all", "main", "early", "zeta", "alpha"),
            boardChannels(
                listOf(
                    BoardChannel("main", 1),
                    BoardChannel("zeta", 50),
                    BoardChannel("alpha", 50),
                    BoardChannel("early", 10),
                ),
            ),
        )
        val events = listOf(
            boardEvent(seq = 3, id = "c", kind = BoardEventKind.PROGRESS, channel = "side", createdAtMs = 1),
            boardEvent(seq = 1, id = "a", kind = BoardEventKind.PROGRESS, channel = "side", createdAtMs = 9),
            boardEvent(seq = 2, id = "b", kind = BoardEventKind.PROGRESS, channel = null, createdAtMs = 5),
        )
        assertEquals(listOf(1L, 2L, 3L), boardEventsForChannel(events, "all").map { it.seq })
        assertEquals(listOf(2L), boardEventsForChannel(events, "main").map { it.seq })
        assertEquals(listOf(1L, 3L), boardEventsForChannel(events, "side").map { it.seq })
        assertEquals(
            listOf(
                Wave11FText.Res(R.string.w11f_board_need_you_count, 1),
                Wave11FText.Res(R.string.w11f_board_active_count, 2),
            ),
            boardMenuSubtitle(1, 2),
        )
        assertEquals(listOf(Wave11FText.Res(R.string.w11f_board_active_count, 3)), boardMenuSubtitle(0, 3))
        assertEquals(listOf(Wave11FText.Res(R.string.w11f_board_need_you_count, 4)), boardMenuSubtitle(4, 0))
        assertEquals(listOf(Wave11FText.Res(R.string.w11f_board_need_you_count, 1)), boardMenuSubtitle(1, 0))
        assertEquals(
            listOf(
                Wave11FText.Res(R.string.w11f_board_need_you_count, 1),
                Wave11FText.Res(R.string.w11f_board_active_count, 1),
            ),
            boardMenuSubtitle(1, 1),
        )
        assertEquals(emptyList<Wave11FText>(), boardMenuSubtitle(0, 0))
        assertEquals("bmb_abc", parseBoardWakeId("[board wake] Board bmb_abc has event 3"))
        assertEquals("bmb_xyz", parseBoardWakeId("[board wake] Your board.wait on board bmb_xyz has more"))
        assertNull(parseBoardWakeId("Board bmb_abc has event 3"))
        assertNull(parseBoardWakeId("[board wake] Board bmb_abc has event"))
        assertNull(parseBoardWakeId("[board wake] nope"))

        val vm = ThreadBoardViewModel(FakeThreadBoardClient(), "board-1")
        vm.applySnapshot(events, emptyMap(), emptyList(), 3, listOf(BoardChannel("main", 1)))
        assertEquals(emptyList<String>(), vm.uiState.value.channels)
        assertEquals(0, vm.uiState.value.needsYou)
        assertEquals(listOf(Wave11FText.Res(R.string.w11f_board_active_count, 3)), vm.uiState.value.menuSubtitle)
        assertEquals(listOf(1L, 2L, 3L), vm.uiState.value.timeline.map { it.seq })
        vm.applySnapshot(
            events,
            emptyMap(),
            emptyList(),
            3,
            listOf(BoardChannel("side", 2), BoardChannel("main", 1)),
        )
        assertEquals(listOf("all", "main", "side"), vm.uiState.value.channels)
        vm.selectChannel("side")
        assertEquals(listOf(1L, 3L), vm.uiState.value.timeline.map { it.seq })
        vm.selectChannel("main")
        assertEquals(listOf(2L), vm.uiState.value.timeline.map { it.seq })
    }

    @Test
    fun t_DS_1_designGuard() {
        val root = androidSourceRoot()
        val relative = listOf(
            "features/liveview/remotebrowser/RemoteBrowserModels.kt",
            "features/liveview/remotebrowser/RemoteBrowserViewModel.kt",
            "features/liveview/remotebrowser/RemoteBrowserScreen.kt",
            "features/liveview/devicepreview/DevicePreviewModels.kt",
            "features/liveview/devicepreview/DevicePreviewViewModel.kt",
            "features/liveview/devicepreview/DevicePreviewScreen.kt",
            "features/voice/VoiceInputModels.kt",
            "features/voice/VoiceInputViewModel.kt",
            "features/voice/VoiceInputBar.kt",
            "features/threads/find/ConversationFindModels.kt",
            "features/threads/find/ConversationFindBar.kt",
            "features/threads/board/ThreadBoardModels.kt",
            "features/threads/board/ThreadBoardViewModel.kt",
            "features/threads/board/ThreadBoardScreen.kt",
        )
        assertEquals(14, relative.size)
        val missing = relative.filter { !File(root, it).isFile }
        assertTrue("missing Wave 11F sources: " + missing, missing.isEmpty())
        relative.forEach { path ->
            val file = File(root, path)
            val source = file.readText()
            assertFalse(path + " contains 11.sp", source.contains("11.sp"))
            assertFalse(path + " contains labelSmall", source.contains("labelSmall"))
            assertFalse(path + " contains 181818", source.contains("181818"))
            assertFalse(path + " contains AutoAwesome", source.contains("AutoAwesome"))
            val isChrome = file.name.endsWith("Screen.kt") || file.name.endsWith("Bar.kt")
            if (isChrome && (source.contains("IconButton(") || source.contains(".clickable"))) {
                assertTrue(
                    path + " needs MinTouchTarget or 48.dp",
                    source.contains("MinTouchTarget") || source.contains("48.dp"),
                )
            }
        }
    }


    private fun browserControl(
        controller: RemoteBrowserController = RemoteBrowserController.NONE,
        canOperate: Boolean = false,
        generation: Long = 3,
        surface: RemoteBrowserSurface = RemoteBrowserSurface.BROWSER,
        tabId: String? = "tab-a",
        viewportWidth: Int? = 100,
        viewportHeight: Int? = 100,
    ) = RemoteBrowserControlState(
        threadId = "thread-1",
        surface = surface,
        tabId = tabId,
        controller = controller,
        canOperate = canOperate,
        generation = generation,
        viewportWidth = viewportWidth,
        viewportHeight = viewportHeight,
    )

    private fun leasedBrowser(
        client: RemoteBrowserClient,
        surface: RemoteBrowserSurface = RemoteBrowserSurface.BROWSER,
    ) = RemoteBrowserViewModel(
        client,
        browserControl(controller = RemoteBrowserController.YOU, canOperate = true, surface = surface),
    )

    private fun jpeg(
        seq: Long = 1,
        width: Int = 100,
        height: Int = 100,
        viewportWidth: Int? = 100,
        viewportHeight: Int? = 100,
        bytes: ByteArray = byteArrayOf(1, 2, 3),
        capturedAtMs: Long? = null,
        cursor: RemoteBrowserCursor? = null,
    ) = RemoteBrowserFrame.Image(
        seq = seq,
        width = width,
        height = height,
        viewportWidth = viewportWidth,
        viewportHeight = viewportHeight,
        mime = "image/jpeg",
        bytes = bytes,
        capturedAtMs = capturedAtMs,
        cursor = cursor,
    )

    private fun assertUrl(input: String, expected: String) {
        val result = parseRemoteBrowserAddress(input)
        assertTrue(input, result is RemoteBrowserAddressResult.Ok)
        assertEquals(expected, (result as RemoteBrowserAddressResult.Ok).url)
    }

    private fun assertRejected(input: String, error: RemoteBrowserAddressError) {
        assertEquals(RemoteBrowserAddressResult.Rejected(error), parseRemoteBrowserAddress(input))
    }

    private fun devicePreview(
        hostId: String = "host-a",
        deviceId: String = "dev-1",
        threadId: String = "thread-1",
        platform: DevicePlatform = DevicePlatform.IOS,
        physical: Boolean = false,
        name: String? = null,
        version: String? = null,
        hostLabel: String? = null,
        hasDeviceRecord: Boolean = true,
    ) = DevicePreview(
        hostId = hostId,
        deviceId = deviceId,
        threadId = threadId,
        platform = platform,
        physical = physical,
        name = name,
        version = version,
        hostLabel = hostLabel,
        hasDeviceRecord = hasDeviceRecord,
    )

    private fun draft(text: String, start: Int, end: Int, revision: Long = 1) =
        VoiceDraftSnapshot("owner", text, start, end, revision)

    private fun voiceVm(transcriber: VoiceTranscriber) =
        VoiceInputViewModel(transcriber, FakeDraft(draft("Hello", 5, 5)), "auto", VoiceLocation.ThisDevice)

    private fun boardEvent(
        seq: Long = 1L,
        id: String = "e" + seq,
        author: BoardAuthor = BoardAuthor.Member("m1"),
        kind: BoardEventKind = BoardEventKind.ASK,
        text: String = "text",
        urgent: Boolean = false,
        root: String = id,
        replyTo: String? = null,
        channel: String? = null,
        createdAtMs: Long = seq,
    ) = BoardEvent(
        seq = seq,
        eventId = id,
        author = author,
        kind = kind,
        text = text,
        urgent = urgent,
        rootEventId = root,
        replyTo = replyTo,
        channel = channel,
        createdAtMs = createdAtMs,
    )

    private fun androidSourceRoot(): File {
        val candidates = listOf(
            File("src/main/java/si/goat/mobile"),
            File("app/src/main/java/si/goat/mobile"),
            File("apps/mobile-android/app/src/main/java/si/goat/mobile"),
        )
        return candidates.firstOrNull { it.isDirectory }
            ?: error("Android Kotlin sources not found from " + File(".").absolutePath)
    }


    private class FakeRemoteBrowserClient : RemoteBrowserClient {
        val takes = mutableListOf<RemoteTake>()
        val releases = mutableListOf<RemoteRelease>()
        val inputs = mutableListOf<RemoteSent>()
        val opens = mutableListOf<RemoteOpen>()
        val stops = mutableListOf<RemoteStop>()
        var takeError: Throwable? = null
        var takeResult: RemoteBrowserControlState? = null
        var takeGate: CompletableDeferred<RemoteBrowserControlState>? = null
        var releaseError: Throwable? = null
        var releaseGate: CompletableDeferred<Unit>? = null
        var stopError: Throwable? = null
        var stopGate: CompletableDeferred<Unit>? = null
        var openError: Throwable? = null
        var openResult: RemoteBrowserOpenResult? = null
        var openGate: CompletableDeferred<RemoteBrowserOpenResult>? = null

        override suspend fun takeControl(
            threadId: String,
            surface: RemoteBrowserSurface,
            tabId: String?,
        ): RemoteBrowserControlState {
            takes += RemoteTake(threadId, surface, tabId)
            takeGate?.let { return it.await() }
            takeError?.let { throw it }
            return takeResult ?: RemoteBrowserControlState(
                threadId = threadId,
                surface = surface,
                tabId = tabId,
                controller = RemoteBrowserController.YOU,
                canOperate = true,
            )
        }

        override suspend fun releaseControl(threadId: String, surface: RemoteBrowserSurface, tabId: String?) {
            releases += RemoteRelease(threadId, surface, tabId)
            releaseGate?.await()
            releaseError?.let { throw it }
        }

        override suspend fun sendInput(
            threadId: String,
            surface: RemoteBrowserSurface,
            tabId: String?,
            generation: Long,
            input: RemoteBrowserInput,
        ) {
            inputs += RemoteSent(threadId, surface, tabId, generation, input)
        }

        override suspend fun openAddress(threadId: String, tabId: String?, url: String): RemoteBrowserOpenResult {
            opens += RemoteOpen(threadId, tabId, url)
            openGate?.let { return it.await() }
            openError?.let { throw it }
            return openResult ?: error("open result missing")
        }

        override suspend fun emergencyStop(threadId: String, surface: RemoteBrowserSurface, reason: String) {
            stops += RemoteStop(threadId, surface, reason)
            stopGate?.await()
            stopError?.let { throw it }
        }
    }

    private data class RemoteTake(val threadId: String, val surface: RemoteBrowserSurface, val tabId: String?)
    private data class RemoteRelease(val threadId: String, val surface: RemoteBrowserSurface, val tabId: String?)
    private data class RemoteSent(
        val threadId: String,
        val surface: RemoteBrowserSurface,
        val tabId: String?,
        val generation: Long,
        val input: RemoteBrowserInput,
    )
    private data class RemoteOpen(val threadId: String, val tabId: String?, val url: String)
    private data class RemoteStop(val threadId: String, val surface: RemoteBrowserSurface, val reason: String)

    private class FakeDevicePreviewClient : DevicePreviewClient {
        val inputs = mutableListOf<Pair<DevicePreviewKey, DeviceInput>>()
        val shutdowns = mutableListOf<DevicePreviewKey>()
        var shutdownError: Throwable? = null

        override suspend fun sendInput(key: DevicePreviewKey, input: DeviceInput) {
            inputs += key to input
        }

        override suspend fun shutdown(key: DevicePreviewKey) {
            shutdowns += key
            shutdownError?.let { throw it }
        }

        override suspend fun retryHost(hostId: String) = Unit

        override suspend fun inspectDeviceTools() = Unit
    }

    private class FakeTranscriber : VoiceTranscriber {
        var permission = VoicePermission(granted = true, canAskAgain = true)
        var prepareError: Throwable? = null
        var recordError: Throwable? = null
        var transcript: String = "world"
        var stopUri: String? = "rec://1"
        val records = mutableListOf<Int>()
        val prepares = mutableListOf<String>()
        val released = mutableListOf<String?>()
        var stopCount: Int = 0
        var prepareGate: CompletableDeferred<Unit>? = null

        override suspend fun requestPermission(): VoicePermission = permission

        override suspend fun prepare(locale: String) {
            prepares += locale
            prepareGate?.await()
            prepareError?.let { throw it }
        }

        override suspend fun record(forDurationSeconds: Int) {
            recordError?.let { throw it }
            records += forDurationSeconds
        }

        override suspend fun stop(): String? {
            stopCount += 1
            return stopUri
        }

        override suspend fun transcribe(uri: String, locale: String): String = transcript

        override fun release(uri: String?) {
            released += uri
        }
    }

    private class FakeDraft(var snapshot: VoiceDraftSnapshot?) : VoiceDraftBinding {
        val commits = mutableListOf<Pair<String, Int>>()

        override fun capture(): VoiceDraftSnapshot? = snapshot

        override fun commit(text: String, caret: Int) {
            commits += text to caret
        }
    }

    private class FakeThreadBoardClient : ThreadBoardClient {
        val acks = mutableListOf<BoardAck>()
        val posts = mutableListOf<BoardPostCall>()
        val ackResults = ArrayDeque<BoardWriteResult>()
        var ackGate: CompletableDeferred<BoardWriteResult>? = null
        var postResult: BoardWriteResult = BoardWriteResult.Ok
        var postGate: CompletableDeferred<BoardWriteResult>? = null

        override suspend fun ack(boardId: String, eventId: String, state: BoardReceiptState): BoardWriteResult {
            acks += BoardAck(boardId, eventId, state)
            ackGate?.let { return it.await() }
            if (ackResults.isNotEmpty()) return ackResults.removeFirst()
            return BoardWriteResult.Ok
        }

        override suspend fun post(boardId: String, input: BoardPostInput, clientRequestId: String): BoardWriteResult {
            posts += BoardPostCall(boardId, input, clientRequestId)
            postGate?.let { return it.await() }
            return postResult
        }

        override suspend fun updatePlan(boardId: String, input: BoardPlanInput) = BoardWriteResult.Ok
        override fun reload(boardId: String) = Unit
    }

    private data class BoardAck(val boardId: String, val eventId: String, val state: BoardReceiptState)
    private data class BoardPostCall(val boardId: String, val input: BoardPostInput, val clientRequestId: String)
    @Test
    fun t_DP_9_controlsRevealOnDisconnect() {
        val vm = DevicePreviewViewModel(FakeDevicePreviewClient(), "thread-1")
        vm.setDevices(listOf(devicePreview()))
        vm.onFrame(byteArrayOf(1), 1, 1)
        vm.toggleControls()
        assertFalse(vm.uiState.value.controlsVisible)
        vm.onStreamError("Disconnected")
        assertTrue(vm.uiState.value.controlsVisible)
    }

    @Test
    fun t_AS_1_selection() {
        val feed = listOf(AutomationFeedEntry(listOf(AutomationActivity("running", true, "Safari", "source", "item"), AutomationActivity("finished", true, "Other"))))
        assertEquals(ActiveThreadAutomation(true, "Safari", "source"), findActiveThreadAutomation(feed))
        assertFalse(findActiveThreadAutomation(listOf(AutomationFeedEntry(listOf(AutomationActivity("completed", true))))).active)
        assertEquals(Wave11FText.Res(R.string.w11f_remote_computer_use_active), automationTitle(null))
        assertEquals(Wave11FText.Res(R.string.w11f_remote_controlling_target, "Safari"), automationTitle("Safari"))
        assertEquals(RemoteMachineTarget("node:1", "node:1"), automationRemoteMachine(null, "goat2-remote:node%3A1:thread"))
        assertNull(automationRemoteMachine(null, "goat2-remote:%ZZ:thread"))
        assertEquals(ActiveThreadAutomation(true, null, "item"), findActiveThreadAutomation(listOf(AutomationFeedEntry(listOf(AutomationActivity("waiting", true, null, null, "item"))))))
    }

    @Test
    fun t_AS_2_stopStates() = runTest {
        var reason = ""
        val vm = AutomationStripViewModel(ComputerUseStopClient { _, _, _, r -> reason = r })
        vm.stop("env", null, null)
        assertEquals(AutomationStopStatus.STOPPED, vm.state.value.status)
        assertEquals("Emergency stop requested from mobile", reason)
        val failure = AutomationStripViewModel(ComputerUseStopClient { _, _, _, _ -> throw IllegalStateException("  failed  ") })
        failure.stop("env", null, null)
        assertEquals(Wave11FText.Raw("failed"), failure.state.value.error)
        val fallback = AutomationStripViewModel(ComputerUseStopClient { _, _, _, _ -> throw IllegalStateException(" ") })
        fallback.stop("env", null, null)
        assertEquals(Wave11FText.Res(R.string.w11f_remote_could_not_stop_computer_use), fallback.state.value.error)
        assertEquals(Wave11FText.Res(R.string.w11f_remote_emergency_stop), automationStopLabel(false))
        assertEquals(Wave11FText.Res(R.string.w11f_remote_stopping_ellipsis), automationStopLabel(true))
        assertEquals(Wave11FText.Res(R.string.w11f_remote_computer_use_stopped), AUTOMATION_STOPPED)
        assertEquals(Wave11FText.Res(R.string.w11f_remote_resume_on_desktop), AUTOMATION_RESUME)
    }

}

@OptIn(ExperimentalCoroutinesApi::class)
class Wave11FRemoteBrowserReviewTest {
    @Before fun setUp() { Dispatchers.setMain(UnconfinedTestDispatcher()) }
    @After fun tearDown() { Dispatchers.resetMain() }

    private class Client : RemoteBrowserClient {
        val take = CompletableDeferred<RemoteBrowserControlState>()
        val released = mutableListOf<String?>()
        var opened: RemoteBrowserOpenResult? = null
        var openGate: CompletableDeferred<RemoteBrowserOpenResult>? = null
        override suspend fun takeControl(threadId: String, surface: RemoteBrowserSurface, tabId: String?) = take.await()
        override suspend fun releaseControl(threadId: String, surface: RemoteBrowserSurface, tabId: String?) { released.add(tabId) }
        override suspend fun sendInput(threadId: String, surface: RemoteBrowserSurface, tabId: String?, generation: Long, input: RemoteBrowserInput) = Unit
        override suspend fun openAddress(threadId: String, tabId: String?, url: String): RemoteBrowserOpenResult = openGate?.await() ?: opened ?: error("unused")
        override suspend fun emergencyStop(threadId: String, surface: RemoteBrowserSurface, reason: String) = Unit
    }
    private fun control() = RemoteBrowserControlState("thread", RemoteBrowserSurface.BROWSER, "a")

    @Test fun t_RB_14_lateTakeAfterRevocationIsReleased() {
        val client = Client()
        val vm = RemoteBrowserViewModel(client, control())
        vm.takeControl()
        vm.setCapabilities(false, true, false)
        client.take.complete(control().copy(controller = RemoteBrowserController.YOU, canOperate = true))
        assertFalse(vm.uiState.value.hasControlLease)
        assertEquals(listOf("a"), client.released)
    }

    @Test fun t_RB_15_tabChangesDoNotHideOffReason() {
        val vm = RemoteBrowserViewModel(Client(), control())
        vm.setLiveAccess(RemoteBrowserLiveAccess.OFF)
        vm.onTabs(listOf(RemoteBrowserTab("b", RemoteBrowserTabOwner.AGENT)), true)
        assertEquals("live_access_off", vm.uiState.value.unavailableReason)
    }

    @Test fun t_RB_16_lateTakeAfterRetargetAndDisconnectIsReleased() {
        for (disconnect in listOf(false, true)) {
            val client = Client()
            val vm = RemoteBrowserViewModel(client, control())
            vm.onTabs(listOf(RemoteBrowserTab("a", RemoteBrowserTabOwner.AGENT), RemoteBrowserTab("b", RemoteBrowserTabOwner.PERSON)), true)
            vm.takeControl()
            if (disconnect) vm.onDisconnected() else vm.selectTab("b")
            client.take.complete(control().copy(controller = RemoteBrowserController.YOU, canOperate = true))
            assertFalse(vm.uiState.value.hasControlLease)
            assertEquals(listOf("a"), client.released)
        }
    }

    @Test fun t_RB_17_requestedTabAppearsLater() {
        val client = Client()
        val held = control().copy(controller = RemoteBrowserController.YOU, canOperate = true)
        val vm = RemoteBrowserViewModel(client, held)
        vm.onTabs(listOf(RemoteBrowserTab("a", RemoteBrowserTabOwner.AGENT)), true)
        client.opened = RemoteBrowserOpenResult(held, "b")
        vm.updateAddress("example.com")
        vm.submitAddress()
        assertEquals("a", vm.uiState.value.selectedTabId)
        vm.onTabs(listOf(RemoteBrowserTab("a", RemoteBrowserTabOwner.AGENT), RemoteBrowserTab("b", RemoteBrowserTabOwner.PERSON)), true)
        assertEquals("b", vm.uiState.value.selectedTabId)
    }


    @Test fun t_RB_18_lateTakeAfterStopIsReleased() {
        val client = Client()
        val vm = RemoteBrowserViewModel(client, control())
        vm.setCapabilities(true, true, true)
        vm.takeControl()
        vm.emergencyStop()
        client.take.complete(control().copy(controller = RemoteBrowserController.YOU, canOperate = true))
        assertFalse(vm.uiState.value.hasControlLease)
        assertTrue(client.released.any { it == "a" })
    }

    @Test fun t_RB_19_clearHoldingReleasesLease() {
        val client = Client()
        val vm = RemoteBrowserViewModel(client, control().copy(controller = RemoteBrowserController.YOU, canOperate = true))
        val store = androidx.lifecycle.ViewModelStore()
        val factory = object : androidx.lifecycle.ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : androidx.lifecycle.ViewModel> create(modelClass: Class<T>): T = vm as T
        }
        androidx.lifecycle.ViewModelProvider(store, factory)[RemoteBrowserViewModel::class.java]
        store.clear()
        assertEquals(listOf("a"), client.released)
    }


    @Test fun t_RB_20_clearPendingTakeReleasesLateGrant() {
        val client = Client()
        val vm = RemoteBrowserViewModel(client, control())
        val store = androidx.lifecycle.ViewModelStore()
        val factory = object : androidx.lifecycle.ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : androidx.lifecycle.ViewModel> create(modelClass: Class<T>): T = vm as T
        }
        androidx.lifecycle.ViewModelProvider(store, factory)[RemoteBrowserViewModel::class.java]
        vm.takeControl()
        store.clear()
        client.take.complete(control().copy(controller = RemoteBrowserController.YOU, canOperate = true))
        assertFalse(vm.uiState.value.hasControlLease)
        assertEquals(listOf("a"), client.released)
    }


    @Test fun t_RB_21_lateOpenAfterRevocationIsReleased() {
        val client = Client()
        client.openGate = CompletableDeferred()
        val held = control().copy(controller = RemoteBrowserController.YOU, canOperate = true)
        val vm = RemoteBrowserViewModel(client, held)
        vm.updateAddress("example.com")
        vm.submitAddress()
        vm.setCapabilities(false, true, false)
        client.openGate!!.complete(RemoteBrowserOpenResult(held.copy(tabId = "new"), "new"))
        assertFalse(vm.uiState.value.hasControlLease)
        assertTrue(client.released.contains("new"))
    }

}

@OptIn(ExperimentalCoroutinesApi::class)
class Wave11FDeviceVoiceReviewTest {
    @Before fun setup() { Dispatchers.setMain(UnconfinedTestDispatcher()) }
    @After fun teardown() { Dispatchers.resetMain() }
    private class Recorder : VoiceTranscriber {
        val gate = CompletableDeferred<Unit>()
        var stops = 0
        var releases = 0
        override suspend fun requestPermission() = VoicePermission(true, true)
        override suspend fun prepare(locale: String) = Unit
        override suspend fun record(forDurationSeconds: Int) = Unit
        override suspend fun stop(): String? { stops++; gate.await(); return "recording" }
        override suspend fun transcribe(uri: String, locale: String) = "text"
        override fun release(uri: String?) { releases++ }
    }
    private val draft = object : VoiceDraftBinding {
        override fun capture() = VoiceDraftSnapshot("owner", "", 0, 0, 1)
        override fun commit(text: String, caret: Int) = Unit
    }
    @Test fun t_VI_9_pendingStopRetainsOwner() {
        val recorder = Recorder()
        val first = VoiceInputViewModel(recorder, draft)
        val second = VoiceInputViewModel(Recorder(), draft)
        first.start(); first.cancel(); second.start()
        assertEquals(VoiceInputMessages.ALREADY_ACTIVE, second.state.value.error)
        recorder.gate.complete(Unit)
        assertEquals(1, recorder.releases)
    }
    @Test fun t_VI_10_clearStopsRecorder() {
        val recorder = Recorder()
        val vm = VoiceInputViewModel(recorder, draft)
        val store = androidx.lifecycle.ViewModelStore()
        val factory = object : androidx.lifecycle.ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : androidx.lifecycle.ViewModel> create(modelClass: Class<T>): T = vm as T
        }
        androidx.lifecycle.ViewModelProvider(store, factory)[VoiceInputViewModel::class.java]
        vm.start(); store.clear()
        assertEquals(1, recorder.stops)
        recorder.gate.complete(Unit)
        assertEquals(1, recorder.releases)
    }
}

class Wave11FDeviceStreamReviewTest {
    @Before fun setup() { Dispatchers.setMain(UnconfinedTestDispatcher()) }
    @After fun teardown() { Dispatchers.resetMain() }

    @Test fun t_DP_10_oldDeviceFrameDoesNotConnectNewDevice() {
        val vm = DevicePreviewViewModel(object : DevicePreviewClient {
            override suspend fun sendInput(key: DevicePreviewKey, input: DeviceInput) = Unit
            override suspend fun shutdown(key: DevicePreviewKey) = Unit
            override suspend fun retryHost(hostId: String) = Unit
            override suspend fun inspectDeviceTools() = Unit
        }, "thread")
        val a = DevicePreview("host", "a", "thread", DevicePlatform.IOS, false)
        val b = DevicePreview("host", "b", "thread", DevicePlatform.IOS, false)
        vm.setDevices(listOf(a, b))
        val generation = vm.uiState.value.streamGeneration
        val oldFrame = { vm.onFrame(a.key, generation, byteArrayOf(1), 1, 1) }
        vm.selectDevice(b.key)
        oldFrame()
        assertFalse(vm.uiState.value.inputConnected)
        assertNull(vm.uiState.value.frame)
    }
    @Test fun t_DP_11_focusLossInvalidatesStream() {
        val vm = DevicePreviewViewModel(object : DevicePreviewClient {
            override suspend fun sendInput(key: DevicePreviewKey, input: DeviceInput) = Unit
            override suspend fun shutdown(key: DevicePreviewKey) = Unit
            override suspend fun retryHost(hostId: String) = Unit
            override suspend fun inspectDeviceTools() = Unit
        }, "thread")
        val device = DevicePreview("host", "a", "thread", DevicePlatform.IOS, false)
        vm.setDevices(listOf(device))
        val generation = vm.uiState.value.streamGeneration
        vm.onFrame(device.key, generation, byteArrayOf(1), 1, 1)
        vm.setFocused(false)
        assertFalse(vm.uiState.value.isStreamMounted)
        assertFalse(vm.uiState.value.canControl)
        assertNull(vm.uiState.value.frame)
        vm.setFocused(true)
        vm.onFrame(device.key, generation, byteArrayOf(2), 1, 1)
        assertFalse(vm.uiState.value.inputConnected)
        assertNull(vm.uiState.value.frame)
    }

}

@OptIn(ExperimentalCoroutinesApi::class)
class Wave11FBoardPostFailureTest {
    @Before fun setup() { Dispatchers.setMain(UnconfinedTestDispatcher()) }
    @After fun teardown() { Dispatchers.resetMain() }

    @Test fun t_TB_8_postRefusedShowsTryAgain() {
        val client = object : ThreadBoardClient {
            override suspend fun ack(boardId: String, eventId: String, state: BoardReceiptState) = BoardWriteResult.Ok
            override suspend fun post(boardId: String, input: BoardPostInput, clientRequestId: String) = BoardWriteResult.Refused("no", "nope")
            override suspend fun updatePlan(boardId: String, input: BoardPlanInput) = BoardWriteResult.Ok
            override fun reload(boardId: String) = Unit
        }
        val vm = ThreadBoardViewModel(client, "board")
        vm.applySnapshot(emptyList(), emptyMap(), listOf(BoardMembership("member", true)), 1)
        vm.updateDraft("  hello  ")
        vm.post()
        assertEquals("  hello  ", vm.uiState.value.draft)
        assertTrue(vm.uiState.value.showsTryAgain)
        vm.updateDraft("changed")
        assertFalse(vm.uiState.value.showsTryAgain)
    }

    @Test fun t_TB_9_postThrownThenRetryReusesRequestId() {
        val calls = mutableListOf<Pair<BoardPostInput, String>>()
        val client = object : ThreadBoardClient {
            override suspend fun ack(boardId: String, eventId: String, state: BoardReceiptState) = BoardWriteResult.Ok
            override suspend fun post(boardId: String, input: BoardPostInput, clientRequestId: String): BoardWriteResult {
                calls.add(input to clientRequestId)
                if (calls.size == 1) throw IllegalStateException("offline")
                return BoardWriteResult.Ok
            }
            override suspend fun updatePlan(boardId: String, input: BoardPlanInput) = BoardWriteResult.Ok
            override fun reload(boardId: String) = Unit
        }
        var serial = 0
        val vm = ThreadBoardViewModel(client, "board", newRequestId = { "request-" + (++serial) })
        vm.applySnapshot(emptyList(), emptyMap(), listOf(BoardMembership("member", true)), 1)
        vm.updateDraft("  hello  ")
        vm.post()
        assertTrue(vm.uiState.value.showsTryAgain)
        assertEquals("  hello  ", vm.uiState.value.draft)
        vm.retry()
        assertEquals(2, calls.size)
        assertEquals(calls[0], calls[1])
        assertEquals("request-1", calls[1].second)
        assertEquals("hello", calls[1].first.text)
        assertEquals(listOf("member"), calls[1].first.to)
        assertFalse(vm.uiState.value.showsTryAgain)
        assertEquals("", vm.uiState.value.draft)
    }

    private class RecordingBoardClient : ThreadBoardClient {
        val posts = mutableListOf<Pair<BoardPostInput, String>>()
        var gate: CompletableDeferred<BoardWriteResult>? = null
        override suspend fun ack(boardId: String, eventId: String, state: BoardReceiptState) = BoardWriteResult.Ok
        override suspend fun post(boardId: String, input: BoardPostInput, clientRequestId: String): BoardWriteResult {
            posts += input to clientRequestId
            return gate?.await() ?: BoardWriteResult.Ok
        }
        val plans = mutableListOf<BoardPlanInput>()
        var planResult: () -> BoardWriteResult = { BoardWriteResult.Ok }
        var reloads = 0
        override suspend fun updatePlan(boardId: String, input: BoardPlanInput): BoardWriteResult {
            plans += input
            return planResult()
        }
        override fun reload(boardId: String) { reloads++ }
    }

    private fun steerVm(client: ThreadBoardClient, vararg members: BoardMembership): ThreadBoardViewModel {
        var serial = 0
        val vm = ThreadBoardViewModel(client, "board", newRequestId = { "id-" + (++serial) })
        vm.applySnapshot(emptyList(), emptyMap(), members.toList(), members.count { it.active })
        return vm
    }

    @Test fun t_TB_10_departedRecipientIsNeverReplaced() {
        val client = RecordingBoardClient()
        val vm = steerVm(client, BoardMembership("m1", true), BoardMembership("m2", true))
        vm.selectMember("m2")
        vm.updateDraft("for two")
        vm.applySnapshot(emptyList(), emptyMap(), listOf(BoardMembership("m1", true), BoardMembership("m2", false)), 1)
        val state = vm.uiState.value
        assertEquals(BoardSteerRecipient.Departed("m2"), state.recipient)
        assertNull(state.selectedMemberId)
        assertFalse(state.canSend)
        assertEquals(Wave11FText.Res(R.string.w11f_board_steer_departed, "m2"), state.departedNotice)
        vm.post()
        assertTrue(client.posts.isEmpty())
        vm.selectMember("m1")
        assertEquals("m1", vm.uiState.value.selectedMemberId)
        assertEquals("for two", vm.uiState.value.draft)
        assertNull(vm.uiState.value.steer.drafts["m2"])
        vm.post()
        assertEquals(listOf("m1"), client.posts.single().first.to)
    }

    @Test fun t_TB_11_draftsStayWithTheirMember() {
        val client = RecordingBoardClient()
        val vm = steerVm(client, BoardMembership("m1", true), BoardMembership("m2", true))
        vm.updateDraft("alpha")
        vm.selectMember("m2")
        assertEquals("", vm.uiState.value.draft)
        vm.updateDraft("beta")
        vm.selectMember("m1")
        assertEquals("alpha", vm.uiState.value.draft)
        vm.selectMember("ghost")
        assertEquals("m1", vm.uiState.value.selectedMemberId)
        vm.post()
        assertEquals("alpha" to "id-1", client.posts.single().first.text to client.posts.single().second)
        assertEquals("beta", vm.uiState.value.steer.drafts["m2"])
    }

    @Test fun t_TB_12_holdKeepsDraftAndBlocksSending() {
        val client = RecordingBoardClient()
        val vm = steerVm(client, BoardMembership("m1", true))
        vm.updateDraft("later")
        vm.toggleHold()
        assertTrue(vm.uiState.value.steer.held)
        assertFalse(vm.uiState.value.canSend)
        assertEquals(Wave11FText.Res(R.string.w11f_board_steer_held), BOARD_STEER_HELD_NOTICE)
        vm.post()
        assertTrue(client.posts.isEmpty())
        assertEquals("later", vm.uiState.value.draft)
        vm.toggleHold()
        assertTrue(vm.uiState.value.canSend)
        vm.post()
        assertEquals(1, client.posts.size)
    }

    @Test fun t_TB_13_textTypedWhileSendingSurvivesTheAnswer() {
        val client = RecordingBoardClient()
        client.gate = CompletableDeferred()
        val vm = steerVm(client, BoardMembership("m1", true))
        vm.updateDraft("one")
        vm.post()
        assertTrue(vm.uiState.value.sending)
        vm.updateDraft("two")
        client.gate!!.complete(BoardWriteResult.Ok)
        assertFalse(vm.uiState.value.sending)
        assertEquals("two", vm.uiState.value.draft)
        assertEquals("m1", boardMemberDisplay("m1", null))
        assertEquals("Builder", boardMemberDisplay("thr_0123456789abcdef", "Builder"))
        assertEquals("thr_01234567", boardMemberDisplay("thr_0123456789abcdef", null))
    }

    private fun planVm(client: ThreadBoardClient, plan: BoardPlanView, canWrite: Boolean = true): ThreadBoardViewModel {
        val vm = ThreadBoardViewModel(client, "board", canWrite = canWrite, newRequestId = { "outcome-new" })
        vm.applySnapshot(emptyList(), emptyMap(), listOf(BoardMembership("m1", true)), 1, plan = plan)
        return vm
    }

    private val samplePlan = BoardPlanView(
        goal = BoardGoal("Ship Wave 11F", "Android parity with RN"),
        revision = 3,
        outcomes = listOf(
            BoardOutcome("o1", "Browser", status = BoardOutcomeStatus.WORKING, latestSeq = 4, channel = "ui", members = listOf("m1")),
            BoardOutcome("o2", "Device", status = BoardOutcomeStatus.NEEDS_YOU, hostNames = listOf("lidge")),
            BoardOutcome("o3", "Voice"),
            BoardOutcome("o4", "Find", status = BoardOutcomeStatus.DONE),
        ),
    )

    @Test fun t_TB_14_overviewShowsGoalOutcomesAndMembers() {
        val vm = planVm(RecordingBoardClient(), samplePlan)
        val state = vm.uiState.value
        assertEquals("Ship Wave 11F", state.plan.goal?.title)
        assertEquals(listOf("o1", "o2", "o3"), state.visibleOutcomes.map { it.id })
        assertTrue(state.showsAllOutcomesButton)
        vm.expandOutcomes()
        assertEquals(4, vm.uiState.value.visibleOutcomes.size)
        assertFalse(vm.uiState.value.showsAllOutcomesButton)
        assertEquals(Wave11FText.Res(R.string.w11f_board_status_waiting), boardOutcomeStatusLabel(null))
        assertEquals(Wave11FText.Res(R.string.w11f_board_needs_you), boardOutcomeStatusLabel(BoardOutcomeStatus.NEEDS_YOU))
        assertEquals("@owner", boardMemberAlias(BoardMembership("a", true, origin = BoardMemberOrigin.OWNER, alias = "x")))
        assertEquals("@scout", boardMemberAlias(BoardMembership("a", true, alias = "@scout")))
        assertNull(boardMemberAlias(BoardMembership("a", true)))
        assertEquals(BoardMemberStatus.DONE, boardMemberStatus(BoardMembership("a", true, status = BoardMemberStatus.DONE, muted = true)))
        assertEquals(BoardMemberStatus.MUTED, boardMemberStatus(BoardMembership("a", true, status = BoardMemberStatus.WORKING, muted = true)))
        assertEquals(BoardMemberStatus.WAITING, boardMemberStatus(BoardMembership("a", true)))
    }

    @Test fun t_TB_15_addOutcomeSendsTheWholePlanAtItsRevision() {
        val client = RecordingBoardClient()
        val vm = planVm(client, samplePlan)
        vm.updateOutcomeDraft("   ")
        vm.addOutcome()
        assertTrue(client.plans.isEmpty())
        vm.updateOutcomeDraft("  Board  ")
        assertTrue(vm.uiState.value.canAddOutcome)
        vm.addOutcome()
        val plan = client.plans.single()
        assertEquals(3L, plan.expectedRevision)
        assertEquals(BoardGoal("Ship Wave 11F", "Android parity with RN"), plan.goal)
        assertEquals(BoardPlanOutcomeInput("o1", "Browser", "ui", listOf("m1")), plan.outcomes.first())
        assertEquals(BoardPlanOutcomeInput("outcome-new", "Board"), plan.outcomes.last())
        assertEquals(5, plan.outcomes.size)
        assertEquals("", vm.uiState.value.outcomeDraft)

        val readOnly = RecordingBoardClient()
        val roVm = planVm(readOnly, samplePlan.copy(tombstoned = true))
        assertTrue(roVm.uiState.value.plan.isReadOnly)
        roVm.updateOutcomeDraft("x")
        assertFalse(roVm.uiState.value.canAddOutcome)
        roVm.addOutcome()
        val noWrite = RecordingBoardClient()
        val nwVm = planVm(noWrite, samplePlan, canWrite = false)
        nwVm.updateOutcomeDraft("x")
        nwVm.addOutcome()
        assertTrue(readOnly.plans.isEmpty() && noWrite.plans.isEmpty())
    }

    @Test fun t_TB_16_planConflictAndFailureOfferTryAgain() {
        val client = RecordingBoardClient()
        client.planResult = { BoardWriteResult.Refused("plan_conflict", "stale") }
        val vm = planVm(client, samplePlan)
        vm.updateOutcomeDraft("Board")
        vm.addOutcome()
        assertEquals(BOARD_PLAN_CONFLICT_MESSAGE, vm.uiState.value.planConflictMessage)
        assertTrue(vm.uiState.value.showsPlanTryAgain)
        assertEquals("Board", vm.uiState.value.outcomeDraft)
        vm.retryPlan()
        assertEquals(1, client.reloads)
        assertNull(vm.uiState.value.planConflictMessage)
        assertFalse(vm.uiState.value.showsPlanTryAgain)

        client.planResult = { BoardWriteResult.Refused("unavailable", "down") }
        vm.addOutcome()
        assertNull(vm.uiState.value.planConflictMessage)
        assertTrue(vm.uiState.value.showsPlanTryAgain)
        client.planResult = { throw IllegalStateException("offline") }
        vm.retryPlan()
        vm.addOutcome()
        assertTrue(vm.uiState.value.showsPlanTryAgain)
        assertFalse(vm.uiState.value.planSaving)
        assertEquals(2, client.reloads)
    }
}

/** Review r1 P1-4: a read-only or tombstoned board blocks every write (RN MobileBoardHost.tsx:124,140). */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave11FBoardReadOnlyTest {
    @Before fun setup() { Dispatchers.setMain(UnconfinedTestDispatcher()) }
    @After fun teardown() { Dispatchers.resetMain() }

    private class CountingClient : ThreadBoardClient {
        var acks = 0
        var posts = 0
        override suspend fun ack(boardId: String, eventId: String, state: BoardReceiptState): BoardWriteResult { acks++; return BoardWriteResult.Ok }
        override suspend fun post(boardId: String, input: BoardPostInput, clientRequestId: String): BoardWriteResult { posts++; return BoardWriteResult.Ok }
        override suspend fun updatePlan(boardId: String, input: BoardPlanInput) = BoardWriteResult.Ok
        override fun reload(boardId: String) = Unit
    }

    @Test fun t_TB_17_readOnlyBoardBlocksResolvePostAndClear() {
        val client = CountingClient()
        val vm = ThreadBoardViewModel(client, "board")
        val events = listOf(BoardEvent(1, "ask", BoardAuthor.Member("m1"), BoardEventKind.ASK, "Which flavor?"))
        vm.applySnapshot(events, emptyMap(), listOf(BoardMembership("m1", true)), 1, plan = BoardPlanView(readOnly = true))
        vm.updateDraft("go")
        val state = vm.uiState.value
        assertFalse(state.writable)
        assertFalse(state.canSend)
        vm.post()
        vm.resolve("ask")
        vm.clearAllStale()
        assertEquals(0, client.posts)
        assertEquals(0, client.acks)

        vm.applySnapshot(events, emptyMap(), listOf(BoardMembership("m1", true)), 1, plan = BoardPlanView())
        assertTrue(vm.uiState.value.writable)
        vm.resolve("ask")
        assertEquals(1, client.acks)
    }

    @Test fun t_TB_18_chipTitlesAreKeyedByThreadKey() {
        val vm = ThreadBoardViewModel(CountingClient(), "board")
        vm.applySnapshot(
            emptyList(), emptyMap(), listOf(BoardMembership("bmb_1", true, threadKey = "thr_builder")), 1,
            threadTitles = mapOf("thr_builder" to "Builder"),
        )
        assertEquals("Builder", vm.uiState.value.memberName("bmb_1"))
        assertEquals("ghost", vm.uiState.value.memberName("ghost"))
    }
}

/** Review r1 P1-1..P1-3: shared per-target control queue, non-blocking stop, open tab lease, epoch/disconnect, curtain precedence. */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave11FRemoteBrowserReviewR1Test {
    @Before fun setUp() { Dispatchers.setMain(UnconfinedTestDispatcher()) }
    @After fun tearDown() { Dispatchers.resetMain() }

    private class Client : RemoteBrowserClient {
        val takes = mutableListOf<String?>()
        val releases = mutableListOf<String?>()
        val inputs = mutableListOf<Pair<String?, RemoteBrowserInput>>()
        var takeGate: CompletableDeferred<RemoteBrowserControlState>? = null
        var releaseGate: CompletableDeferred<Unit>? = null
        var stopGate: CompletableDeferred<Unit>? = null
        var openGate: CompletableDeferred<RemoteBrowserOpenResult>? = null
        var openResult: RemoteBrowserOpenResult? = null
        var releaseError: Throwable? = null

        override suspend fun takeControl(
            threadId: String,
            surface: RemoteBrowserSurface,
            tabId: String?,
        ): RemoteBrowserControlState {
            takes += tabId
            takeGate?.let { return it.await() }
            return RemoteBrowserControlState(threadId, surface, tabId, RemoteBrowserController.YOU, canOperate = true)
        }

        override suspend fun releaseControl(threadId: String, surface: RemoteBrowserSurface, tabId: String?) {
            releases += tabId
            releaseGate?.await()
            releaseError?.let { throw it }
        }

        override suspend fun sendInput(
            threadId: String,
            surface: RemoteBrowserSurface,
            tabId: String?,
            generation: Long,
            input: RemoteBrowserInput,
        ) {
            inputs += tabId to input
        }

        override suspend fun openAddress(threadId: String, tabId: String?, url: String): RemoteBrowserOpenResult {
            openGate?.let { return it.await() }
            return openResult ?: error("open result missing")
        }

        override suspend fun emergencyStop(threadId: String, surface: RemoteBrowserSurface, reason: String) {
            stopGate?.await()
        }
    }

    private fun clearVm(vm: RemoteBrowserViewModel) {
        val store = androidx.lifecycle.ViewModelStore()
        val factory = object : androidx.lifecycle.ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : androidx.lifecycle.ViewModel> create(modelClass: Class<T>): T = vm as T
        }
        androidx.lifecycle.ViewModelProvider(store, factory)[RemoteBrowserViewModel::class.java]
        store.clear()
    }

    private fun frameImage() = RemoteBrowserFrame.Image(
        seq = 1,
        width = 100,
        height = 100,
        viewportWidth = 100,
        viewportHeight = 100,
        bytes = byteArrayOf(1, 2, 3),
    )

    @Test fun t_RB_22_stopThenClearStillReleasesAndRetries() {
        val dispatcher = StandardTestDispatcher()
        Dispatchers.setMain(dispatcher)
        runTest(dispatcher) {
            val client = Client()
            client.releaseGate = CompletableDeferred()
            client.releaseError = IllegalStateException("transient")
            val vm = RemoteBrowserViewModel(
                client,
                RemoteBrowserControlState("thr-stop-clear", RemoteBrowserSurface.BROWSER, "a", RemoteBrowserController.YOU, canOperate = true),
            )
            vm.setCapabilities(phoneMayOperate = true, hostAdvertisesControl = true, hostAdvertisesStop = true)
            vm.emergencyStop()
            dispatcher.scheduler.runCurrent()
            assertEquals(1, client.releases.size)

            clearVm(vm)
            client.releaseGate!!.complete(Unit)
            client.releaseGate = null
            dispatcher.scheduler.runCurrent()

            dispatcher.scheduler.advanceTimeBy(250)
            dispatcher.scheduler.runCurrent()
            assertEquals(2, client.releases.size)

            client.releaseError = null
            dispatcher.scheduler.advanceTimeBy(500)
            dispatcher.scheduler.runCurrent()
            assertEquals(3, client.releases.size)

            dispatcher.scheduler.advanceTimeBy(10_000)
            dispatcher.scheduler.runCurrent()
            assertEquals(3, client.releases.size)
        }
    }

    @Test fun t_RB_23_hungReleaseDoesNotDelayStoppedState() {
        val client = Client()
        client.stopGate = CompletableDeferred()
        client.releaseGate = CompletableDeferred()
        val vm = RemoteBrowserViewModel(
            client,
            RemoteBrowserControlState("thr-hung-stop", RemoteBrowserSurface.DESKTOP, null, RemoteBrowserController.YOU, canOperate = true),
        ) { 5_000L }
        vm.onFrame(frameImage())
        vm.setCapabilities(phoneMayOperate = true, hostAdvertisesControl = true, hostAdvertisesStop = true)
        vm.emergencyStop()
        assertTrue(vm.uiState.value.stopInFlight)

        client.stopGate!!.complete(Unit)
        assertFalse(vm.uiState.value.stopInFlight)
        assertTrue(vm.uiState.value.desktopStopped)
        assertEquals("stopped", vm.uiState.value.unavailableReason)
        assertFalse(vm.uiState.value.showStop)
        assertNull(vm.uiState.value.frame)

        client.releaseGate!!.complete(Unit)
    }

    @Test fun t_RB_24_staleRetryDoesNotReleaseNewerVmLease() {
        val dispatcher = StandardTestDispatcher()
        Dispatchers.setMain(dispatcher)
        runTest(dispatcher) {
            val client = Client()
            client.releaseError = IllegalStateException("transient")
            val held = RemoteBrowserControlState("thr-stale-retry", RemoteBrowserSurface.BROWSER, "a", RemoteBrowserController.YOU, canOperate = true)
            val vm1 = RemoteBrowserViewModel(client, held)
            vm1.releaseControl()
            clearVm(vm1)
            dispatcher.scheduler.runCurrent()
            assertEquals(1, client.releases.size)

            client.releaseError = null
            val vm2 = RemoteBrowserViewModel(client, held.copy(controller = RemoteBrowserController.NONE, canOperate = false))
            vm2.onControlState(held.copy(generation = 2))
            assertTrue(vm2.uiState.value.hasControlLease)

            dispatcher.scheduler.advanceTimeBy(10_000)
            dispatcher.scheduler.runCurrent()
            assertEquals(1, client.releases.size)
            assertTrue(vm2.uiState.value.hasControlLease)
        }
    }

    /** Review r2 P1: a stale open reply must not release a lease a newer viewer claimed after the request began (RN useGoat2LiveView.ts:523-537). */
    @Test fun t_RB_32_staleOpenReplyDoesNotReleaseNewerVmLease() {
        val client = Client()
        client.openGate = CompletableDeferred()
        val heldA = RemoteBrowserControlState("thr-stale-open", RemoteBrowserSurface.BROWSER, "a", RemoteBrowserController.YOU, canOperate = true)
        val vm1 = RemoteBrowserViewModel(client, heldA)
        vm1.onTabs(listOf(RemoteBrowserTab("a", RemoteBrowserTabOwner.AGENT)), ownersReady = true)
        vm1.onFrame(frameImage())
        vm1.updateAddress("example.com")
        vm1.submitAddress()
        vm1.releaseControl()
        assertEquals(listOf<String?>("a"), client.releases)

        val heldB = heldA.copy(tabId = "b", generation = 5)
        val vm2 = RemoteBrowserViewModel(client, heldB)
        assertTrue(vm2.uiState.value.hasControlLease)

        client.openGate!!.complete(RemoteBrowserOpenResult(control = heldB.copy(generation = 4), openedTabId = "b"))
        assertTrue(client.releases.none { it == "b" })
        assertTrue(vm2.uiState.value.hasControlLease)
    }

    @Test fun t_RB_25_takeControlSerializedBehindReleaseAcrossVms() {
        val client = Client()
        client.releaseGate = CompletableDeferred()
        val base = RemoteBrowserControlState("thr-fifo", RemoteBrowserSurface.BROWSER, "a")
        val vm1 = RemoteBrowserViewModel(client, base.copy(controller = RemoteBrowserController.YOU, canOperate = true))
        vm1.releaseControl()
        assertEquals(1, client.releases.size)

        val vm2 = RemoteBrowserViewModel(client, base)
        vm2.takeControl()
        assertEquals(0, client.takes.size)

        client.releaseGate!!.complete(Unit)
        assertEquals(1, client.takes.size)
        assertTrue(vm2.uiState.value.hasControlLease)
    }

    @Test fun t_RB_26_unreadyOpenedTabIdDoesNotApplyOrReleaseNewLease() {
        val client = Client()
        val heldA = RemoteBrowserControlState("thr-open-pending", RemoteBrowserSurface.BROWSER, "a", RemoteBrowserController.YOU, canOperate = true, generation = 3)
        val heldB = heldA.copy(tabId = "b", generation = 9)
        val vm = RemoteBrowserViewModel(client, heldA)
        vm.onTabs(listOf(RemoteBrowserTab("a", RemoteBrowserTabOwner.AGENT)), ownersReady = true)
        vm.onFrame(frameImage())
        client.openResult = RemoteBrowserOpenResult(control = heldB, openedTabId = "b")

        vm.updateAddress("example.com")
        vm.submitAddress()
        assertEquals("a", vm.uiState.value.selectedTabId)
        assertEquals("a", vm.uiState.value.control.tabId)
        assertEquals(3L, vm.uiState.value.control.generation)
        vm.tap(100.0, 100.0, 50.0, 50.0)
        assertTrue(client.inputs.all { it.first == "a" })

        vm.onTabs(
            listOf(RemoteBrowserTab("a", RemoteBrowserTabOwner.AGENT), RemoteBrowserTab("b", RemoteBrowserTabOwner.PERSON)),
            ownersReady = true,
        )
        assertEquals("b", vm.uiState.value.selectedTabId)
        assertTrue(vm.uiState.value.hasControlLease)
        assertEquals("b", vm.uiState.value.control.tabId)
        assertEquals(9L, vm.uiState.value.control.generation)
        assertTrue(client.releases.none { it == "b" })
    }

    @Test fun t_RB_27_staleTakeClearsInFlightAndDropsStaleErrors() {
        val client = Client()
        client.takeGate = CompletableDeferred()
        val base = RemoteBrowserControlState("thr-stale-err", RemoteBrowserSurface.BROWSER, "a")
        val vm = RemoteBrowserViewModel(client, base)
        vm.onTabs(
            listOf(RemoteBrowserTab("a", RemoteBrowserTabOwner.AGENT), RemoteBrowserTab("b", RemoteBrowserTabOwner.PERSON)),
            ownersReady = true,
        )
        vm.takeControl()
        assertTrue(vm.uiState.value.takeInFlight)
        vm.selectTab("b")
        assertFalse(vm.uiState.value.takeInFlight)
        assertTrue(vm.uiState.value.canTakeControl)
        client.takeGate!!.completeExceptionally(IllegalStateException("stale take fail"))
        assertNull(vm.uiState.value.errorMessage)

        val openClient = Client()
        openClient.openGate = CompletableDeferred()
        val openVm = RemoteBrowserViewModel(
            openClient,
            base.copy(threadId = "thr-stale-open", controller = RemoteBrowserController.YOU, canOperate = true),
        )
        openVm.onTabs(
            listOf(RemoteBrowserTab("a", RemoteBrowserTabOwner.AGENT), RemoteBrowserTab("b", RemoteBrowserTabOwner.PERSON)),
            ownersReady = true,
        )
        openVm.onFrame(frameImage())
        openVm.updateAddress("example.com")
        openVm.submitAddress()
        assertTrue(openVm.uiState.value.addressOpening)
        openVm.selectTab("b")
        assertFalse(openVm.uiState.value.addressOpening)
        openClient.openGate!!.completeExceptionally(IllegalStateException("stale open fail"))
        assertNull(openVm.uiState.value.errorMessage)
    }

    @Test fun t_RB_28_lateYouGrantAfterDisconnectDoesNotRetryForever() {
        val dispatcher = StandardTestDispatcher()
        Dispatchers.setMain(dispatcher)
        runTest(dispatcher) {
            val client = Client()
            client.takeGate = CompletableDeferred()
            client.releaseError = IllegalStateException("offline")
            val base = RemoteBrowserControlState("thr-disc-late", RemoteBrowserSurface.BROWSER, "a")
            val vm = RemoteBrowserViewModel(client, base)
            vm.takeControl()
            dispatcher.scheduler.runCurrent()

            vm.onDisconnected()
            dispatcher.scheduler.runCurrent()

            client.takeGate!!.complete(base.copy(controller = RemoteBrowserController.YOU, canOperate = true))
            dispatcher.scheduler.runCurrent()
            dispatcher.scheduler.advanceTimeBy(30_000)
            dispatcher.scheduler.runCurrent()

            assertTrue("expected at most 1 release after disconnect, got ${client.releases.size}", client.releases.size <= 1)
        }
    }

    @Test fun t_RB_29_unavailableWhileOffOrStoppedKeepsCurtainAndTakeDisabled() {
        val offVm = RemoteBrowserViewModel(
            Client(),
            RemoteBrowserControlState("thr-curtain-off", RemoteBrowserSurface.BROWSER, "a"),
        )
        offVm.setLiveAccess(RemoteBrowserLiveAccess.OFF)
        offVm.onFrame(RemoteBrowserFrame.Unavailable("windowUnknown"))
        assertEquals("live_access_off", offVm.uiState.value.unavailableReason)
        assertFalse(offVm.uiState.value.canTakeControl)

        val stoppedVm = RemoteBrowserViewModel(
            Client(),
            RemoteBrowserControlState("thr-curtain-stop", RemoteBrowserSurface.DESKTOP, null, RemoteBrowserController.YOU, canOperate = true),
        ) { 5_000L }
        stoppedVm.onFrame(frameImage())
        stoppedVm.setCapabilities(phoneMayOperate = true, hostAdvertisesControl = true, hostAdvertisesStop = true)
        stoppedVm.emergencyStop()
        assertTrue(stoppedVm.uiState.value.desktopStopped)
        stoppedVm.onFrame(RemoteBrowserFrame.Unavailable("windowUnknown"))
        assertEquals("stopped", stoppedVm.uiState.value.unavailableReason)
        assertEquals(Wave11FText.Res(R.string.w11f_remote_computer_use_stopped), stoppedVm.uiState.value.unavailableMessage)
        assertFalse(stoppedVm.uiState.value.canTakeControl)
    }

    @Test fun t_RB_30_sessionClosedErrorStopsReleaseRetries() {
        val dispatcher = StandardTestDispatcher()
        Dispatchers.setMain(dispatcher)
        runTest(dispatcher) {
            val client = Client()
            client.releaseError = RemoteBrowserSessionClosedException("wire closed")
            val vm = RemoteBrowserViewModel(
                client,
                RemoteBrowserControlState("thr-closed-err", RemoteBrowserSurface.BROWSER, "a", RemoteBrowserController.YOU, canOperate = true),
            )
            vm.releaseControl()
            dispatcher.scheduler.runCurrent()
            assertEquals(1, client.releases.size)
            assertEquals(0, vm.uiState.value.pendingReleaseCount)

            dispatcher.scheduler.advanceTimeBy(30_000)
            dispatcher.scheduler.runCurrent()
            assertEquals(1, client.releases.size)
        }
    }

    @Test fun t_RB_31_cancelAndReleaseControlReleasesLeaseAndCancelsPendingTake() {
        val heldClient = Client()
        val heldVm = RemoteBrowserViewModel(
            heldClient,
            RemoteBrowserControlState("thr-inactive-held", RemoteBrowserSurface.BROWSER, "a", RemoteBrowserController.YOU, canOperate = true),
        )
        heldVm.cancelAndReleaseControl()
        assertFalse(heldVm.uiState.value.hasControlLease)
        assertEquals(listOf("a"), heldClient.releases)

        val takeClient = Client()
        takeClient.takeGate = CompletableDeferred()
        val base = RemoteBrowserControlState("thr-inactive-take", RemoteBrowserSurface.BROWSER, "a")
        val takeVm = RemoteBrowserViewModel(takeClient, base)
        takeVm.takeControl()
        assertTrue(takeVm.uiState.value.takeInFlight)
        takeVm.cancelAndReleaseControl()
        assertFalse(takeVm.uiState.value.takeInFlight)
        takeClient.takeGate!!.complete(base.copy(controller = RemoteBrowserController.YOU, canOperate = true))
        assertFalse(takeVm.uiState.value.hasControlLease)
        assertEquals(listOf("a"), takeClient.releases)
    }
}

/** Wave 11F routes register through the A1 navigator only with a host source for their streams. */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave11FNavigatorRegistrationTest {
    @Before fun setup() { Dispatchers.setMain(UnconfinedTestDispatcher()) }
    @After fun teardown() { Dispatchers.resetMain() }

    private val ref = si.goat.mobile.navigation.GoatThreadRef("env", "thr_1")

    private fun registry(
        browser: RemoteBrowserSource? = null,
        device: si.goat.mobile.features.liveview.devicepreview.DevicePreviewSource? = null,
    ) = si.goat.mobile.navigation.GoatDestinationRegistry().apply {
        registerWorkspaceDestinations(
            si.goat.mobile.core.rpc.UnboundGoatCoreClient(),
            si.goat.mobile.features.threads.detail.ThreadDraftStore(),
            isPreviewDemoActive = false,
            remoteBrowserSource = browser,
            devicePreviewSource = device,
        ) { null }
    }

    @Test fun t_NAV_1_withoutHostSourcesBothRoutesStayClosed() {
        val registry = registry()
        assertFalse(registry.isRegistered(si.goat.mobile.navigation.GoatRouteName.ThreadBrowserPreview))
        assertFalse(registry.isRegistered(si.goat.mobile.navigation.GoatRouteName.ThreadDevicePreview))
        assertFalse(registry.canDraw(si.goat.mobile.navigation.GoatRoute.ThreadBrowserPreview(ref)))
        assertFalse(registry.canDraw(si.goat.mobile.navigation.GoatRoute.ThreadDevicePreview(ref)))
        assertTrue(registry.isRegistered(si.goat.mobile.navigation.GoatRouteName.PullRequests))
    }

    @Test fun t_NAV_2_hostSourcesRegisterAndDrawBothRoutes() {
        val browser = object : RemoteBrowserSource {
            override val client: RemoteBrowserClient = Wave11FNavFakes.browserClient
            override fun connect(threadId: String, viewModel: RemoteBrowserViewModel) = AutoCloseable {}
        }
        val device = object : si.goat.mobile.features.liveview.devicepreview.DevicePreviewSource {
            override val devices = kotlinx.coroutines.flow.MutableStateFlow<List<DevicePreview>?>(null)
            override val loadError = kotlinx.coroutines.flow.MutableStateFlow<si.goat.mobile.features.liveview.overlay.Wave11FText?>(null)
            override val hostState = kotlinx.coroutines.flow.MutableStateFlow(
                si.goat.mobile.features.liveview.devicepreview.DevicePreviewHostState(),
            )
            override val client: DevicePreviewClient = Wave11FNavFakes.deviceClient
            override fun retryLoad() = Unit
            override fun connect(threadId: String, viewModel: DevicePreviewViewModel) = AutoCloseable {}
        }
        val registry = registry(browser, device)
        assertTrue(registry.canDraw(si.goat.mobile.navigation.GoatRoute.ThreadBrowserPreview(ref)))
        assertTrue(registry.canDraw(si.goat.mobile.navigation.GoatRoute.ThreadDevicePreview(ref)))
    }
}

private object Wave11FNavFakes {
    val browserClient = object : RemoteBrowserClient {
        override suspend fun takeControl(threadId: String, surface: RemoteBrowserSurface, tabId: String?) =
            RemoteBrowserControlState(threadId, surface, tabId)
        override suspend fun releaseControl(threadId: String, surface: RemoteBrowserSurface, tabId: String?) = Unit
        override suspend fun sendInput(threadId: String, surface: RemoteBrowserSurface, tabId: String?, generation: Long, input: RemoteBrowserInput) = Unit
        override suspend fun openAddress(threadId: String, tabId: String?, url: String) =
            RemoteBrowserOpenResult(RemoteBrowserControlState(threadId, RemoteBrowserSurface.BROWSER, tabId))
        override suspend fun emergencyStop(threadId: String, surface: RemoteBrowserSurface, reason: String) = Unit
    }
    val deviceClient = object : DevicePreviewClient {
        override suspend fun sendInput(key: DevicePreviewKey, input: DeviceInput) = Unit
        override suspend fun shutdown(key: DevicePreviewKey) = Unit
        override suspend fun retryHost(hostId: String) = Unit
        override suspend fun inspectDeviceTools() = Unit
    }
}
