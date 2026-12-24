package si.goat.mobile

import android.content.Intent
import android.content.pm.PackageManager
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import android.view.inspector.WindowInspector
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.compositionContext
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.window.Dialog
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.test.core.app.ApplicationProvider
import java.io.File
import java.time.Duration
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.android.asCoroutineDispatcher
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.android.controller.ActivityController
import org.robolectric.annotation.Config
import org.robolectric.shadow.api.Shadow
import org.robolectric.shadows.AudioDeviceInfoBuilder
import org.robolectric.shadows.ShadowWindowManagerImpl
import si.goat.mobile.app.GoatNativeApplication
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.voice.GlobalVoiceInputControl
import si.goat.mobile.features.voice.GlobalVoiceInputRegistry
import si.goat.mobile.features.voice.VoiceComposerController
import si.goat.mobile.features.voice.VoiceDraftBinding
import si.goat.mobile.features.voice.VoiceDraftSnapshot
import si.goat.mobile.features.voice.VoicePermission
import si.goat.mobile.features.voice.VoicePhase
import si.goat.mobile.features.voice.VoiceRecordingClock
import si.goat.mobile.features.voice.VoiceTranscriber
import si.goat.mobile.features.voice.live.AndroidLiveVoiceAudioEngine
import si.goat.mobile.features.voice.live.AndroidLiveVoiceAudioRouter
import si.goat.mobile.features.voice.live.HostBackedLiveVoiceSessionController
import si.goat.mobile.features.voice.live.LiveVoiceAudioBridge
import si.goat.mobile.features.voice.live.LiveVoiceAudioFocusController
import si.goat.mobile.features.voice.live.LiveVoiceAudioOutput
import si.goat.mobile.features.voice.live.LiveVoiceAudioRoute
import si.goat.mobile.features.voice.live.LiveVoiceAudioRouteListener
import si.goat.mobile.features.voice.live.LiveVoiceAudioRouter
import si.goat.mobile.features.voice.live.LiveVoiceCallEntry
import si.goat.mobile.features.voice.live.LiveVoiceCallHost
import si.goat.mobile.features.voice.live.LiveVoiceCallStore
import si.goat.mobile.features.voice.live.LiveVoiceCallTarget
import si.goat.mobile.features.voice.live.LiveVoiceHttpResponse
import si.goat.mobile.features.voice.live.LiveVoiceHttpTransport
import si.goat.mobile.features.voice.live.LiveVoiceNotice
import si.goat.mobile.features.voice.live.LiveVoicePermissionChecker
import si.goat.mobile.features.voice.live.LiveVoicePrivacyRecord
import si.goat.mobile.features.voice.live.LiveVoiceV2ByokStore
import si.goat.mobile.features.voice.live.LiveVoiceV2SessionState
import si.goat.mobile.features.voice.live.LiveVoiceV2StateHolder
import si.goat.mobile.features.voice.live.LiveVoiceV2WireClient
import si.goat.mobile.features.voice.live.LiveVoiceWebSocketConnection
import si.goat.mobile.features.voice.live.LiveVoiceWebSocketTransport
import si.goat.mobile.features.voice.live.LiveVoiceWsFrame
import si.goat.mobile.features.voice.live.PreferencesLiveVoicePrivacyRecord
import si.goat.mobile.features.voice.live.formatLiveVoiceElapsed
import si.goat.mobile.features.voice.live.rememberThreadLiveVoiceEntry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Android Beta .22 lane A3: voice controls above sheets, live call ways out, audio route, privacy and call summary. */
@OptIn(ExperimentalComposeUiApi::class, ExperimentalMaterial3Api::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xxhdpi")
class Beta22LiveVoiceParityTest {
    private val cleanups = ArrayDeque<() -> Unit>()

    // Each test drives its own recomposer. The one Compose shares across a process stops for good after some Robolectric
    // tests, and every later test would then draw a single frame.
    private val frames = BroadcastFrameClock()
    private var frameNanos = 0L
    private lateinit var recomposer: Recomposer

    @Before
    fun setUp() {
        val ui = Handler(Looper.getMainLooper()).asCoroutineDispatcher() + frames
        recomposer = Recomposer(ui)
        val job = CoroutineScope(ui).launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
        cleanups.addLast {
            recomposer.cancel()
            job.cancel()
        }
    }

    @After
    fun tearDown() {
        LiveVoiceCallStore.Default.end()
        while (cleanups.isNotEmpty()) cleanups.removeLast().invoke()
        idle()
    }

    // V1: an open microphone keeps its controls above sheets and dialogs.

    @Test
    fun v1_theCallPillMovesAboveASheetAndAboveADialogOnTopOfIt() {
        val store = store()
        val call = runningCall(store)
        store.minimize()
        val sheet = mutableStateOf(false)
        val dialog = mutableStateOf(false)
        val screen = render {
            LiveVoiceCallHost(store = store)
            if (sheet.value) ModalBottomSheet(onDismissRequest = {}) { Text("Bot home") }
            if (dialog.value) Dialog(onDismissRequest = {}) { Text("Really delete?") }
        }
        assertEquals("No sheet: the pill stays in the activity", screen.root, windowOf("End call"))

        sheet.value = true
        screen.loseFocus()
        assertAbove("End call", "Bot home")

        dialog.value = true
        idle()
        windowOf("Bot home").loseWindowFocus()
        assertAbove("End call", "Really delete?")
        click("Mute")
        assertTrue(call.holder.state.value.isMuted)

        dialog.value = false
        sheet.value = false
        idle(1_000)
        screen.gainFocus()
        assertEquals("The pill returns to the activity", screen.root, windowOf("End call"))
        assertEquals("One pill only", 1, labels().count { it == "End call" })
    }

    @Test
    fun v1_theOpenCardFoldsWhenASheetOpensAndOpensAgainAboveIt() {
        val store = store()
        val call = runningCall(store)
        val sheet = mutableStateOf(false)
        val screen = render {
            LiveVoiceCallHost(store = store)
            if (sheet.value) ModalBottomSheet(onDismissRequest = {}) { Text("Bot home") }
        }
        assertEquals(screen.root, windowOf("Minimize call"))
        sheet.value = true
        screen.loseFocus()
        assertEquals("The sheet the person opened must be readable", false, store.call.value?.expanded)
        assertAbove("Open live voice", "Bot home")

        click("Open live voice")
        idle()
        assertAbove("Minimize call", "Bot home")
        click("End")
        assertNull(store.call.value)
        assertFalse(call.holder.state.value.isActive)
    }

    @Test
    fun v1_dictationIntoTheComposerUnderASheetCanBeFinishedFromAboveTheSheet() {
        val dictation = Dictation()
        dictation.composer.start()
        idle()
        dictation.registry.setOwnerFocused("bot:1", true)
        val sheet = mutableStateOf(false)
        val screen = render {
            GlobalVoiceInputControl(registry = dictation.registry) { Text("Bot chat") }
            if (sheet.value) ModalBottomSheet(onDismissRequest = {}) { Text("Bot home") }
        }
        assertFalse("The composer shows its own controls", "Finish dictation" in labels())
        sheet.value = true
        screen.loseFocus()
        assertAbove("Finish dictation", "Bot home")
        click("Finish dictation")
        idle()
        assertEquals(VoicePhase.IDLE, dictation.phase)
        assertEquals("Hello done", dictation.draft.text)
    }

    // V3: typing during a call.

    @Test
    fun v3_aTypedReplyGoesOutAsTypedInput() {
        val store = store()
        val call = runningCall(store)
        render { LiveVoiceCallHost(store = store) }
        click("Type")
        type("Use the release branch")
        click("Send")
        assertEquals(listOf("Use the release branch"), call.typed())
    }

    // V5: a microphone conflict is explained.

    @Test
    fun v5_dictationDuringACallSaysWhyItDidNotStart() {
        val live = Call()
        LiveVoiceCallStore.Default.open(target("thr_1")) { live.controller }
        live.controller.start()
        idle()
        val dictation = Dictation()
        dictation.composer.start()
        idle()
        assertEquals("Silent refusal", VoicePhase.ERROR, dictation.phase)
    }

    // V6: which thread, which computer, how long.

    @Test
    fun v6_theCardAndThePillNameTheThreadAndCountTheTime() {
        val store = store()
        runningCall(store)
        render { LiveVoiceCallHost(store = store) }
        idle(65_000)
        assertTrue("Thread title missing in ${labels()}", "Release notes" in labels())
        assertTrue("Time missing in ${labels()}", labels().any { it.startsWith("1:0") })
        store.minimize()
        idle()
        assertTrue("Release notes" in labels())
        assertFalse("TalkBack would speak a clock in the pill every second", labels().any { it.startsWith("1:0") })
    }

    // V7: a denied microphone.

    @Test
    fun v7_aDeniedMicrophoneOffersTheSettings() {
        val store = store()
        val call = Call(store, micAllowed = false)
        call.controller.start()
        idle()
        assertEquals(LiveVoiceV2SessionState.ERROR, call.holder.state.value.sessionState)
        val screen = render { LiveVoiceCallHost(store = store) }
        click("Open settings")
        val intent = shadowOf(screen.controller.get()).nextStartedActivity
        assertEquals(android.provider.Settings.ACTION_APPLICATION_DETAILS_SETTINGS, intent?.action)
    }

    @Test
    fun v7_theCardIsStillThereAfterTheSettings() {
        val store = store()
        val call = Call(store, micAllowed = false)
        call.controller.start()
        idle()
        render { LiveVoiceCallHost(store = store) }
        lifecycle.registry.currentState = Lifecycle.State.CREATED
        lifecycle.registry.currentState = Lifecycle.State.RESUMED
        idle()
        assertTrue("${labels()}", "Start" in labels())
        assertNotNull(store.call.value)
    }

    // B13: after the call.

    @Test
    fun b13_endingACallKeepsItsWordsAndOffersToCallAgain() {
        val store = store()
        val call = runningCall(store)
        call.emit(1, caption(0, "Ship it on Friday"))
        render { LiveVoiceCallHost(store = store) }
        idle(61_000)
        click("End")
        assertNull("The microphone is released", store.call.value)
        assertTrue("Ship it on Friday" in labels())
        assertTrue("Length missing in ${labels()}", labels().any { it.startsWith("Call ended") && "1:0" in it })
        assertTrue("Call again" in labels())
    }

    // More of V1: what the pill window must leave alone.

    @Test
    fun v1_bothPillsSettleAboveASheetAndReturnWhenItCloses() {
        val live = Call()
        LiveVoiceCallStore.Default.open(target("thr_1")) { live.controller }
        live.controller.start()
        idle()
        LiveVoiceCallStore.Default.minimize()
        val dictation = Dictation()
        dictation.composer.start()
        dictation.registry.setOwnerFocused("bot:1", false)
        val sheet = mutableStateOf(false)
        val screen = render {
            GlobalVoiceInputControl(registry = dictation.registry) { Text("Threads") }
            LiveVoiceCallHost()
            if (sheet.value) ModalBottomSheet(onDismissRequest = {}) { Text("Bot home") }
        }
        sheet.value = true
        screen.loseFocus()
        assertAbove("End call", "Bot home")
        assertAbove("Dismiss voice input error", "Bot home")
        val settled = windows().toList()
        idle(1_000)
        assertEquals("The pills must not take turns", settled, windows())

        sheet.value = false
        idle(1_000)
        screen.gainFocus()
        assertEquals(screen.root, windowOf("End call"))
        assertEquals("Every extra window is gone", listOf(screen.root), windows())
    }

    @Test
    fun v1_thePillWindowNeverTakesTheFocusAndGoesAwayWithTheCall() {
        val store = store()
        runningCall(store)
        store.minimize()
        val screen = render {
            LiveVoiceCallHost(store = store)
            ModalBottomSheet(onDismissRequest = {}) { Text("Bot home") }
        }
        screen.loseFocus()
        val params = windowOf("End call").layoutParams as WindowManager.LayoutParams
        assertTrue("The sheet keeps its keyboard and Back", params.flags and WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE != 0)
        assertEquals("Touches beside the pill reach the sheet", WindowManager.LayoutParams.WRAP_CONTENT, params.height)
        val count = windows().size
        click("End call")
        assertEquals(count - 1, windows().size)
        assertNull(store.call.value)
    }

    @Test
    @Config(sdk = [28])
    fun v1_beforeAndroid10AnActivityWithoutFocusGetsThePillInItsOwnWindow() {
        val store = store()
        runningCall(store)
        store.minimize()
        val screen = render { LiveVoiceCallHost(store = store) }
        val windows = Shadow.extract<ShadowWindowManagerImpl>(screen.controller.get().windowManager)
        screen.gainFocus()
        composeRoots(screen.root).forEach { it.measureAndLayoutForTest() }
        assertEquals(listOf(screen.root), windows.views)
        screen.loseFocus()
        composeRoots(screen.root).forEach { it.measureAndLayoutForTest() }
        idle()
        assertEquals("The pill has its own window", 2, windows.views.size)
        assertTrue("End call" in nodes(windows.views.last()).flatMap { it.names() })
        screen.gainFocus()
        composeRoots(screen.root).forEach { it.measureAndLayoutForTest() }
        idle()
        assertEquals(listOf(screen.root), windows.views)
    }

    @Test
    @Config(sdk = [28])
    fun v1_beforeAndroid10TheOpenCardStaysAndThePillJoinsIt() {
        val store = store()
        runningCall(store)
        val opened = mutableStateOf(false)
        val screen = render { if (opened.value) LiveVoiceCallHost(store = store) }
        val windows = Shadow.extract<ShadowWindowManagerImpl>(screen.controller.get().windowManager)
        screen.gainFocus()
        opened.value = true
        idle()
        composeRoots(screen.root).forEach { it.measureAndLayoutForTest() }
        screen.loseFocus()
        composeRoots(screen.root).forEach { it.measureAndLayoutForTest() }
        idle()
        assertEquals("The permission prompt takes the focus too", true, store.call.value?.expanded)
        assertTrue("End call" in nodes(windows.views.last()).flatMap { it.names() })
    }

    @Test
    fun v1_aPillAboveASheetCanBeDraggedOutOfTheWay() {
        val store = store()
        runningCall(store)
        store.minimize()
        val screen = render {
            LiveVoiceCallHost(store = store)
            ModalBottomSheet(onDismissRequest = {}) { Text("Bot home") }
        }
        screen.loseFocus()
        val window = windowOf("End call")
        fun y() = (window.layoutParams as WindowManager.LayoutParams).y
        val top = y()
        fun touch(action: Int, rawY: Float) {
            val now = SystemClock.uptimeMillis()
            // The window stays put under a real finger, so the position inside it does not change.
            window.dispatchTouchEvent(MotionEvent.obtain(now, now, action, 200f, 60f + rawY, 0).apply { offsetLocation(0f, -rawY) })
            idle(16)
        }
        touch(MotionEvent.ACTION_DOWN, 0f)
        for (step in 1..10) touch(MotionEvent.ACTION_MOVE, 200f * step)
        assertTrue("It follows the finger: ${y()}", y() > top + 1_000)
        touch(MotionEvent.ACTION_UP, 2_000f)
        assertTrue("It rests low: ${y()}", y() > top + 1_000)
        assertNotNull("A drag is no tap", store.call.value)
        assertEquals(false, store.call.value?.expanded)
    }

    // V2: a work card opens its thread.

    @Test
    fun v2_openThreadGoesToTheLinkedThreadOnTheCallsComputerAndFoldsTheCall() {
        val store = store()
        val call = runningCall(store)
        call.emit(1, work(state = "running", title = "Fix the build", links = listOf("thread" to "thread:thr_9")))
        val opened = mutableListOf<Pair<String, String>>()
        var ready = false
        render { LiveVoiceCallHost(store = store, onOpenThread = { env, id -> ready.also { if (it) opened += env to id } }) }
        click("Fix the build")
        click("Open thread")
        assertEquals("A refused navigation leaves the card up", true, store.call.value?.expanded)
        ready = true
        click("Open thread")
        assertEquals(listOf("env-1" to "thr_9"), opened)
        assertEquals(false, store.call.value?.expanded)
        assertTrue(call.holder.state.value.isActive)
    }

    @Test
    fun v2_onlyAThreadPageGetsALink() {
        val call = Call(store())
        call.controller.start()
        idle()
        call.emit(1, work("running", "Ask the bot", jobId = "bot", links = listOf("thread" to "bot:b1:thread:thr_2")))
        call.emit(2, work("needs_input", "Pick a branch", jobId = "ask"))
        call.emit(3, work("running", "Read a file", jobId = "tool"))
        val cards = call.holder.state.value.workCards.associateBy { it.work.jobId }
        assertNull("A bot's chat is no thread page", cards.getValue("bot").threadToOpen)
        assertEquals("The answer goes into the call's own thread", "thr_1", cards.getValue("ask").threadToOpen)
        assertNull(cards.getValue("tool").threadToOpen)
    }

    @Test
    fun v2_theAppOpensTheThreadPage() {
        val app = ApplicationProvider.getApplicationContext<GoatNativeApplication>()
        val activity = Robolectric.buildActivity(MainActivity::class.java, Intent(app, MainActivity::class.java))
        activity.get().window.decorView.compositionContext = recomposer
        activity.setup()
        cleanups.addLast { activity.pause().stop().destroy() }
        idle()
        val call = Call()
        LiveVoiceCallStore.Default.open(target("thr_1")) { call.controller }
        call.controller.start()
        idle()
        call.emit(1, work("needs_input", "Pick a branch", links = listOf("thread" to "thread:thr_9")))
        click("Open thread")
        val route = activity.get().navigationState.stack.last().route as GoatRoute.Thread
        assertEquals(GoatThreadRef("env-1", "thr_9"), route.threadRef)
        assertEquals(false, LiveVoiceCallStore.Default.call.value?.expanded)
    }

    // More of V3.

    @Test
    fun v3_wordsThatWereNotSentStayInTheField() {
        val store = store()
        val call = runningCall(store)
        call.emit(1, work("needs_input", "Pick a branch"))
        render { LiveVoiceCallHost(store = store) }
        assertEquals("On the card and in the controls", 2, labels().count { it == "Type" })
        click("Type")
        type("main")
        call.socket.accepts = false
        click("Send")
        assertTrue("${labels()}", "Couldn’t send that. Try again." in labels())
        assertEquals("main", fieldText())
        call.socket.accepts = true
        click("Send")
        assertEquals(listOf("main"), call.typed())
        assertEquals("", fieldText())
        click("Stop typing")
        assertTrue("Type" in labels())
    }

    @Test
    fun v3_aServiceThatTakesNoTypingSendsThePersonToTheThread() {
        val store = store()
        val call = Call(store, canType = false)
        call.controller.start()
        idle()
        val opened = mutableListOf<String>()
        render { LiveVoiceCallHost(store = store, onOpenThread = { _, id -> opened.add(id) }) }
        click("Type")
        assertEquals(listOf("thr_1"), opened)
        assertEquals(false, store.call.value?.expanded)
    }

    @Test
    fun v3_theDraftSurvivesAFoldedCall() {
        val store = store()
        runningCall(store)
        render { LiveVoiceCallHost(store = store) }
        click("Type")
        type("Use the release")
        click("Minimize call")
        click("Open live voice")
        assertEquals("Use the release", fieldText())
    }

    @Test
    fun v3_withoutTypingACardLeadsToItsOwnThread() {
        val store = store()
        val call = Call(store, canType = false)
        call.controller.start()
        idle()
        call.emit(1, work("needs_input", "Pick a branch", links = listOf("thread" to "thread:thr_9")))
        val opened = mutableListOf<String>()
        render { LiveVoiceCallHost(store = store, onOpenThread = { _, id -> opened.add(id) }) }
        click("Type")
        assertEquals(listOf("thr_9"), opened)
    }

    // V4 and V8: where the call plays.

    private fun device(type: Int): AudioDeviceInfo = AudioDeviceInfoBuilder.newBuilder().setType(type).build()

    private val audioManager get() = ApplicationProvider.getApplicationContext<GoatNativeApplication>().getSystemService(AudioManager::class.java)

    private inner class Routed : LiveVoiceAudioRouteListener {
        val routes = mutableListOf<LiveVoiceAudioRoute>()
        var lost = 0
        var aloud: Boolean? = null
        val router = AndroidLiveVoiceAudioRouter(ApplicationProvider.getApplicationContext<GoatNativeApplication>())
        val now get() = routes.last().output

        fun start() = apply {
            router.start({ it() }, this)
            idle()
            cleanups.addLast(router::stop)
        }

        override fun onRouteChanged(route: LiveVoiceAudioRoute) {
            routes += route
        }

        override fun onHeadsetLost(playsAloud: Boolean) {
            lost++
            aloud = playsAloud
        }
    }

    private fun connect(vararg devices: AudioDeviceInfo) {
        shadowOf(audioManager).setAvailableCommunicationDevices(devices.toList())
        shadowOf(audioManager).setOutputDevices(devices.toList())
    }

    @Test
    fun v4_theSpeakerIsTheDefaultAndTheEarpieceIsOneTapAway() {
        connect(device(AudioDeviceInfo.TYPE_BUILTIN_EARPIECE), device(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER))
        val routed = Routed().start()
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, audioManager.mode)
        assertEquals(LiveVoiceAudioRoute(LiveVoiceAudioOutput.SPEAKER, LiveVoiceAudioOutput.EARPIECE), routed.routes.single())
        assertEquals(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER, audioManager.communicationDevice?.type)

        routed.router.setSpeakerOn(false)
        assertEquals(LiveVoiceAudioOutput.EARPIECE, routed.now)
        assertEquals(AudioDeviceInfo.TYPE_BUILTIN_EARPIECE, audioManager.communicationDevice?.type)

        routed.router.stop()
        assertEquals(AudioManager.MODE_NORMAL, audioManager.mode)
        assertNull(audioManager.communicationDevice)
    }

    @Test
    @Config(sdk = [30])
    fun v4_beforeAndroid12TheSpeakerphoneSwitchDoesTheSame() {
        connect(device(AudioDeviceInfo.TYPE_BUILTIN_EARPIECE), device(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER))
        val routed = Routed().start()
        @Suppress("DEPRECATION")
        fun speakerphone() = audioManager.isSpeakerphoneOn
        assertTrue(speakerphone())
        routed.router.setSpeakerOn(false)
        assertFalse(speakerphone())
        assertEquals(LiveVoiceAudioOutput.EARPIECE, routed.now)
        routed.router.stop()
        assertEquals(AudioManager.MODE_NORMAL, audioManager.mode)
    }

    @Test
    fun v4_aMovedCallKeepsCallModeWhenTheOldOneCleansUpLate() {
        connect(device(AudioDeviceInfo.TYPE_BUILTIN_EARPIECE), device(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER))
        val old = Routed().start()
        val moved = Routed().start()
        old.router.stop()
        assertEquals(AudioManager.MODE_IN_COMMUNICATION, audioManager.mode)
        assertEquals(LiveVoiceAudioOutput.SPEAKER, moved.now)
    }

    @Test
    fun v4_theCallControlSwitchesAndIsHiddenWithoutAChoice() {
        val store = store()
        val call = runningCall(store)
        render { LiveVoiceCallHost(store = store) }
        assertFalse("Use the phone earpiece" in labels())
        call.audio.route!!.onRouteChanged(LiveVoiceAudioRoute(LiveVoiceAudioOutput.SPEAKER, LiveVoiceAudioOutput.EARPIECE))
        click("Use the phone earpiece")
        assertEquals(listOf(false), call.audio.speaker)
        call.audio.route!!.onRouteChanged(LiveVoiceAudioRoute(LiveVoiceAudioOutput.EARPIECE, LiveVoiceAudioOutput.EARPIECE))
        click("Use the speaker")
        assertEquals(listOf(false, true), call.audio.speaker)
        call.audio.route!!.onRouteChanged(LiveVoiceAudioRoute(LiveVoiceAudioOutput.SPEAKER, null))
        assertFalse(labels().any { it.startsWith("Use the") })
    }

    @Test
    fun v4_theEngineEntersAndLeavesCallModeWithTheMicrophone() {
        val events = mutableListOf<String>()
        val router = object : LiveVoiceAudioRouter {
            override fun start(offMain: (() -> Unit) -> Unit, listener: LiveVoiceAudioRouteListener) {
                events += "start"
            }
            override fun setSpeakerOn(on: Boolean) {
                events += "speaker $on"
            }
            override fun stop() {
                events += "stop"
            }
        }
        val engine = AndroidLiveVoiceAudioEngine(
            permissionChecker = object : LiveVoicePermissionChecker {
                override suspend fun requestRecordAudioPermission() = true
            },
            captureFactory = { null.also { events += "microphone" } },
            audioFocus = object : LiveVoiceAudioFocusController {
                override fun requestFocus(onFocusLost: (permanent: Boolean) -> Unit, onFocusGained: () -> Unit) = true
                override fun abandonFocus() = Unit
            },
            ioDispatcher = Dispatchers.Main,
            audioRouter = router,
        )
        engine.setRouteListener(Routed())
        engine.startCapture(16_000) { _, _ -> }
        engine.setSpeakerOn(false)
        engine.releaseAll()
        idle()
        assertEquals(listOf("start", "microphone", "speaker false", "stop"), events)
    }

    @Test
    fun v4_theAppMayChangeTheAudioRoute() {
        val app = ApplicationProvider.getApplicationContext<GoatNativeApplication>()
        val asked = app.packageManager.getPackageInfo(app.packageName, PackageManager.GET_PERMISSIONS).requestedPermissions.orEmpty()
        assertTrue("Android ignores the route without it", android.Manifest.permission.MODIFY_AUDIO_SETTINGS in asked)
    }

    @Test
    fun v8_aHeadsetTakesTheCallAndLosingItMutesAndNeverPlaysAloud() {
        val earpiece = device(AudioDeviceInfo.TYPE_BUILTIN_EARPIECE)
        val speaker = device(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER)
        val headset = device(AudioDeviceInfo.TYPE_WIRED_HEADSET)
        connect(earpiece, speaker)
        val routed = Routed().start()
        shadowOf(audioManager).setAvailableCommunicationDevices(listOf(earpiece, speaker, headset))
        shadowOf(audioManager).addOutputDevice(headset, true)
        idle()
        assertEquals(LiveVoiceAudioRoute(LiveVoiceAudioOutput.HEADSET, LiveVoiceAudioOutput.HEADSET), routed.routes.last())
        assertEquals(0, routed.lost)

        shadowOf(audioManager).setAvailableCommunicationDevices(listOf(earpiece, speaker))
        shadowOf(audioManager).removeOutputDevice(headset, true)
        idle()
        assertEquals(1, routed.lost)
        assertEquals(false, routed.aloud)
        assertEquals(LiveVoiceAudioOutput.EARPIECE, routed.now)
    }

    @Test
    fun v8_aTabletWithoutAnEarpieceStopsPlayingWhenTheHeadsetGoes() {
        val speaker = device(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER)
        val headset = device(AudioDeviceInfo.TYPE_WIRED_HEADSET)
        connect(speaker, headset)
        val routed = Routed().start()
        assertEquals(LiveVoiceAudioOutput.HEADSET, routed.now)
        shadowOf(audioManager).setAvailableCommunicationDevices(listOf(speaker))
        shadowOf(audioManager).removeOutputDevice(headset, true)
        idle()
        assertEquals(true, routed.aloud)
        assertEquals(LiveVoiceAudioRoute(LiveVoiceAudioOutput.SPEAKER, null), routed.routes.last())

        val store = store()
        val call = runningCall(store)
        call.audio.route!!.onHeadsetLost(playsAloud = true)
        assertTrue(call.holder.state.value.isSpeakerMuted)
        assertEquals("The reply that was playing stops", 1, call.audio.cuts)
        render { LiveVoiceCallHost(store = store) }
        assertTrue("${labels()}", labels().any { it.startsWith("Headset disconnected") && "Replies silenced" in it })
    }

    @Test
    fun v8_becomingNoisyMutesTheMicrophoneOnlyWhileACallRuns() {
        connect(device(AudioDeviceInfo.TYPE_BUILTIN_EARPIECE), device(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER))
        val routed = Routed().start()
        val app = ApplicationProvider.getApplicationContext<GoatNativeApplication>()
        app.sendBroadcast(Intent(AudioManager.ACTION_AUDIO_BECOMING_NOISY))
        idle()
        assertEquals(1, routed.lost)
        routed.router.stop()
        app.sendBroadcast(Intent(AudioManager.ACTION_AUDIO_BECOMING_NOISY))
        idle()
        assertEquals(1, routed.lost)
    }

    @Test
    fun v8_theCallSaysWhyTheMicrophoneIsOff() {
        val store = store()
        val call = runningCall(store)
        render { LiveVoiceCallHost(store = store) }
        call.audio.route!!.onHeadsetLost(playsAloud = false)
        idle()
        assertTrue(call.holder.state.value.isMuted)
        assertEquals(true, call.audio.mutes.last())
        assertTrue("Headset disconnected, microphone muted" in labels())
        click("Unmute")
        assertFalse(call.holder.state.value.headsetLost)
    }

    // B02: the privacy notice.

    private class Privacy : LiveVoicePrivacyRecord {
        val accepted = mutableSetOf<String>()
        override fun isAccepted(environmentId: String) = environmentId in accepted
        override fun accept(environmentId: String) {
            accepted += environmentId
        }
    }

    private fun entry(store: LiveVoiceCallStore, call: Call, id: String = "thr_1", privacy: LiveVoicePrivacyRecord? = null, title: String = "Release notes") =
        LiveVoiceCallEntry(LiveVoiceCallTarget("env-1", "thread:$id", title, "Studio"), store, privacy = privacy) { call.controller }

    @Test
    fun b02_nothingStartsBeforeThePersonAcceptsTheNoticeOnce() {
        val store = store()
        val privacy = Privacy()
        val first = Call()
        render { LiveVoiceCallHost(store = store) }
        entry(store, first, privacy = privacy).open()
        idle()
        assertEquals(LiveVoiceV2SessionState.IDLE, first.holder.state.value.sessionState)
        assertTrue("${labels()}", labels().any { "go to the voice provider" in it })
        assertTrue(first.sockets.isEmpty())
        click("Not now")
        assertNull(store.call.value)
        assertTrue(privacy.accepted.isEmpty())

        val second = Call()
        entry(store, second, privacy = privacy).open()
        idle()
        click("Start call")
        assertEquals(LiveVoiceV2SessionState.LISTENING, second.holder.state.value.sessionState)
        assertEquals(setOf("env-1"), privacy.accepted)
        store.end()

        val third = Call()
        entry(store, third, privacy = privacy).open()
        idle()
        assertEquals("Asked once per computer", LiveVoiceV2SessionState.LISTENING, third.holder.state.value.sessionState)
    }

    @Test
    fun b02_theAnswerIsKeptPerComputerAndEveryScreenAsks() {
        val app = ApplicationProvider.getApplicationContext<GoatNativeApplication>()
        PreferencesLiveVoicePrivacyRecord(app).accept("env-1")
        assertTrue(PreferencesLiveVoicePrivacyRecord(app).isAccepted("env-1"))
        assertFalse(PreferencesLiveVoicePrivacyRecord(app).isAccepted("env-2"))
        val seen = mutableListOf<LiveVoiceCallEntry?>()
        val client = PreviewGoatCoreClient()
        render {
            seen += rememberThreadLiveVoiceEntry(client, "env-1", "thr-1", "Thread")
            seen += rememberThreadLiveVoiceEntry(client, "env-2", "thr-1", "Thread")
        }
        assertEquals(listOf(false, true), seen.takeLast(2).map { it?.needsPrivacyNotice() })
    }

    // B04: another conversation while the call runs.

    @Test
    fun b04_theCallMovesOnlyWhenAskedAndStaysMuted() {
        val store = store()
        val first = Call()
        val second = Call()
        entry(store, first).open()
        idle()
        render { LiveVoiceCallHost(store = store) }
        assertFalse("Move call here" in labels())
        first.controller.toggleMute()
        val other = entry(store, second, id = "thr_2", title = "Landing page")
        store.view(other)
        idle()
        assertTrue("${labels()}", "You are viewing Landing page." in labels())
        assertTrue("Looking at a thread moves nothing", first.holder.state.value.isActive)

        click("Move call here")
        assertFalse(first.holder.state.value.isActive)
        assertEquals("thread:thr_2", store.call.value?.target?.targetRef)
        assertEquals(LiveVoiceV2SessionState.LISTENING, second.holder.state.value.sessionState)
        assertTrue("A muted call stays muted", second.holder.state.value.isMuted)
        assertFalse("Move call here" in labels())
        store.leave(other)
        assertNull(store.viewed.value)
    }

    // More of V5 and V6.

    @Test
    fun v5_aCallDuringDictationSaysWhyItDidNotOpen() {
        val store = store()
        render { LiveVoiceCallHost(store = store) }
        LiveVoiceCallEntry(target("thr_1"), store, isDictating = { true }) { error("no second microphone") }.open()
        idle()
        assertTrue("Dictation is using the microphone. Finish it, then start the call." in labels())
        assertNull(store.call.value)
        idle(9_000)
        assertNull("It leaves by itself", store.notice.value)
    }

    @Test
    fun v5_blockedDictationNamesTheCallAndTheMessageGoesWithIt() {
        val live = Call()
        LiveVoiceCallStore.Default.open(target("thr_1")) { live.controller }
        live.controller.start()
        idle()
        val dictation = Dictation()
        render { GlobalVoiceInputControl(registry = dictation.registry) { Text("Threads") } }
        dictation.composer.start()
        dictation.registry.setOwnerFocused("bot:1", false)
        idle()
        val message = "A live call is using the microphone. End the call to dictate."
        assertTrue("${labels()}", labels().any { it.startsWith(message) })
        LiveVoiceCallStore.Default.end()
        idle()
        assertFalse("${labels()}", labels().any { it.startsWith(message) })
        dictation.composer.start()
        idle()
        assertEquals(VoicePhase.RECORDING, dictation.phase)
    }

    @Test
    fun v5_aWaitingCallDoesNotBlockDictationAndCannotStartDuringIt() {
        var dictating = false
        val call = Call()
        val store = store()
        LiveVoiceCallEntry(target("thr_1"), store, isDictating = { dictating }, privacy = Privacy()) { call.controller }.open()
        dictating = true
        store.startCall()
        idle()
        assertEquals("One microphone", LiveVoiceV2SessionState.IDLE, call.holder.state.value.sessionState)
        assertEquals(LiveVoiceNotice.DICTATION_HAS_MICROPHONE, store.notice.value)
        dictating = false
        store.startCall()
        idle()
        assertEquals(LiveVoiceV2SessionState.LISTENING, call.holder.state.value.sessionState)
    }

    @Test
    fun v6_theComputerIsNamedToo() {
        val store = store()
        entry(store, Call()).open()
        render { LiveVoiceCallHost(store = store) }
        assertTrue("${labels()}", "Studio" in labels())
        store.minimize()
        idle()
        assertTrue("${labels()}", "Studio" in labels())
        assertEquals("1:05", formatLiveVoiceElapsed(65_400))
        assertEquals("1:02:03", formatLiveVoiceElapsed(3_723_000))
    }

    // More of B13.

    @Test
    fun b13_callAgainStartsTheSameConversationAndCloseForgetsTheWords() {
        val store = store()
        val calls = mutableListOf<Call>()
        LiveVoiceCallEntry(target("thr_1"), store) { Call().also(calls::add).controller }.open()
        idle()
        render { LiveVoiceCallHost(store = store) }
        click("End")
        assertTrue("Nothing was said in this call." in labels())
        click("Call again")
        assertEquals(2, calls.size)
        assertEquals(LiveVoiceV2SessionState.LISTENING, calls.last().holder.state.value.sessionState)
        assertNull(store.ended.value)
        click("End")
        click("Close")
        assertNull(store.ended.value)
        assertFalse("Call again" in labels())
    }

    @Test
    fun b13_aCallThatEndedInTheBackgroundLeavesItsSummaryAndTheFoldedPillLeavesNone() {
        val store = store()
        val call = runningCall(store)
        call.emit(1, caption(0, "Ship it"))
        store.minimize()
        lifecycle.registry.currentState = Lifecycle.State.CREATED
        call.emit(2, JSONObject().put("kind", "closed").put("code", "user_end").put("recoverable", false))
        assertNull(store.call.value)
        assertEquals("Ship it", store.ended.value?.snapshot?.captions?.single()?.text)

        store.closeSummary()
        lifecycle.registry.currentState = Lifecycle.State.RESUMED
        runningCall(store)
        store.minimize()
        render { LiveVoiceCallHost(store = store) }
        click("End call")
        assertNull("The person is busy with another screen", store.ended.value)
    }

    @Test
    fun everyLanguageHasEveryNewString() {
        val res = listOf("src/main/res", "app/src/main/res").map(::File).first(File::isDirectory)
        fun names(folder: String) = Regex("""<string name="([^"]+)">(.*)</string>""")
            .findAll(File(res, "$folder/strings_beta22_voice.xml").readText())
            .associate { it.groupValues[1] to Regex("%\\d\\\$s").findAll(it.groupValues[2]).count() }
        val english = names("values")
        assertTrue(english.size > 20)
        listOf("de", "es", "fr", "ja", "ko", "pt-rBR", "ru", "zh").forEach { assertEquals(it, english, names("values-$it")) }
    }

    // Harness.

    private val lifecycle = object : LifecycleOwner {
        val registry = LifecycleRegistry(this)
        override val lifecycle: Lifecycle get() = registry
    }

    private fun store(): LiveVoiceCallStore {
        lifecycle.registry.currentState = Lifecycle.State.RESUMED
        return LiveVoiceCallStore(appLifecycle = { lifecycle.registry }).also { cleanups.addLast(it::end) }
    }

    private fun target(id: String) = LiveVoiceCallTarget("env-1", "thread:$id", "Release notes")

    private fun runningCall(store: LiveVoiceCallStore): Call = Call(store).apply {
        controller.start()
        idle()
        assertEquals(LiveVoiceV2SessionState.LISTENING, holder.state.value.sessionState)
    }

    private fun caption(index: Int, text: String): JSONObject = JSONObject()
        .put("kind", "caption").put("turnId", "t$index").put("segmentId", "s$index").put("utteranceId", "u$index")
        .put("role", "user").put("op", "final").put("rev", 1).put("text", text)

    private fun work(
        state: String,
        title: String,
        summary: String? = null,
        jobId: String = "job-1",
        links: List<Pair<String, String>> = emptyList(),
    ): JSONObject = JSONObject()
        .put("kind", "work").put("jobId", jobId).put("revision", 1).put("state", state)
        .put("targetRef", "thread:thr_1").put("title", title).put("actions", JSONArray())
        .put("links", JSONArray().apply { links.forEach { (kind, ref) -> put(JSONObject().put("kind", kind).put("targetRef", ref).put("label", "L")) } })
        .apply { summary?.let { put("summary", it) } }

    /** Short steps let each frame ask for the next one. */
    private fun idle(ms: Long = 250) {
        val step = if (ms > 1_000) 250L else 16L
        repeat((ms / step).toInt() + 1) {
            Snapshot.sendApplyNotifications()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(step))
            frameNanos += step * 1_000_000L
            frames.sendFrame(frameNanos)
            shadowOf(Looper.getMainLooper()).idle()
        }
    }

    private inner class Call(store: LiveVoiceCallStore? = null, micAllowed: Boolean = true, canType: Boolean = true) {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
        val sockets = mutableListOf<Socket>()
        val audio = Audio(micAllowed)
        private val wire = LiveVoiceV2WireClient(Http(canType), object : LiveVoiceWebSocketTransport {
            override suspend fun connect(path: String): LiveVoiceWebSocketConnection = Socket().also { sockets += it }
        })
        private val byok = LiveVoiceV2ByokStore(MemorySecretStore())
        val holder = LiveVoiceV2StateHolder(wireClient = wire, byokStore = byok, audioBridge = audio, scope = scope, baseReconnectDelayMs = 200L)
        val controller = HostBackedLiveVoiceSessionController("thread:thr_1", wire, byok, scope, holder)
        val socket get() = sockets.last()

        init {
            store?.open(target("thr_1")) { controller }
            cleanups.addLast {
                holder.dispose()
                scope.cancel()
            }
        }

        fun emit(seq: Int, payload: JSONObject) {
            val n = sockets.size
            val frame = JSONObject().put("v", 2).put("sessionId", "sess_$n").put("epoch", "ep_$n")
                .put("seq", seq).put("scopeRevision", 1).put("payload", payload)
            assertTrue(socket.frames.tryEmit(LiveVoiceWsFrame.Text(frame.toString())))
            idle()
        }

        fun typed(): List<String> = socket.sent.map(::JSONObject)
            .filter { it.getString("kind") == "typed_input" }.map { it.getJSONObject("args").getString("text") }
    }

    private class Socket : LiveVoiceWebSocketConnection {
        val frames = MutableSharedFlow<LiveVoiceWsFrame>(extraBufferCapacity = 32)
        val sent = mutableListOf<String>()
        var accepts = true
        override val incomingFrames: Flow<LiveVoiceWsFrame> = frames
        override suspend fun sendText(payload: String): Boolean {
            if (accepts) sent += payload
            return accepts
        }
        override suspend fun sendAudio(pcm16Bytes: ByteArray): Boolean = true
        override suspend fun close(code: Int, reason: String) = Unit
    }

    private class Audio(private val micAllowed: Boolean) : LiveVoiceAudioBridge {
        val mutes = mutableListOf<Boolean>()
        val speaker = mutableListOf<Boolean>()
        var cuts = 0
        var route: LiveVoiceAudioRouteListener? = null
        override fun setRouteListener(listener: LiveVoiceAudioRouteListener) {
            route = listener
        }
        override fun setSpeakerOn(on: Boolean) {
            speaker += on
        }
        override suspend fun requestCapturePermission(): Boolean = micAllowed
        override fun startCapture(sampleRateHz: Int, onPcmChunk: (ByteArray, Float) -> Unit): Boolean = true
        override fun setCaptureMuted(muted: Boolean) {
            mutes += muted
        }
        override fun stopCapture() = Unit
        override fun playAudioChunk(pcm16Bytes: ByteArray) = Unit
        override fun cutPlayback() {
            cuts++
        }
        override fun releaseAll() = Unit
    }

    private class Http(canType: Boolean) : LiveVoiceHttpTransport {
        private var sessions = 0
        private val features =
            """"canType":$canType,"canSaveSummary":false,"workScopes":["thread"],"playbackFeedback":true,"observations":[]"""

        override suspend fun request(method: String, path: String, contentType: String?, body: ByteArray?): LiveVoiceHttpResponse {
            val reply = if (path.endsWith("/capabilities")) {
                """{$features,"transports":["gemini_pcm"],"providers":["gemini"]}"""
            } else {
                sessions++
                """{"sessionId":"sess_$sessions","epoch":"ep_$sessions","scopeRevision":1,"acceptedFeatures":{$features},
                   "media":{"kind":"gemini_pcm","format":"pcm16","sampleRateHz":24000},"expiresAt":1900000000000}"""
            }
            return LiveVoiceHttpResponse(200, reply.toByteArray())
        }
    }

    private class MemorySecretStore : SecureSecretStore {
        private val map = mutableMapOf<String, String>()
        override fun contains(key: String): Boolean = key in map
        override fun getString(key: String): String? = map[key]
        override fun putString(key: String, value: String): Boolean {
            map[key] = value
            return true
        }
        override fun remove(key: String): Boolean = map.remove(key) != null
    }

    private inner class Dictation {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
        val registry = GlobalVoiceInputRegistry(teardownScope = scope)
        val draft = Draft("bot:1")
        val composer = VoiceComposerController(
            ownerKey = "bot:1", draft = draft, transcriber = Transcriber(), locale = "en", registry = registry,
            clock = VoiceRecordingClock(scope),
        )
        val phase get() = registry.snapshot.value.state.phase

        init {
            composer.attach()
            cleanups.addLast {
                registry.dispose()
                scope.cancel()
            }
        }
    }

    private class Draft(private val owner: String) : VoiceDraftBinding {
        var text = "Hello"
        override fun capture() = VoiceDraftSnapshot(owner, text, text.length, text.length, revision = 0L)
        override fun commit(text: String, caret: Int) {
            this.text = text
        }
    }

    private class Transcriber : VoiceTranscriber {
        override suspend fun requestPermission() = VoicePermission(granted = true, canAskAgain = true)
        override suspend fun prepare(locale: String) = Unit
        override suspend fun record(forDurationSeconds: Int) = Unit
        override suspend fun stop(): String = "rec://1"
        override suspend fun transcribe(uri: String, locale: String): String = "done"
        override fun release(uri: String?) = Unit
    }

    private inner class Screen(val controller: ActivityController<ComponentActivity>) {
        val root: View get() = controller.get().window.decorView

        /** What Android tells the activity once a sheet or dialog takes the focus. Robolectric does not send it. */
        fun loseFocus() {
            idle()
            controller.windowFocusChanged(false)
            idle()
        }

        fun gainFocus() {
            controller.windowFocusChanged(true)
            idle()
        }
    }

    private fun View.loseWindowFocus() {
        viewTreeObserver.javaClass.getDeclaredMethod("dispatchOnWindowFocusChange", Boolean::class.javaPrimitiveType)
            .apply { isAccessible = true }.invoke(viewTreeObserver, false)
        idle()
    }

    private fun render(content: @Composable () -> Unit): Screen {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        cleanups.addLast { controller.pause().stop().destroy() }
        controller.get().window.decorView.compositionContext = recomposer
        controller.get().setContent { GoatNativeTheme(darkTheme = true) { Box(Modifier.fillMaxSize()) { content() } } }
        idle()
        return Screen(controller)
    }

    private fun composeRoots(view: View): List<RootForTest> = when (view) {
        is RootForTest -> listOf(view)
        is ViewGroup -> (0 until view.childCount).flatMap { composeRoots(view.getChildAt(it)) }
        else -> emptyList()
    }

    private fun nodes(window: View): List<SemanticsNode> = composeRoots(window).flatMap { root ->
        repeat(3) {
            root.measureAndLayoutForTest()
            idle(16)
        }
        fun walk(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::walk)
        walk(root.semanticsOwner.rootSemanticsNode)
    }

    private fun SemanticsNode.names(): List<String> = config.getOrNull(SemanticsProperties.Text)?.map { it.text }.orEmpty() +
        config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

    private fun windows(): List<View> = WindowInspector.getGlobalWindowViews()

    private fun labels(): List<String> = windows().flatMap(::nodes).flatMap { it.names() }

    private fun windowOf(label: String): View {
        // A layout pass of the activity can add the pill's window.
        windows().forEach(::nodes)
        return windowShowing(label)
    }

    private fun windowShowing(label: String): View =
        checkNotNull(windows().lastOrNull { window -> nodes(window).any { label in it.names() } }) { "$label is on no window: ${labels()}" }

    /** Android draws windows of one kind in the order they were added. */
    private fun assertAbove(upper: String, lower: String) {
        val (above, below) = windowOf(upper) to windowOf(lower)
        val top = windows().indexOf(above)
        val bottom = windows().indexOf(below)
        assertTrue("$upper (window $top) must sit above $lower (window $bottom)", top > bottom)
    }

    private fun click(label: String) {
        val node = windows().asReversed().flatMap(::nodes)
            .firstOrNull { label in it.names() && it.config.getOrNull(SemanticsActions.OnClick) != null }
        checkNotNull(node) { "No button $label in ${labels()}" }
        assertNull("$label is disabled", node.config.getOrNull(SemanticsProperties.Disabled))
        node.config[SemanticsActions.OnClick].action?.invoke()
        idle()
    }

    private fun field(): SemanticsNode =
        windows().flatMap(::nodes).first { it.config.getOrNull(SemanticsActions.SetText) != null }

    private fun fieldText(): String = field().config.getOrNull(SemanticsProperties.EditableText)?.text.orEmpty()

    private fun type(text: String) {
        field().config[SemanticsActions.SetText].action?.invoke(AnnotatedString(text))
        idle()
    }
}
