package si.goat.mobile.features.voiceinput

import android.speech.tts.TextToSpeech
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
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
import si.goat.mobile.features.voice.live.LiveVoiceAudioRoute
import si.goat.mobile.features.voice.live.LiveVoiceAudioRouteListener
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
import si.goat.mobile.features.voice.live.decodeLiveMediaEvent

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

    /** Android has given the audio to the other app for good, and the call was not told that anybody wants it back. */
    @Test
    fun aCallThatIsStillConnectingDoesNotTakeTheAudioBackByItself() = call("codex_webrtc") {
        peers.last().emit(LiveMediaEvent.Offer("v=0"))
        settle()
        phone.lose(true)
        settle()
        peers.last().emit(LiveMediaEvent.Connected)
        settle()
        assertEquals(LiveVoiceV2SessionState.LISTENING, state)
        assertEquals(1, phone.requests)
        assertTrue(isMuted)
    }

    @Test
    fun aLossThatComesWithTheGrantWins() {
        val reports = CopyOnWriteArrayList<String>()
        val phone = Phone(Dispatchers.IO)
        phone.engine.setRouteListener(object : LiveVoiceAudioRouteListener {
            override fun onRouteChanged(route: LiveVoiceAudioRoute) = Unit
            override fun onHeadsetLost(playsAloud: Boolean) = Unit
            override fun onAudioTaken() {
                reports += "taken"
            }
            override fun onAudioPaused(paused: Boolean) {
                reports += if (paused) "paused" else "back"
            }
        })
        phone.losesWithTheGrant = true
        runBlocking { phone.engine.startCallAudio() }
        waitFor("The loss is reported: $reports") { "taken" in reports && "paused" in reports }
        assertFalse("The call has no audio: $reports", reports.lastOrNull() == "back")
        reports.clear()
        // Asks for nothing when the audio is there, and asks again when it is not.
        phone.losesWithTheGrant = false
        phone.engine.reclaimAudio()
        waitFor("The audio comes back: $reports") { "back" in reports }
        assertEquals(2, phone.requests)
        phone.engine.releaseAll()
    }

    /** The report about the audio at the start of a call can still be on its way when another app takes the audio. */
    @Test
    fun anOlderReportDoesNotUndoAnUnmuteThatFollowsALoss() {
        val phone = Phone(Dispatchers.IO)
        val hasMet = AtomicBoolean()
        phone.engine.setRouteListener(object : LiveVoiceAudioRouteListener {
            override fun onRouteChanged(route: LiveVoiceAudioRoute) = Unit
            override fun onHeadsetLost(playsAloud: Boolean) = Unit
            override fun onAudioPaused(paused: Boolean) {
                if (paused || !hasMet.compareAndSet(false, true)) return
                val person = Thread {
                    phone.lose(true)
                    phone.engine.setCaptureMuted(false)
                }.apply { start() }
                waitFor("The loss waits for this report, or the unmute is done") { person.state == Thread.State.BLOCKED || !person.isAlive }
            }
        })
        runBlocking { phone.engine.startCallAudio() }
        waitFor("Unmuting asks for the audio again") { phone.requests == 2 }
        phone.engine.releaseAll()
    }

    // ---- the page has no microphone ----

    @Test
    fun aMicrophoneThePageCannotOpenLeavesTheCallMutedAndUnmuteTriesAgain() = call("codex_webrtc") {
        connect()
        assertEquals(LiveMediaEvent.MicrophoneLost, decodeLiveMediaEvent("""{"microphone":false}"""))
        peers.single().emit(LiveMediaEvent.MicrophoneLost)
        settle()
        assertEquals("The call goes on", LiveVoiceV2SessionState.LISTENING, state)
        assertTrue(isMuted)
        assertEquals(true, peers.single().commands.last().mute)
        holder.toggleMute()
        settle()
        assertFalse(isMuted)
        assertEquals(false, peers.single().commands.last().mute)
    }

    @Test
    fun aSocketCallGetsItsMicrophoneBackToo() = call("gemini_pcm") {
        phone.lose(true)
        until("The call is muted") { isMuted }
        holder.onBackgrounded()
        holder.onForegrounded()
        until("The microphone is back") { phone.requests == 2 && !isMuted }
    }

    // ---- the microphone stops ----

    @Test
    fun aRecorderThatStoppedIsShownAsMutedAndUnmuteStartsANewOne() = call("gemini_pcm") {
        phone.recorders.last().dies()
        until("Nothing is heard, so the call must not say that it listens") { isMuted }
        holder.toggleMute()
        until("A new recorder runs") { phone.recorders.size == 2 && !isMuted }
    }

    @Test
    fun anOldRecorderThatEndsLateDoesNotEndTheNextOne() {
        val phone = Phone(Dispatchers.IO)
        val heard = AtomicInteger()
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

    @Test
    fun aNewRecorderStaysSilentWhileAPhoneCallHasTheAudio() {
        val phone = Phone(Dispatchers.IO)
        val heard = AtomicInteger()
        assertTrue(phone.engine.startCapture(16_000) { _, _ -> heard.incrementAndGet() })
        waitFor("The recorder reads") { phone.recorders.single().isReading }
        phone.lose(false)
        phone.recorders.single().dies()
        waitFor("The recorder is gone") { phone.recorders.single().isReleased }
        // Unmute starts a new one as soon as the engine knows that the old one is gone.
        waitFor("A new recorder reads") {
            phone.engine.setCaptureMuted(false)
            phone.recorders.size == 2 && phone.recorders.last().isReading
        }
        repeat(3) { phone.recorders.last().hears() }
        waitFor("The new recorder was read") { phone.recorders.last().run { hasGiven(3) && isDrained } }
        assertEquals("The other app still has the audio", 0, heard.get())
        phone.regain()
        phone.recorders.last().hears()
        waitFor("The call is heard again") { heard.get() == 1 }
        phone.recorders.last().dies()
        phone.engine.releaseAll()
    }

    // ---- a call over local speech ----

    @Test
    fun aReplyThatWasGivenUpDoesNotKeepTheMicrophoneClosed() = call("local_stt") {
        caption("t1", "First")
        until("The call thinks") { state == LiveVoiceV2SessionState.THINKING && talk.answers.isNotEmpty() }
        talk.answers.removeFirst().completeExceptionally(CancellationException("the read was given up"))
        until("The call listens again") { state == LiveVoiceV2SessionState.LISTENING }
        caption("t2", "Second")
        until("The call goes on") { talk.asked == listOf("First", "Second") }
    }

    @Test
    fun aReadingThatWasGivenUpDoesNotKeepTheMicrophoneClosed() = call("local_stt") {
        speaker.fails = CancellationException("the engine went away")
        caption("t1", "First")
        until("The call asks") { talk.answers.isNotEmpty() }
        talk.answers.removeFirst().complete("One")
        until("The call listens again") { state == LiveVoiceV2SessionState.LISTENING }
    }

    @Test
    fun aBrokenTurnEndsTheCallWithAReason() = call("local_stt") {
        caption("t1", "First")
        until("The call asks") { talk.answers.isNotEmpty() }
        talk.answers.removeFirst().completeExceptionally(IllegalStateException("broken"))
        until("A person can try again from here") { state == LiveVoiceV2SessionState.ERROR }
    }

    /** The engine's service can be gone, and then it never says that the words ended. */
    @Test
    fun stoppingTheVoiceEndsAReadingTheEngineNeverFinishes() = runTest {
        val voice = AndroidLiveVoiceSpeaker(RuntimeEnvironment.getApplication())
        val reading = read(voice)
        voice.stop()
        runCurrent()
        val isOver = reading.isCompleted
        reading.cancel()
        assertTrue(isOver)
    }

    @Test
    fun aReadingEndsByItselfWhenTheEngineIsGone() = runTest {
        val reading = read(AndroidLiveVoiceSpeaker(RuntimeEnvironment.getApplication()))
        advanceTimeBy(3_000)
        assertFalse("An engine may start slowly", reading.isCompleted)
        advanceTimeBy(10_000)
        val isOver = reading.isCompleted
        val isStopped = shadowOf(ShadowTextToSpeech.getLastTextToSpeechInstance()).isStopped
        reading.cancel()
        assertTrue(isOver)
        assertTrue("An engine that starts now must not talk into the open microphone", isStopped)
    }

    /** Starts to read on an engine that never says a word about it. */
    private fun TestScope.read(voice: AndroidLiveVoiceSpeaker): Job {
        val reading = launch { voice.speak("One") }
        runCurrent()
        shadowOf(checkNotNull(ShadowTextToSpeech.getLastTextToSpeechInstance())).onInitListener.onInit(TextToSpeech.SUCCESS)
        runCurrent()
        assertFalse(reading.isCompleted)
        return reading
    }

    // ---- harness ----

    private fun call(transport: String, body: Call.() -> Unit) = runTest {
        val call = Call(this, transport)
        call.holder.start("thread:thr_1")
        call.settle()
        if (!transport.endsWith("webrtc")) {
            call.until("The call listens") { call.phone.recorders.size == 1 && call.phone.requests == 1 && call.state == LiveVoiceV2SessionState.LISTENING }
        }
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
            asked.incrementAndGet()
            return reads.take().also { given.incrementAndGet() }
        }
        override fun stopRecording() {
            if (!endsLate) dies()
        }
        override fun release() {
            isReleased = true
        }
        fun hears() = reads.put(320)

        /** Everything was read and handled, and the loop asks for more. */
        val isDrained get() = asked.get() == given.get() + 1
        fun hasGiven(count: Int) = given.get() == count
        private val asked = AtomicInteger()
        private val given = AtomicInteger()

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
        var losesWithTheGrant = false

        @Volatile
        lateinit var lose: (Boolean) -> Unit

        @Volatile
        lateinit var regain: () -> Unit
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
                    regain = onFocusGained
                    requests++
                    if (losesWithTheGrant) {
                        val main = Thread { onFocusLost(true) }.apply { start() }
                        // It has to wait for the request, or it is over before the request is.
                        waitFor("The loss arrives") { main.state == Thread.State.BLOCKED || !main.isAlive }
                    }
                    return grants
                }
                override fun abandonFocus() = Unit
            },
        )
    }

    private class Call(val test: TestScope, transport: String) {
        /** A recorder blocks the thread that reads it, so a call with one cannot run on the test's only thread. */
        val phone = Phone(if (!transport.endsWith("webrtc")) Dispatchers.IO else StandardTestDispatcher(test.testScheduler))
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

        fun settle() = test.runCurrent()

        /** Waits for work on another thread. */
        fun until(what: String, done: () -> Boolean) = waitFor(what) {
            test.runCurrent()
            done()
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

    private companion object {
        fun waitFor(what: String, done: () -> Boolean) {
            val deadline = System.nanoTime() + 20_000_000_000L
            while (!done()) {
                assertTrue(what, System.nanoTime() < deadline)
                Thread.sleep(5) // discipline-allow: test-fixed-sleep the pause between two looks at another thread, with a deadline
            }
        }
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
