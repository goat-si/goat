package si.goat.mobile.features.voiceinput

import android.speech.tts.TextToSpeech
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowTextToSpeech
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.voice.live.AndroidLiveVoiceAudioEngine
import si.goat.mobile.features.voice.live.AndroidLiveVoiceSpeaker
import si.goat.mobile.features.voice.live.LiveMediaCommand
import si.goat.mobile.features.voice.live.LiveMediaEvent
import si.goat.mobile.features.voice.live.LiveVoiceAudioFocusController
import si.goat.mobile.features.voice.live.LiveVoiceCaptureHardware
import si.goat.mobile.features.voice.live.LiveVoiceConversation
import si.goat.mobile.features.voice.live.LiveVoiceHttpResponse
import si.goat.mobile.features.voice.live.LiveVoiceHttpTransport
import si.goat.mobile.features.voice.live.LiveVoicePermissionChecker
import si.goat.mobile.features.voice.live.LiveVoiceSpeaker
import si.goat.mobile.features.voice.live.LiveVoiceV2ByokStore
import si.goat.mobile.features.voice.live.LiveVoiceV2SessionState
import si.goat.mobile.features.voice.live.LiveVoiceV2StateHolder
import si.goat.mobile.features.voice.live.LiveVoiceV2WireClient
import si.goat.mobile.features.voice.live.LiveVoiceWebRtcPeer
import si.goat.mobile.features.voice.live.LiveVoiceWebSocketConnection
import si.goat.mobile.features.voice.live.LiveVoiceWebSocketTransport
import si.goat.mobile.features.voice.live.LiveVoiceWsFrame
import si.goat.mobile.features.voice.live.liveMediaHtml

