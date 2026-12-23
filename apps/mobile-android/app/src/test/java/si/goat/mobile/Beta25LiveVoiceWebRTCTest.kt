package si.goat.mobile

import android.Manifest
import android.appwidget.AppWidgetManager
import android.content.ComponentName
import android.content.pm.PackageManager
import android.media.AudioRecord
import android.os.Handler
import android.os.Looper
import android.speech.tts.TextToSpeech
import android.view.View
import android.view.ViewGroup
import android.webkit.WebView
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.runtime.BroadcastFrameClock
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Recomposer
import androidx.compose.runtime.snapshots.Snapshot
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.compositionContext
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import java.time.Duration
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CopyOnWriteArraySet
import kotlin.math.PI
import kotlin.math.sin
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.android.asCoroutineDispatcher
import kotlinx.coroutines.cancel
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowAudioRecord
import org.robolectric.shadows.ShadowTextToSpeech
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.voice.AndroidPcmVoiceCaptureBackend
import si.goat.mobile.features.voice.GlobalVoiceInputControl
import si.goat.mobile.features.voice.GlobalVoiceInputRegistry
import si.goat.mobile.features.voice.HostVoiceWavTranscriber
import si.goat.mobile.features.voice.LocalGlobalVoiceInputRegistry
import si.goat.mobile.features.voice.VoiceComposerController
import si.goat.mobile.features.voice.VoiceDraftBinding
import si.goat.mobile.features.voice.VoiceDraftSnapshot
import si.goat.mobile.features.voice.VoicePhase
import si.goat.mobile.features.voice.VoiceRecordingClock
import si.goat.mobile.features.voice.live.LiveVoiceCallEntry
import si.goat.mobile.features.voice.live.LiveVoiceCallHost
import si.goat.mobile.features.voice.live.LiveVoiceCallStore
import si.goat.mobile.features.voice.live.LiveVoiceHttpResponse
import si.goat.mobile.features.voice.live.LiveVoiceHttpTransport
import si.goat.mobile.features.voice.live.LiveVoiceHttpTransportRegistry
import si.goat.mobile.features.voice.live.LiveVoiceV2SessionState
import si.goat.mobile.features.voice.live.LiveVoiceWebSocketConnection
import si.goat.mobile.features.voice.live.LiveVoiceWsFrame
import si.goat.mobile.features.voice.live.LiveVoiceWsTransportRegistry
import si.goat.mobile.features.voice.live.PreferencesLiveVoicePrivacyRecord
import si.goat.mobile.features.voice.live.VoiceWsAuth
import si.goat.mobile.features.voice.live.VoiceWsTransport
import si.goat.mobile.features.voice.live.rememberThreadLiveVoiceEntry
import si.goat.mobile.preview.PreviewGoatCoreClient

/**
 * Beta .25 lane X1, through what the app ships: a thread's live voice button, the call host, the real audio engine, the hidden
 * WebView and the dictation recorder. Only the computer is a fake. Every name used here is older than the lane, so the same file
 * compiles against the code before it and shows what was broken.
 */