/** Beta .33 lane L1: a call's microphone opens again after everything that closes it, unless the person closed it. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class LiveVoiceV2MuteTest {

    // ---- another app takes the audio ----

    @Test
    fun theMicrophoneOpensAgainWhenThePersonComesBackFromTheAppThatTookTheAudio() = call("codex_webrtc") {
        connect()
        holder.onBackgrounded()
        phone.lose(true)
        settle()
        assertTrue(isMuted)
        assertEquals("Nobody is back yet", 1, phone.requests)

        holder.onForegrounded()
        settle()
        assertEquals(2, phone.requests)
        assertFalse("The person never muted this call", isMuted)
        assertEquals(LiveMediaCommand(mute = false, speaker = true, cut = false), peers.single().commands.last())
    }

    @Test
    fun aCallThePersonMutedStaysMutedAfterAnotherAppHadTheAudio() = call("codex_webrtc") {
        connect()
        holder.setMuted(true)
        holder.onBackgrounded()
        phone.lose(true)
        settle()
        holder.onForegrounded()
        settle()
        assertTrue(isMuted)
        assertEquals("Only the replies come back", LiveMediaCommand(mute = true, speaker = true, cut = false), peers.single().commands.last())
    }

    @Test
    fun aReconnectThatGetsTheAudioBackAlsoGetsTheMicrophoneBack() = call("codex_webrtc") {
        connect()
        phone.lose(true)
        settle()
        assertTrue(isMuted)
        peers.last().emit(LiveMediaEvent.Failed())
        test.advanceTimeBy(1_000)
        settle()
        assertEquals(2, peers.size)
        connect()
        assertFalse(isMuted)
    }

    @Test
    fun anAudioThatIsStillTakenKeepsTheCallMutedAndTheNextTapAsksAgain() = call("codex_webrtc") {
        connect()
        phone.lose(true)
        settle()
        phone.grants = false
        holder.toggleMute()
        settle()
        assertTrue("A phone call has the microphone", isMuted)
        phone.grants = true
        holder.toggleMute()
        settle()
        assertFalse(isMuted)
    }

    /** The call lost its line meanwhile, so there was no recorder to ask with when the person came back. */
    @Test
    fun aSocketCallThatReconnectsWithoutTheAudioSaysThatItIsMuted() = call("gemini_pcm") {
        holder.onBackgrounded()
        phone.lose(true)
        settle()
        drop()
        phone.grants = false
        holder.onForegrounded()
        test.advanceTimeBy(1_000)
        until("The call is back and says that nothing is heard") { sessions == 2 && state == LiveVoiceV2SessionState.LISTENING && isMuted }
    }

    @Test
    fun aSocketCallGetsItsMicrophoneBackToo() = call("gemini_pcm") {
        phone.lose(true)
        settle()
        assertTrue(isMuted)
        holder.onBackgrounded()
        holder.onForegrounded()
        until("The microphone is back") { phone.requests == 2 && !isMuted }
    }

    // ---- the microphone stops ----

    /** What the page does with it was checked in Chromium (devlog 2026-12-25-android-b33-l1). This keeps the steps in the script. */
    @Test
    fun unmuteInThePageReplacesAMicrophoneThatEnded() {
        val page = liveMediaHtml(readsProvider = false)
        assertTrue(page.contains("if (wasMuted && !muted) wake();"))
        assertTrue(page.contains("await sender.replaceTrack(track);"))
        assertFalse("A muted call must not end with its microphone", page.contains("t.onended = () => failed()"))
    }


    @Test
    fun aRecorderThatStoppedIsShownAsMutedAndUnmuteStartsANewOne() = call("gemini_pcm") {
        until("The call records") { phone.recorders.size == 1 && state == LiveVoiceV2SessionState.LISTENING }
        phone.recorders.last().dies()
        until("Nothing is heard, so the call must not say that it listens") { isMuted }
        holder.toggleMute()
        until("A new recorder runs") { phone.recorders.size == 2 && !isMuted }
    }

    @Test
    fun anOldRecorderThatEndsLateDoesNotEndTheNextOne() {
        val phone = Phone(Dispatchers.IO)
        val heard = AtomicInteger()
        fun waitFor(what: String, done: () -> Boolean) {
            val deadline = System.nanoTime() + 10_000_000_000L
            while (!done()) {
                assertTrue(what, System.nanoTime() < deadline)
                Thread.sleep(5)
            }
        }
        phone.recordersEndLate = true
        assertTrue(phone.engine.startCapture(16_000) { _, _ -> })
        val old = phone.recorders.single()
        waitFor("The old recorder reads") { old.isReading }
        assertTrue(phone.engine.startCapture(16_000) { _, _ -> heard.incrementAndGet() })
        val next = phone.recorders.last()
        waitFor("The next recorder reads") { next.isReading }
        old.dies()
        waitFor("The old recorder is gone") { old.isReleased }
        repeat(3) { next.hears() }
        waitFor("The next recorder is still heard: $heard") { heard.get() == 3 }
        next.dies()
        phone.engine.releaseAll()
    }

    // ---- a call over local speech ----

    @Test
    fun aReplyThatWasGivenUpDoesNotKeepTheMicrophoneClosed() = call("local_stt") {
        caption("t1", "First")
        assertEquals(LiveVoiceV2SessionState.THINKING, state)
        talk.answers.removeFirst().completeExceptionally(CancellationException("the read was given up"))
        settle()
        assertEquals(LiveVoiceV2SessionState.LISTENING, state)
        caption("t2", "Second")
        assertEquals("The call goes on", listOf("First", "Second"), talk.asked)
    }

    @Test
    fun aReadingThatWasGivenUpDoesNotKeepTheMicrophoneClosed() = call("local_stt") {
        speaker.fails = CancellationException("the engine went away")
        caption("t1", "First")
        talk.answers.removeFirst().complete("One")
        settle()
        assertEquals(LiveVoiceV2SessionState.LISTENING, state)
    }

    @Test
    fun aBrokenTurnEndsTheCallWithAReason() = call("local_stt") {
        caption("t1", "First")
        talk.answers.removeFirst().completeExceptionally(IllegalStateException("broken"))
        settle()
        assertEquals("A person can try again from here", LiveVoiceV2SessionState.ERROR, state)
    }

    /** The engine's service can be gone, and then it never says that the words ended. */
    @Test
    fun stoppingTheVoiceEndsAReadingTheEngineNeverFinishes() = runTest {
        val voice = AndroidLiveVoiceSpeaker(RuntimeEnvironment.getApplication())
        val reading = async { voice.speak("One") }
        runCurrent()
        ShadowTextToSpeech.getLastTextToSpeechInstance()?.let { engine ->
            shadowOf(engine).onInitListener.onInit(TextToSpeech.SUCCESS)
        }
        runCurrent()
        assertFalse(reading.isCompleted)
        voice.stop()
        runCurrent()
        val isOver = reading.isCompleted
        reading.cancel()
        assertTrue(isOver)
    }

    // ---- harness ----

    private fun call(transport: String, body: Call.() -> Unit) = runTest {
        val call = Call(this, transport)
        call.holder.start("thread:thr_1")
        call.settle()
        try {
            call.body()
        } finally {
            call.phone.recorders.forEach { it.dies() }
            call.holder.dispose()
            call.settle()
        }
    }

    private class Recorder(private val endsLate: Boolean) : LiveVoiceCaptureHardware {
        private val reads = LinkedBlockingQueue<Int>()
        override val audioSessionId = 0
        override fun startRecording() = Unit
        @Volatile
        var isReading = false

        @Volatile
        var isReleased = false
        override fun readPcm16(buffer: ByteArray, offset: Int, length: Int): Int {
            isReading = true
            return reads.take()
        }
        override fun stopRecording() {
            if (!endsLate) dies()
        }
        override fun release() {
            isReleased = true
        }
        fun hears() = reads.put(320)

        /** As `AudioRecord.read` answers when the system took the recorder away. */
        fun dies() {
            reads.put(-6)
        }
    }

    /** The real audio engine over a phone whose focus and recorder the test holds. */
    private class Phone(io: CoroutineDispatcher) {
        @Volatile
        var requests = 0

        @Volatile
        var grants = true

        @Volatile
        lateinit var lose: (Boolean) -> Unit
        val recorders = CopyOnWriteArrayList<Recorder>()
        var recordersEndLate = false
        val engine = AndroidLiveVoiceAudioEngine(
            permissionChecker = object : LiveVoicePermissionChecker {
                override suspend fun requestRecordAudioPermission() = true
            },
            ioDispatcher = io,
            captureFactory = { Recorder(recordersEndLate).also { recorders += it } },
            echoCancelerFactory = { null },
            playbackFactory = { null },
            audioFocus = object : LiveVoiceAudioFocusController {
                override fun requestFocus(onFocusLost: (Boolean) -> Unit, onFocusGained: () -> Unit): Boolean {
                    lose = onFocusLost
                    requests++
                    return grants
                }
                override fun abandonFocus() = Unit
            },
        )
    }

    private class Call(val test: TestScope, transport: String) {
        /** A recorder blocks the thread that reads it, so a call with one cannot run on the test's only thread. */
        private val hasRecorder = !transport.endsWith("webrtc")
        val phone = Phone(if (hasRecorder) Dispatchers.IO else StandardTestDispatcher(test.testScheduler))
        val peers = mutableListOf<Peer>()
        val talk = Talk()
        val speaker = Voice()
        private var frames = Channel<LiveVoiceWsFrame>(Channel.UNLIMITED)
        var sessions = 0
            private set
        private var seq = 0
        private val features = JSONObject().put("canType", true).put("canSaveSummary", false).put("workScopes", JSONArray().put("thread"))
            .put("playbackFeedback", true).put("observations", JSONArray())
        private val http = object : LiveVoiceHttpTransport {
            override suspend fun request(method: String, path: String, contentType: String?, body: ByteArray?): LiveVoiceHttpResponse {
                if (path.endsWith("/capabilities")) {
                    return ok(JSONObject(features.toString()).put("transports", JSONArray(listOf(transport))).put("providers", JSONArray()))
                }
                val media = JSONObject().put("kind", transport)
                if (transport.endsWith("webrtc")) media.put("answer", "v=0 computer") else media.put("format", "pcm16").put("sampleRateHz", 24_000)
                sessions++
                return ok(
                    JSONObject().put("sessionId", "sess_$sessions").put("epoch", "ep_$sessions").put("scopeRevision", 1)
                        .put("acceptedFeatures", features).put("media", media).put("expiresAt", 1_900_000_000_000L),
                )
            }

            private fun ok(json: JSONObject) = LiveVoiceHttpResponse(200, json.toString().toByteArray())
        }
        private val socket = object : LiveVoiceWebSocketTransport {
            override suspend fun connect(path: String): LiveVoiceWebSocketConnection {
                frames = Channel(Channel.UNLIMITED)
                seq = 0
                return object : LiveVoiceWebSocketConnection {
                    override val incomingFrames: Flow<LiveVoiceWsFrame> = frames.receiveAsFlow()
                    override suspend fun sendText(payload: String) = true
                    override suspend fun sendAudio(pcm16Bytes: ByteArray) = true
                    override suspend fun close(code: Int, reason: String) = Unit
                }
            }
        }
        val holder = LiveVoiceV2StateHolder(
            wireClient = LiveVoiceV2WireClient(http, socket), byokStore = LiveVoiceV2ByokStore(Secrets()), audioBridge = phone.engine,
            scope = test.backgroundScope, clockMs = { test.testScheduler.currentTime }, webRtc = { Peer().also { peers += it } },
            conversation = talk, speaker = { speaker },
        )
        val state get() = holder.state.value.sessionState
        val isMuted get() = holder.state.value.isMuted

        fun settle() {
            test.runCurrent()
            if (!hasRecorder) return
            repeat(20) {
                Thread.sleep(5)
                test.runCurrent()
            }
        }

        /** Waits for work on another thread. */
        fun until(what: String, done: () -> Boolean) {
            val deadline = System.nanoTime() + 10_000_000_000L
            while (!done()) {
                assertTrue(what, System.nanoTime() < deadline)
                Thread.sleep(5)
                test.runCurrent()
            }
        }

        fun connect() {
            peers.last().emit(LiveMediaEvent.Offer("v=0"))
            peers.last().emit(LiveMediaEvent.Connected)
            settle()
            assertEquals(LiveVoiceV2SessionState.LISTENING, state)
        }

        fun drop() {
            frames.trySend(LiveVoiceWsFrame.Closed(1006, "lost"))
            settle()
        }

        fun caption(turn: String, text: String) {
            seq++
            val said = JSONObject().put("kind", "caption").put("turnId", turn).put("segmentId", "s").put("utteranceId", "u")
                .put("role", "user").put("op", "final").put("rev", seq).put("text", text)
            frames.trySend(
                LiveVoiceWsFrame.Text(
                    JSONObject().put("v", 2).put("sessionId", "sess_$sessions").put("epoch", "ep_$sessions").put("seq", seq)
                        .put("scopeRevision", 1).put("payload", said).toString(),
                ),
            )
            settle()
        }
    }

    private class Peer : LiveVoiceWebRtcPeer {
        private val incoming = Channel<LiveMediaEvent>(Channel.UNLIMITED)
        val commands = mutableListOf<LiveMediaCommand>()
        override val events: Flow<LiveMediaEvent> = incoming.receiveAsFlow()
        fun emit(event: LiveMediaEvent) {
            incoming.trySend(event)
        }
        override fun send(command: LiveMediaCommand) {
            commands += command
        }
        override fun close() = Unit
    }

    private class Talk : LiveVoiceConversation {
        val asked = mutableListOf<String>()
        val answers = ArrayDeque<CompletableDeferred<String?>>()
        override fun follow(scope: CoroutineScope) = Unit
        override suspend fun ask(text: String, onProgress: (String) -> Unit): String? {
            asked += text
            return CompletableDeferred<String?>().also { answers += it }.await()
        }
    }

    private class Voice : LiveVoiceSpeaker {
        var fails: Throwable? = null
        override suspend fun speak(text: String) {
            fails?.let { throw it }
        }
        override fun stop() = Unit
        override fun release() = Unit
    }

    private class Secrets : SecureSecretStore {
        private val map = mutableMapOf<String, String>()
        override fun contains(key: String) = key in map
        override fun getString(key: String) = map[key]
        override fun putString(key: String, value: String): Boolean {
            map[key] = value
            return true
        }
        override fun remove(key: String) = map.remove(key) != null
    }
}