@OptIn(ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xxhdpi")
class Beta25LiveVoiceWebRTCTest {
    private val cleanups = ArrayDeque<() -> Unit>()
    private val frames = BroadcastFrameClock()
    private var frameNanos = 0L
    private lateinit var recomposer: Recomposer

    /** The recorders that were read from. Robolectric asks for the source again on every read. */
    private val recorders = CopyOnWriteArraySet<AudioRecord>()

    @Before
    fun setUp() {
        val ui = Handler(Looper.getMainLooper()).asCoroutineDispatcher() + frames
        recomposer = Recomposer(ui)
        val job = CoroutineScope(ui).launch(start = CoroutineStart.UNDISPATCHED) { recomposer.runRecomposeAndApplyChanges() }
        cleanups.addLast {
            recomposer.cancel()
            job.cancel()
        }
        shadowOf(RuntimeEnvironment.getApplication()).grantPermissions(Manifest.permission.RECORD_AUDIO)
        PreferencesLiveVoicePrivacyRecord(RuntimeEnvironment.getApplication()).accept(ENV)
        ShadowTextToSpeech.reset()
        ShadowAudioRecord.setSourceProvider {
            recorders += it
            Tone()
        }
    }

    @After
    fun tearDown() {
        LiveVoiceCallStore.Default.end()
        while (cleanups.isNotEmpty()) cleanups.removeLast().invoke()
        ShadowAudioRecord.clearSource()
        idle()
    }

    // ---- BO-06: calls over WebRTC ----

    @Test
    fun bo06_aChatGptCallRunsInTheHiddenWebView() {
        val app = App("codex_webrtc")
        app.tapLiveVoice()
        until("the page is there") { app.page() != null }
        assertEquals("No session before the phone has an offer", 0, app.computer.starts.size)

        app.says("offer", "v=0 phone")
        until("the session starts") { app.computer.sockets.size == 1 }
        val media = app.computer.starts.single().getJSONObject("media")
        assertEquals("codex_webrtc", media.getString("kind"))
        assertEquals("v=0 phone", media.getString("offer"))
        assertEquals("thread:$THREAD", app.computer.starts.single().getString("targetRef"))
        until("the answer reaches the page") { app.lastCommand().optString("answer") == "v=0 computer 1" }
        assertFalse(app.lastCommand().getBoolean("mute"))
        assertEquals("Its sound still has to find its way", LiveVoiceV2SessionState.CONNECTING, app.state())

        app.says("connected", true)
        until("the call runs") { app.state() == LiveVoiceV2SessionState.LISTENING }
        assertEquals("The WebView has the microphone alone", 0, recorders.size)

        app.computer.caption(1, "user", "Ship it")
        until("captions come from the computer") { app.captions() == listOf("Ship it") }

        app.call().controller.toggleMute()
        until("mute reaches the page") { app.lastCommand().optBoolean("mute") }

        val page = checkNotNull(app.page())
        app.store.end()
        until("the page is gone") { app.page() == null }
        assertTrue(shadowOf(page).wasDestroyCalled())
        assertNull("The page can no longer reach the app", shadowOf(page).getJavascriptInterface(BRIDGE))
    }

    @Test
    fun bo06_anOpenAiCallTellsTheComputerWhatWasSaid() {
        val app = App("openai_webrtc")
        app.connectWebRtc()
        app.says("channel", true)
        until("the page gets the session's tools") { "session.update" in app.lastCommand().optString("provider") }

        app.says("provider", """{"type":"conversation.item.input_audio_transcription.completed","item_id":"item-1","transcript":"Ship it"}""")
        app.says("provider", """{"type":"response.output_audio_transcript.done","item_id":"item-2","response_id":"resp-1","transcript":"Done"}""")
        until("both reach the computer") { app.computer.sent("provider_event").size == 2 }
        val (user, assistant) = app.computer.sent("provider_event")
        assertEquals(listOf("final", "item-1", "user", "Ship it"), listOf("type", "itemId", "role", "text").map(user::getString))
        assertEquals(listOf("final", "item-2", "assistant", "Done"), listOf("type", "itemId", "role", "text").map(assistant::getString))
        assertEquals("resp-1", assistant.getString("responseId"))
    }

    @Test
    fun bo06_everyReconnectMakesANewOffer() {
        val app = App("codex_webrtc")
        app.connectWebRtc()
        val first = checkNotNull(app.page())
        app.computer.sockets.last().drop()
        until("another page opens") { app.page().let { it != null && it !== first } }
        assertTrue(shadowOf(first).wasDestroyCalled())
        app.says("offer", "v=0 phone again")
        until("a second session starts") { app.computer.sockets.size == 2 }
        assertEquals("v=0 phone again", app.computer.starts.last().getJSONObject("media").getString("offer"))
        app.says("connected", true)
        until("the call goes on") { app.state() == LiveVoiceV2SessionState.LISTENING }
    }

    // ---- D2-NEW-05: which voice service a call uses ----

    @Test
    fun d2new05_withoutAChoiceACallUsesTheVoiceServiceTheComputerOffers() {
        for (offered in listOf("gemini_pcm", "xai_pcm")) {
            val app = App("local_stt", offered)
            app.tapLiveVoice()
            until("a session starts with $offered") { app.computer.starts.isNotEmpty() }
            assertEquals(offered, app.computer.starts.single().getJSONObject("media").getString("kind"))
            app.store.end()
        }
    }

    // ---- D2-NEW-06: a call over local speech answers ----

    @Test
    fun d2new06_whatIsSaidGoesToTheThreadAndTheReplyIsReadAloud() {
        val app = App("local_stt")
        app.tapLiveVoice()
        until("the call runs") { app.state() == LiveVoiceV2SessionState.LISTENING }
        val states = mutableListOf<LiveVoiceV2SessionState>()
        val watcher = CoroutineScope(Dispatchers.Main.immediate)
        cleanups.addLast(watcher::cancel)
        watcher.launch { app.call().controller.snapshot.collect { states += it.sessionState } }
        app.computer.caption(1, "user", "How is the build?", op = "replace")
        idle(200)
        assertEquals("Words that still change are not sent", emptyList<String>(), app.client.sent)

        app.computer.caption(2, "user", "How is the build?")
        until("it is sent") { app.client.sent.isNotEmpty() }
        until("the call thinks") { app.state() == LiveVoiceV2SessionState.THINKING }
        app.client.reply("How is the build?", "The build is **green**.")
        until("it is read aloud") { spoken() == "The build is green." }
        assertEquals(listOf("How is the build?", "The build is **green**."), app.captions())

        // The recogniser repeats a finished sentence with every snapshot.
        app.computer.caption(3, "user", "How is the build?")
        until("the call listens again") { app.state() == LiveVoiceV2SessionState.LISTENING }
        idle(200)
        assertTrue("$states", LiveVoiceV2SessionState.SPEAKING in states)
        assertEquals(listOf("How is the build?"), app.client.sent)
    }

    // ---- D2-NEW-08: the screen stays on ----

    @Test
    fun d2new08_theScreenStaysOnDuringACallAndNoLonger() {
        val app = App("gemini_pcm")
        assertFalse(app.keepsScreenOn())
        app.tapLiveVoice()
        until("the call runs") { app.state() == LiveVoiceV2SessionState.LISTENING }
        until("the screen stays on") { app.keepsScreenOn() }
        app.store.end()
        until("the screen may turn off again") { !app.keepsScreenOn() }
    }

    @Test
    fun d2new08_theScreenStaysOnWhileDictating() {
        val dictation = Dictation()
        val root = render { CompositionLocalProvider(LocalGlobalVoiceInputRegistry provides dictation.registry) { GlobalVoiceInputControl(registry = dictation.registry) {} } }
        assertFalse(keepsScreenOn(root))
        dictation.composer.start()
        until("it records") { dictation.phase == VoicePhase.RECORDING }
        until("the screen stays on") { keepsScreenOn(root) }
        dictation.registry.dispose()
        until("the screen may turn off again") { !keepsScreenOn(root) }
    }

    // ---- D2-NEW-09: the lock screen does not hang up ----

    @Test
    fun d2new09_aCallOutlivesTheLockScreenWithItsMicrophoneOff() {
        val app = App("codex_webrtc")
        app.connectWebRtc()
        app.leave()
        idle(200)
        assertNotNull("The call is still there", app.store.call.value)
        assertEquals(LiveVoiceV2SessionState.LISTENING, app.state())
        assertTrue(app.lastCommand().getBoolean("mute"))
        assertFalse("The mute button stays the person's own", app.call().controller.snapshot.value.isMuted)

        app.comeBack()
        until("it hears again") { !app.lastCommand().getBoolean("mute") }
        assertEquals(1, app.computer.sockets.size)
    }

    @Test
    fun d2new09_aCallWhoseLineDroppedInTheBackgroundReturnsWithTheApp() {
        val app = App("gemini_pcm")
        app.tapLiveVoice()
        until("the call runs") { app.state() == LiveVoiceV2SessionState.LISTENING }
        app.computer.caption(1, "user", "Ship it")
        until("the words show") { app.captions() == listOf("Ship it") }
        app.leave()
        app.computer.sockets.last().drop()
        until("it waits") { app.store.call.value != null && app.state() == LiveVoiceV2SessionState.RECONNECTING }
        idle(3_000)
        assertEquals("Nothing is tried while Android gives no microphone", 1, app.computer.sockets.size)

        app.comeBack()
        until("the call is back") { app.state() == LiveVoiceV2SessionState.LISTENING && app.computer.sockets.size == 2 }
        assertEquals("What was said stays", listOf("Ship it"), app.captions())
    }

    // ---- AS-06: the dictation meter ----

    @Test
    fun as06_theDictationMeterFollowsTheMicrophone() {
        val dictation = Dictation()
        dictation.composer.start()
        until("it records") { dictation.phase == VoicePhase.RECORDING }
        until("the waveform moves, level ${dictation.level}") { dictation.level > 0.2 }
        dictation.registry.dispose()
    }

    // ---- AP-14: the widget picker ----

    @Test
    fun ap14_theAgentActivityWidgetDescribesItself() {
        val app = RuntimeEnvironment.getApplication()
        fun provider(receiver: String): Int = app.packageManager
            .getReceiverInfo(ComponentName(app, "si.goat.mobile.$receiver"), PackageManager.GET_META_DATA)
            .metaData.getInt(AppWidgetManager.META_DATA_APPWIDGET_PROVIDER)
        val activity = provider("features.usage.widget.AgentActivityWidgetProvider")
        val usage = provider("features.usage.widget.SubscriptionUsageWidgetProvider")
        assertNotEquals("Both widgets looked the same in the picker", usage, activity)
        assertEquals("agent_activity_widget_info", app.resources.getResourceEntryName(activity))
        assertTrue(attribute(activity, "description").let { it != 0 && it != attribute(usage, "description") })
        assertNotNull(app.getDrawable(attribute(activity, "previewImage")))
        assertEquals("layout", app.resources.getResourceTypeName(attribute(activity, "previewLayout")))
    }

    private fun attribute(xml: Int, name: String): Int {
        val parser = RuntimeEnvironment.getApplication().resources.getXml(xml)
        while (parser.next() != org.xmlpull.v1.XmlPullParser.START_TAG) Unit
        return parser.getAttributeResourceValue("http://schemas.android.com/apk/res/android", name, 0)
    }

    // ---- the app ----

    private inner class App(vararg offered: String) {
        val client = Client()
        val computer = Computer(offered.toList())
        private val lifecycle = object : LifecycleOwner {
            val registry = LifecycleRegistry(this)
            override val lifecycle: Lifecycle get() = registry
        }
        val store: LiveVoiceCallStore
        private var entry: LiveVoiceCallEntry? = null
        private val root: View

        init {
            lifecycle.registry.currentState = Lifecycle.State.RESUMED
            store = LiveVoiceCallStore.Default
            val http = LiveVoiceHttpTransportRegistry.registerProvider { _, _ -> computer }
            val sockets = LiveVoiceWsTransportRegistry.registerProvider { _, _ -> computer }
            cleanups.addLast {
                store.end()
                untilRecordersAreReleased()
                http.close()
                sockets.close()
            }
            root = render {
                entry = rememberThreadLiveVoiceEntry(client, ENV, THREAD, "Release notes")
                LiveVoiceCallHost(store = store)
            }
        }

        fun tapLiveVoice() {
            checkNotNull(entry).open()
            idle()
        }

        fun connectWebRtc() {
            tapLiveVoice()
            until("the page is there") { page() != null }
            says("offer", "v=0 phone")
            until("the answer arrives") { lastCommand().has("answer") }
            says("connected", true)
            until("the call runs") { state() == LiveVoiceV2SessionState.LISTENING }
        }

        fun call() = checkNotNull(store.call.value) { "The call is gone" }
        fun state(): LiveVoiceV2SessionState? = store.call.value?.controller?.snapshot?.value?.sessionState
        fun captions(): List<String> = call().controller.snapshot.value.captions.map { it.text }
        fun keepsScreenOn(): Boolean = keepsScreenOn(root)

        /** The hidden page of the call, where Android really shows it. */
        fun page(): WebView? = views(root).filterIsInstance<WebView>().firstOrNull()

        fun says(name: String, value: Any) {
            val page = checkNotNull(page()) { "There is no page" }
            val bridge = checkNotNull(shadowOf(page).getJavascriptInterface(BRIDGE))
            val post = bridge.javaClass.getDeclaredMethod("postMessage", String::class.java).apply { isAccessible = true }
            post.invoke(bridge, JSONObject().put(name, value).toString())
            idle()
        }

        /** What the app told the page last, as the page's script reads it. */
        fun lastCommand(): JSONObject {
            val script = page()?.let { shadowOf(it).lastEvaluatedJavascript } ?: return JSONObject()
            val quoted = script.removePrefix("goatLiveCommand(").removeSuffix(")")
            return JSONObject(JSONArray("[$quoted]").getString(0))
        }

        /** The person locks the phone. */
        fun leave() {
            store.onStop(lifecycle)
            idle()
        }

        fun comeBack() {
            store.onStart(lifecycle)
            idle()
        }
    }

    /** The computer's speech routes. */
    private class Computer(private val transports: List<String>) : LiveVoiceHttpTransport, VoiceWsTransport {
        val starts = CopyOnWriteArrayList<JSONObject>()
        val sockets = CopyOnWriteArrayList<Line>()
        private val features = JSONObject().put("canType", true).put("canSaveSummary", false).put("workScopes", JSONArray().put("thread"))
            .put("playbackFeedback", true).put("observations", JSONArray())

        override suspend fun request(method: String, path: String, contentType: String?, body: ByteArray?): LiveVoiceHttpResponse {
            if (path.endsWith("/capabilities")) {
                val answer = JSONObject(features.toString()).put("transports", JSONArray(transports)).put("providers", JSONArray())
                return LiveVoiceHttpResponse(200, answer.toString().toByteArray())
            }
            if (method != "POST" || !path.endsWith("/sessions")) return LiveVoiceHttpResponse(404, "{}".toByteArray())
            val start = JSONObject(body!!.toString(Charsets.UTF_8))
            starts += start
            val n = starts.size
            val kind = start.getJSONObject("media").getString("kind")
            val media = JSONObject().put("kind", kind)
            if (kind.endsWith("webrtc")) media.put("answer", "v=0 computer $n") else media.put("format", "pcm16").put("sampleRateHz", 24_000)
            val started = JSONObject().put("sessionId", "sess_$n").put("epoch", "ep_$n").put("scopeRevision", 1)
                .put("acceptedFeatures", features).put("media", media).put("expiresAt", 1_900_000_000_000L)
            return LiveVoiceHttpResponse(200, started.toString().toByteArray())
        }

        override suspend fun connect(path: String, authOverride: VoiceWsAuth?): LiveVoiceWebSocketConnection = Line().also { sockets += it }

        fun caption(seq: Int, role: String, text: String, op: String = "final", rev: Int = seq) {
            val n = sockets.size
            val payload = JSONObject().put("kind", "caption").put("turnId", "t1").put("segmentId", "s1").put("utteranceId", "u1")
                .put("role", role).put("op", op).put("rev", rev).put("text", text)
            val frame = JSONObject().put("v", 2).put("sessionId", "sess_$n").put("epoch", "ep_$n").put("seq", seq)
                .put("scopeRevision", 1).put("payload", payload)
            sockets.last().incoming.trySend(LiveVoiceWsFrame.Text(frame.toString()))
        }

        /** The arguments of each control of one [kind] the phone sent. */
        fun sent(kind: String): List<JSONObject> =
            sockets.flatMap { it.sent }.map(::JSONObject).filter { it.getString("kind") == kind }.map { it.getJSONObject("args") }
    }

    private class Line : LiveVoiceWebSocketConnection {
        val incoming = Channel<LiveVoiceWsFrame>(Channel.UNLIMITED)
        val sent = CopyOnWriteArrayList<String>()
        override val incomingFrames: Flow<LiveVoiceWsFrame> = incoming.receiveAsFlow()
        override suspend fun sendText(payload: String): Boolean = sent.add(payload)
        override suspend fun sendAudio(pcm16Bytes: ByteArray): Boolean = true
        override suspend fun close(code: Int, reason: String) = Unit
        fun drop() {
            incoming.trySend(LiveVoiceWsFrame.Closed(1006, "gone"))
        }
    }

    private class Client(private val base: GoatCoreClient = PreviewGoatCoreClient()) : GoatCoreClient by base, LiveViewHostRpc {
        val sent = CopyOnWriteArrayList<String>()
        private val thread = MutableStateFlow<ThreadDetailSnapshot?>(
            ThreadDetailSnapshot(
                threadId = THREAD, title = "Release notes", environmentName = "Mac", modelLabel = "m", isStreaming = false,
                items = listOf(ThreadFeedItem("old", ThreadMessageKind.ASSISTANT, "GOAT", "An older reply", "now")),
            ),
        )

        override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = thread

        override suspend fun sendMessageWithOptions(
            threadId: String, text: String, selection: ComposerSelection, attachments: List<ComposerAttachment>,
        ): CoreActionResult {
            check(threadId == THREAD)
            sent += text
            return CoreActionResult.Accepted
        }

        override suspend fun performLiveViewRpc(
            environmentId: String?, method: String, params: JSONObject, clientRequestId: String?,
        ): CoreValueResult<String> = CoreValueResult.Failure("Not scripted: $method", isUnavailable = true)

        override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) = Unit

        override suspend fun performDeviceHttpPost(environmentId: String?, path: String, bodyJson: String): CoreValueResult<String> =
            CoreValueResult.Success("{}")

        fun reply(question: String, answer: String) {
            val before = checkNotNull(thread.value)
            thread.value = before.copy(
                items = listOf(
                    ThreadFeedItem("a1", ThreadMessageKind.ASSISTANT, "GOAT", answer, "now", runId = "run-1"),
                    ThreadFeedItem("u1", ThreadMessageKind.USER, "You", question, "now", runId = "run-1"),
                ) + before.items,
                runBoundaries = listOf(ThreadRunBoundary("run-1", 1L, 2L)),
            )
        }
    }

    private inner class Dictation {
        private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
        val registry = GlobalVoiceInputRegistry(teardownScope = scope)
        val composer = VoiceComposerController(
            ownerKey = "bot:1", draft = Draft,
            transcriber = HostVoiceWavTranscriber(Client(), AndroidPcmVoiceCaptureBackend(RuntimeEnvironment.getApplication()), { ENV }),
            locale = "en", registry = registry, clock = VoiceRecordingClock(scope),
        )
        val phase get() = registry.snapshot.value.state.phase
        val level get() = registry.snapshot.value.state.level

        init {
            composer.attach()
            cleanups.addLast {
                registry.dispose()
                untilRecordersAreReleased()
                scope.cancel()
            }
        }
    }

    private object Draft : VoiceDraftBinding {
        override fun capture() = VoiceDraftSnapshot("bot:1", "", 0, 0, revision = 0L)
        override fun commit(text: String, caret: Int) = Unit
    }

    /** Someone speaks into the microphone. */
    private class Tone : ShadowAudioRecord.AudioRecordSource {
        private var sample = 0
        override fun readInByteArray(audioData: ByteArray, offsetInBytes: Int, sizeInBytes: Int, isBlocking: Boolean): Int {
            // discipline-allow: test-fixed-sleep a real recorder blocks until its buffer is full, nothing is asserted after it
            Thread.sleep(5)
            for (i in 0 until sizeInBytes / 2) {
                val value = (12_000 * sin(2 * PI * 440 * sample++ / 16_000.0)).toInt()
                audioData[offsetInBytes + 2 * i] = value.toByte()
                audioData[offsetInBytes + 2 * i + 1] = (value shr 8).toByte()
            }
            return sizeInBytes
        }
    }

    private fun spoken(): String? = ShadowTextToSpeech.getLastTextToSpeechInstance()?.let { engine ->
        // Robolectric leaves it to the test to say that the engine started.
        shadowOf(engine).onInitListener?.onInit(TextToSpeech.SUCCESS)
        idle()
        shadowOf(engine).lastSpokenText
    }

    private fun keepsScreenOn(root: View): Boolean = views(root).any { it.keepScreenOn }

    private fun views(view: View): List<View> =
        listOf(view) + if (view is ViewGroup) (0 until view.childCount).flatMap { views(view.getChildAt(it)) } else emptyList()

    private fun render(content: @Composable () -> Unit): View {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        cleanups.addLast { controller.pause().stop().destroy() }
        val root = controller.get().window.decorView
        root.compositionContext = recomposer
        controller.get().setContent { GoatNativeTheme(darkTheme = true) { content() } }
        roots += root
        idle()
        return root
    }

    private val roots = mutableListOf<View>()

    private fun idle(ms: Long = 48) {
        val step = if (ms > 1_000) 250L else 16L
        repeat((ms / step).toInt() + 1) {
            Snapshot.sendApplyNotifications()
            shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(step))
            frameNanos += step * 1_000_000L
            frames.sendFrame(frameNanos)
            // Robolectric never draws, so a view inside Compose is only added by a layout pass made by hand.
            roots.flatMap(::views).filterIsInstance<RootForTest>().forEach { it.measureAndLayoutForTest() }
            shadowOf(Looper.getMainLooper()).idle()
        }
    }

    /** The audio engine and the recorder have threads of their own, so this waits for them, bounded. */
    private fun until(what: String, done: () -> Boolean) {
        val deadline = System.nanoTime() + 10_000_000_000L
        while (!done() && System.nanoTime() < deadline) {
            idle(16)
            Thread.yield()
        }
        assertTrue("Never happened: $what", done())
    }

    /** Recorders stop on threads of their own. One that still runs would read into the next test, so a test ends without any. */
    private fun untilRecordersAreReleased() =
        until("every recorder is released") { recorders.all { it.state == AudioRecord.STATE_UNINITIALIZED } }

    private companion object {
        const val ENV = "env-1"
        const val THREAD = "thr_1"
        const val BRIDGE = "GoatLiveMedia"
    }
}
