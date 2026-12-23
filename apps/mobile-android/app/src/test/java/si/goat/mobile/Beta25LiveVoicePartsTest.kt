package si.goat.mobile

import android.net.Uri
import android.webkit.PermissionRequest
import android.webkit.WebView
import java.io.File
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadFeedAnswerPhase
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.ThreadRunBoundary
import si.goat.mobile.features.voice.live.AndroidLiveVoiceAudioEngine
import si.goat.mobile.features.voice.live.LIVE_MEDIA_BRIDGE
import si.goat.mobile.features.voice.live.LIVE_V2_MAX_SDP
import si.goat.mobile.features.voice.live.LIVE_V2_MAX_TEXT
import si.goat.mobile.features.voice.live.HostBackedLiveVoiceSessionController
import si.goat.mobile.features.voice.live.LiveMediaCommand
import si.goat.mobile.features.voice.live.LiveMediaEvent
import si.goat.mobile.features.voice.live.LiveV2ErrorCode
import si.goat.mobile.features.voice.live.LiveV2Offer
import si.goat.mobile.features.voice.live.LiveV2ProviderEvent
import si.goat.mobile.features.voice.live.LiveV2Role
import si.goat.mobile.features.voice.live.LiveV2Transport
import si.goat.mobile.features.voice.live.LiveVoiceAudioBridge
import si.goat.mobile.features.voice.live.LiveVoiceAudioFocusController
import si.goat.mobile.features.voice.live.LiveVoiceAudioRoute
import si.goat.mobile.features.voice.live.LiveVoiceAudioRouteListener
import si.goat.mobile.features.voice.live.LiveVoiceByokProvider
import si.goat.mobile.features.voice.live.LiveVoiceConversation
import si.goat.mobile.features.voice.live.LiveVoiceHttpResponse
import si.goat.mobile.features.voice.live.LiveVoiceHttpTransport
import si.goat.mobile.features.voice.live.LiveVoicePermissionChecker
import si.goat.mobile.features.voice.live.LiveVoiceSpeaker
import si.goat.mobile.features.voice.live.LiveVoiceV2ByokStore
import si.goat.mobile.features.voice.live.LiveVoiceV2Error
import si.goat.mobile.features.voice.live.LiveVoiceV2SessionState
import si.goat.mobile.features.voice.live.LiveVoiceV2StateHolder
import si.goat.mobile.features.voice.live.LiveVoiceV2WireClient
import si.goat.mobile.features.voice.live.LiveVoiceWebRtcPeer
import si.goat.mobile.features.voice.live.ThreadLiveVoiceConversation
import si.goat.mobile.features.voice.live.LiveVoiceWebSocketConnection
import si.goat.mobile.features.voice.live.LiveVoiceWebSocketTransport
import si.goat.mobile.features.voice.live.LiveVoiceWsFrame
import si.goat.mobile.features.voice.live.WebViewLiveVoicePeer
import si.goat.mobile.features.voice.live.LiveVoiceMediaViews
import si.goat.mobile.features.voice.live.answerLiveMediaPermission
import si.goat.mobile.features.voice.live.chooseLiveVoiceTransport
import si.goat.mobile.features.voice.live.chosenLiveVoiceTransport
import si.goat.mobile.features.voice.live.decodeLiveMediaEvent
import si.goat.mobile.features.voice.live.encodeLiveV2ProviderEvent
import si.goat.mobile.features.voice.live.liveMediaHtml
import si.goat.mobile.features.voice.live.liveVoiceConversationThreadId
import si.goat.mobile.features.voice.live.readLiveVoiceAnswer
import si.goat.mobile.features.voice.live.spokenLiveVoiceText
import si.goat.mobile.features.voice.live.webRtcOffer
import si.goat.mobile.features.voice.pcm16LevelDb
import si.goat.mobile.preview.PreviewGoatCoreClient

/** Beta .25 lane X1: the rules behind [Beta25LiveVoiceWebRTCTest] that a whole call shows badly, timeouts and refusals above all. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta25LiveVoicePartsTest {

    // ---- the hidden page ----

    @Test
    fun onlyTheMediaPageGetsTheMicrophoneAndNothingElse() {
        class Ask(private val from: String, private vararg val wants: String) : PermissionRequest() {
            var granted: List<String>? = null
            override fun getOrigin(): Uri = Uri.parse(from)
            override fun getResources(): Array<String> = arrayOf(*wants)
            override fun grant(resources: Array<String>) {
                granted = resources.toList()
            }
            override fun deny() {
                granted = emptyList()
            }
        }
        fun answer(from: String, vararg wants: String) = Ask(from, *wants).also(::answerLiveMediaPermission).granted
        val audio = PermissionRequest.RESOURCE_AUDIO_CAPTURE
        val video = PermissionRequest.RESOURCE_VIDEO_CAPTURE
        assertEquals(listOf(audio), answer("https://live-voice.invalid/", audio))
        assertEquals(emptyList<String>(), answer("https://live-voice.invalid/", audio, video))
        assertEquals(emptyList<String>(), answer("https://live-voice.invalid/", video))
        assertEquals(emptyList<String>(), answer("https://live-voice.invalid/"))
        listOf("http://live-voice.invalid/", "https://live-voice.invalid.example.com/", "https://live-voice.invalid:8443/", "https://example.com/", "about:blank")
            .forEach { assertEquals(it, emptyList<String>(), answer(it, audio)) }
    }

    @Test
    fun theWebViewIsLockedDownAndLeavesNothingBehind() {
        val peer = WebViewLiveVoicePeer(RuntimeEnvironment.getApplication(), readsProvider = false)
        val view = LiveVoiceMediaViews.current.value as WebView
        assertFalse(view.settings.mediaPlaybackRequiresUserGesture)
        assertFalse(view.settings.allowFileAccess)
        assertFalse(view.settings.allowContentAccess)
        assertFalse(view.settings.domStorageEnabled)
        val page = shadowOf(view).lastLoadDataWithBaseURL
        assertEquals("https://live-voice.invalid/", page.baseUrl)
        assertTrue("The page may load nothing", "default-src 'none'" in page.data)
        peer.close()
        assertTrue(shadowOf(view).wasDestroyCalled())
        assertNull(LiveVoiceMediaViews.current.value)
        assertNull(shadowOf(view).getJavascriptInterface(LIVE_MEDIA_BRIDGE))
        peer.send(LiveMediaCommand(mute = true))
        peer.close()
    }

    @Test
    fun aCrashedPageEndsTheConnectionAndNotTheApp() = runTest {
        val peer = WebViewLiveVoicePeer(RuntimeEnvironment.getApplication(), readsProvider = false)
        val view = LiveVoiceMediaViews.current.value as WebView
        val gone = object : android.webkit.RenderProcessGoneDetail() {
            override fun didCrash() = true
            override fun rendererPriorityAtExit() = 0
        }
        assertTrue("Android ends the app otherwise", view.webViewClient.onRenderProcessGone(view, gone))
        assertEquals(LiveMediaEvent.Failed(), peer.events.first())
        assertNull(LiveVoiceMediaViews.current.value)
        assertTrue(shadowOf(view).wasDestroyCalled())
        peer.close()
    }

    @Test
    fun aMessageOutsideTheProtocolIsAFailure() {
        assertEquals(LiveMediaEvent.Offer("v=0"), decodeLiveMediaEvent("{\"offer\":\"v=0\"}"))
        assertEquals(LiveMediaEvent.Failed(LiveV2ErrorCode.MIC_DENIED), decodeLiveMediaEvent("{\"failed\":true,\"reason\":\"NotAllowedError\"}"))
        assertEquals(LiveMediaEvent.Failed(LiveV2ErrorCode.MIC_BUSY), decodeLiveMediaEvent("{\"failed\":true,\"reason\":\"NotReadableError\"}"))
        for (raw in listOf(null, "", "[]", "{}", "{\"offer\":\"\"}", "{\"offer\":7}", "{\"connected\":\"yes\"}", "{\"offer\":\"" + "a".repeat(LIVE_V2_MAX_SDP + 1) + "\"}")) {
            assertNull(raw?.take(40), decodeLiveMediaEvent(raw))
        }
    }

    @Test
    fun anOfferIsAtMostWhatTheHostTakes() {
        val longest = "a".repeat(LIVE_V2_MAX_SDP)
        assertEquals(65_536, LIVE_V2_MAX_SDP)
        assertEquals(LiveV2Offer.CodexWebrtc(longest), LiveV2Transport.CODEX_WEBRTC.webRtcOffer(longest))
        assertEquals(LiveV2Offer.OpenaiWebrtc("v=0"), LiveV2Transport.OPENAI_WEBRTC.webRtcOffer("v=0"))
        assertNull(LiveV2Transport.CODEX_WEBRTC.webRtcOffer(longest + "a"))
        assertNull(LiveV2Transport.CODEX_WEBRTC.webRtcOffer(" "))
        assertNull(LiveV2Transport.GEMINI_PCM.webRtcOffer("v=0"))
    }

    @Test
    fun aChatGptPageNeverReadsTheProvidersChannel() {
        assertTrue("readsProvider = false" in liveMediaHtml(readsProvider = false))
        assertTrue("readsProvider = true" in liveMediaHtml(readsProvider = true))
        assertFalse("session.created carries the instructions", "session.created" in liveMediaHtml(readsProvider = true))
    }

    // ---- which transport ----

    @Test
    fun theAppPrefersAServiceThatAnswersByItselfAndThePersonsChoiceAboveAll() {
        val all = LiveV2Transport.entries.toList()
        assertEquals(LiveV2Transport.CODEX_WEBRTC, chooseLiveVoiceTransport(null, all, hasWebRtc = true))
        assertEquals(LiveV2Transport.OPENAI_WEBRTC, chooseLiveVoiceTransport(null, all - LiveV2Transport.CODEX_WEBRTC, hasWebRtc = true))
        assertEquals(LiveV2Transport.GEMINI_PCM, chooseLiveVoiceTransport(null, all, hasWebRtc = false))
        assertEquals(LiveV2Transport.XAI_PCM, chooseLiveVoiceTransport(LiveV2Transport.XAI_PCM, all, hasWebRtc = true))
        assertEquals("A choice the computer does not offer", LiveV2Transport.LOCAL_STT, chooseLiveVoiceTransport(LiveV2Transport.XAI_PCM, listOf(LiveV2Transport.LOCAL_STT), true))
        assertNull(chooseLiveVoiceTransport(null, listOf(LiveV2Transport.CODEX_WEBRTC), hasWebRtc = false))
    }

    @Test
    fun onlyAProviderThePersonPickedOverridesTheComputer() {
        val secrets = Secrets()
        val fresh = LiveVoiceV2ByokStore(secrets)
        assertNull(chosenLiveVoiceTransport(fresh.state.value))
        fresh.selectProvider(LiveVoiceByokProvider.OPENAI)
        assertEquals(LiveV2Transport.OPENAI_WEBRTC, chosenLiveVoiceTransport(LiveVoiceV2ByokStore(secrets).state.value))

        // Beta .24 wrote its default without asking.
        fun stored(provider: String) = LiveVoiceV2ByokStore(Secrets("live_voice_v2.byok.prefs" to JSONObject().put("selectedProvider", provider).toString()))
        assertNull(chosenLiveVoiceTransport(stored("openai").state.value))
        assertEquals(LiveV2Transport.GEMINI_PCM, chosenLiveVoiceTransport(stored("gemini").state.value))
    }

    // ---- a call over WebRTC ----

    @Test
    fun aComputerThatNeedsItsWholeLimitStillGetsTheCall() = call("codex_webrtc") {
        answersStart = { delay(35_000) }
        peers.single().emit(LiveMediaEvent.Offer("v=0"))
        test.advanceTimeBy(35_500)
        peers.single().emit(LiveMediaEvent.Connected)
        test.runCurrent()
        assertEquals(LiveVoiceV2SessionState.LISTENING, state)
        test.advanceTimeBy(10_000)
        assertEquals("The limit is for the start only", LiveVoiceV2SessionState.LISTENING, state)
    }

    @Test
    fun aStartThatRanOutOfTimeStaysOver() = call("codex_webrtc") {
        answersStart = { delay(100_000) }
        peers.single().emit(LiveMediaEvent.Offer("v=0"))
        test.advanceTimeBy(39_000)
        assertEquals(LiveVoiceV2SessionState.CONNECTING, state)
        test.advanceTimeBy(120_000)
        assertEquals(LiveVoiceV2SessionState.ERROR, state)
        assertTrue(peers.single().isClosed)
        assertEquals("The microphone does not open again by itself", 1, peers.size)
    }

    @Test
    fun tryingAgainUsesTheServicePickedOnTheErrorCard() = call("codex_webrtc", "gemini_pcm", "xai_pcm") {
        peers.single().emit(LiveMediaEvent.Failed(LiveV2ErrorCode.MIC_BUSY))
        test.runCurrent()
        val controller = HostBackedLiveVoiceSessionController(TARGET, wire, byok, test.backgroundScope, holder)
        controller.selectByokProvider(LiveVoiceByokProvider.GROK)
        controller.retry()
        test.runCurrent()
        assertEquals(listOf("xai_pcm"), kinds)
    }

    @Test
    fun aPhoneWithoutWebRtcUsesWhatElseTheComputerOffers() = call("codex_webrtc", "gemini_pcm") {
        peers.single().emit(LiveMediaEvent.Unsupported)
        test.runCurrent()
        assertEquals(listOf("gemini_pcm"), kinds)
        assertEquals(LiveVoiceV2SessionState.LISTENING, state)
        assertTrue(peers.single().isClosed)
    }

    @Test
    fun aRefusedMicrophoneIsFinal() = call("codex_webrtc") {
        peers.single().emit(LiveMediaEvent.Failed(LiveV2ErrorCode.MIC_DENIED))
        test.runCurrent()
        assertEquals(LiveVoiceV2SessionState.ERROR, state)
        assertEquals(LiveV2ErrorCode.MIC_DENIED, holder.state.value.error?.code)
        assertEquals(emptyList<String>(), kinds)
    }

    @Test
    fun aLostPeerReconnectsWithANewOne() = call("codex_webrtc") {
        connect()
        peers.single().emit(LiveMediaEvent.Failed())
        test.runCurrent()
        assertEquals(LiveVoiceV2SessionState.RECONNECTING, state)
        assertTrue(peers.first().isClosed)
        test.advanceTimeBy(600)
        assertEquals(2, peers.size)
        peers.last().emit(LiveMediaEvent.Offer("v=0 second"))
        peers.last().emit(LiveMediaEvent.Connected)
        test.runCurrent()
        assertEquals(LiveVoiceV2SessionState.LISTENING, state)
    }

    @Test
    fun muteSetWhileConnectingTravelsWithTheAnswer() = call("codex_webrtc") {
        holder.setMuted(true)
        assertEquals("Nothing is said to the page before its answer", emptyList<LiveMediaCommand>(), peers.single().commands)
        peers.single().emit(LiveMediaEvent.Offer("v=0"))
        test.runCurrent()
        assertEquals(LiveMediaCommand(answer = "v=0 computer", mute = true, speaker = true, cut = false), peers.single().commands.single())
    }

    @Test
    fun theLevelFollowsThePageUntilMuted() = call("codex_webrtc") {
        connect()
        peers.single().emit(LiveMediaEvent.Level(0.1f))
        test.runCurrent()
        assertEquals(0.4f, holder.state.value.inputLevel, 0.001f)
        holder.setMuted(true)
        peers.single().emit(LiveMediaEvent.Level(0.1f))
        test.runCurrent()
        assertEquals(0f, holder.state.value.inputLevel, 0f)
        assertEquals("The phone records nothing itself", 0, audio.captures)
        assertTrue("It still sets the call's output", audio.callAudio > 0)
    }

    @Test
    fun aPhoneCallSilencesTheCallAndGivesItBack() = call("codex_webrtc") {
        connect()
        audio.listener!!.onAudioPaused(true)
        assertEquals(LiveMediaCommand(mute = true, speaker = false, cut = false), peers.single().commands.last())
        audio.listener!!.onAudioPaused(false)
        assertEquals(LiveMediaCommand(mute = false, speaker = true, cut = false), peers.single().commands.last())
    }

    @Test
    fun bargingInOnAChatGptReplyCutsThePageUntilTheNextOne() = call("codex_webrtc") {
        connect()
        phase("playing", "gen-1")
        assertEquals(LiveVoiceV2SessionState.SPEAKING, state)
        holder.bargeIn()
        test.runCurrent()
        assertEquals(true, peers.single().commands.last().cut)
        assertEquals("gen-1", controls("interrupt").single().getString("outputGeneration"))
        phase("playing", "gen-1")
        assertEquals("The stopped reply stays silent", true, peers.single().commands.last().cut)
        phase("playing", "gen-2")
        assertEquals(false, peers.single().commands.last().cut)
    }

    // ---- the provider's own channel ----

    @Test
    fun bargingInOnAnOpenAiReplyStopsTheProvider() = call("openai_webrtc") {
        connect()
        says(JSONObject().put("type", "response.created").put("response", JSONObject().put("id", "resp-1")))
        says(JSONObject().put("type", "output_audio_buffer.started"))
        says(JSONObject().put("type", "response.done").put("response", JSONObject().put("id", "resp-1").put("status", "completed")))
        assertEquals("The words are complete, the sound is not", LiveVoiceV2SessionState.SPEAKING, state)
        holder.bargeIn()
        test.runCurrent()
        assertEquals(LiveVoiceV2SessionState.LISTENING, state)
        assertEquals(listOf("response.cancel", "output_audio_buffer.clear"), toProvider().map { it.getString("type") })
        assertEquals(true, peers.single().commands.last { it.cut != null }.cut)
    }

    @Test
    fun aRequestForTheThreadWaitsForThePersonOnScreen() = call("openai_webrtc") {
        connect()
        says(
            JSONObject().put("type", "response.function_call_arguments.done").put("name", "send_to_conversation").put("call_id", "call-1")
                .put("arguments", JSONObject().put("text", "Run the tests").toString()),
        )
        val proposal = controls("provider_event").single()
        assertEquals(listOf("tool_proposal", "call-1", TARGET, "Run the tests"), listOf("type", "callId", "targetRef", "goal").map(proposal::getString))
        val answer = toProvider().first().getJSONObject("item")
        assertEquals("waiting_for_on_screen_approval", JSONObject(answer.getString("output")).getString("status"))
    }

    @Test
    fun theGoodbyeIsHeardBeforeTheCallEnds() = call("openai_webrtc") {
        connect()
        says(JSONObject().put("type", "output_audio_buffer.started"))
        says(JSONObject().put("type", "response.function_call_arguments.done").put("name", "end_call").put("call_id", "call-1").put("arguments", "{}"))
        assertTrue(holder.state.value.isActive)
        says(JSONObject().put("type", "output_audio_buffer.stopped"))
        assertEquals(LiveVoiceV2SessionState.IDLE, state)
        assertEquals(1, controls("stop").size)
    }

    @Test
    fun aProviderEventStaysWithinTheHostsLimits() {
        val long = encodeLiveV2ProviderEvent(LiveV2ProviderEvent.Final("i", null, LiveV2Role.USER, "\uD55C".repeat(LIVE_V2_MAX_TEXT + 50)))!!.getString("text")
        assertTrue(long.length <= LIVE_V2_MAX_TEXT && long.toByteArray().size < 64 * 1024)
        assertNull("The host takes no assistant words without their reply", encodeLiveV2ProviderEvent(LiveV2ProviderEvent.Final("i", null, LiveV2Role.ASSISTANT, "hi")))
        assertNull(encodeLiveV2ProviderEvent(LiveV2ProviderEvent.SpeechStart(" ")))
    }

    // ---- a call over local speech ----

    @Test
    fun aLocalCallTakesOneTurnAtATimeAndHearsNothingMeanwhile() = call("local_stt") {
        caption(1, "t1", "First")
        assertEquals(listOf("First"), talk.asked)
        assertEquals(LiveVoiceV2SessionState.THINKING, state)
        assertTrue(audio.muted)
        caption(2, "t2", "Second")
        assertEquals("It waits for the first", listOf("First"), talk.asked)

        talk.answers.removeFirst().complete("One")
        test.runCurrent()
        assertEquals(LiveVoiceV2SessionState.SPEAKING, state)
        assertEquals(listOf("One"), voice.spoken)
        assertTrue("The call would hear itself", audio.muted)
        holder.bargeIn()
        test.runCurrent()
        assertEquals(listOf("First", "Second"), talk.asked)
        talk.answers.removeFirst().complete(null)
        test.runCurrent()
        assertEquals(LiveVoiceV2SessionState.LISTENING, state)
        assertFalse(audio.muted)
        assertEquals(listOf("First", "One", "Second"), holder.state.value.captions.map { it.text })
    }

    @Test
    fun tryingAgainSeesAServiceThatWasSetUpMeanwhile() {
        val offered = mutableListOf("codex_webrtc")
        runTest {
            val call = Call(this, offered)
            call.holder.start(TARGET)
            runCurrent()
            call.peers.single().emit(LiveMediaEvent.Failed(LiveV2ErrorCode.MIC_BUSY))
            runCurrent()
            offered += "gemini_pcm"
            call.holder.retry(LiveV2Transport.GEMINI_PCM)
            runCurrent()
            assertEquals(listOf("gemini_pcm"), call.kinds)
            call.holder.dispose()
        }
    }

    @Test
    fun wordsThatArriveAfterMuteOrLeavingAreNotSent() = call("local_stt") {
        holder.setMuted(true)
        caption(1, "t1", "Muted")
        holder.setMuted(false)
        holder.onBackgrounded()
        caption(2, "t2", "Locked")
        holder.onForegrounded()
        caption(3, "t3", "Hello")
        assertEquals(listOf("Hello"), talk.asked)
    }

    /** One spoken message, and what the thread shows of it. */
    private fun asks(sent: CoreActionResult, body: suspend TestScope.(MutableStateFlow<ThreadDetailSnapshot?>, Deferred<Result<String?>>) -> Unit) = runTest {
        val thread = MutableStateFlow<ThreadDetailSnapshot?>(ThreadDetailSnapshot("t", "T", "Mac", "m", false, emptyList()))
        val client = object : GoatCoreClient by PreviewGoatCoreClient() {
            override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> = thread
            override suspend fun sendMessageWithOptions(
                threadId: String, text: String, selection: ComposerSelection, attachments: List<ComposerAttachment>,
            ) = sent
        }
        val answer = backgroundScope.async { runCatching { ThreadLiveVoiceConversation(client, "env", "t").ask("Ship it") {} } }
        runCurrent()
        body(thread, answer)
    }

    private fun ThreadDetailSnapshot.answered() = copy(
        items = listOf(
            ThreadFeedItem("a", ThreadMessageKind.ASSISTANT, "", "Shipped", "now", runId = "r1"),
            ThreadFeedItem("u", ThreadMessageKind.USER, "", "Ship it", "now", runId = "r1"),
        ),
        outbox = emptyList(), runBoundaries = listOf(ThreadRunBoundary("r1", 1L, 2L)),
    )

    private val waiting = listOf(OutboxMessageItem(id = "o", threadId = "t", text = "Ship it", status = OutboxStatus.QUEUED))

    @Test
    fun aMessageSavedOnASlowLineIsNotLost() = asks(CoreActionResult.QueuedOffline("o", "Saved")) { thread, answer ->
        thread.value = thread.value!!.copy(outbox = waiting)
        advanceTimeBy(600_000)
        assertFalse("It may wait as long as it needs", answer.isCompleted)
        thread.value = thread.value!!.answered()
        runCurrent()
        assertEquals("Shipped", answer.await().getOrThrow())
    }

    @Test
    fun aMessageThePersonTookBackLetsTheCallListenAgain() = asks(CoreActionResult.Accepted) { thread, answer ->
        thread.value = thread.value!!.copy(outbox = waiting)
        advanceTimeBy(10_000)
        thread.value = thread.value!!.copy(outbox = emptyList())
        advanceTimeBy(181_000)
        assertTrue(answer.isCompleted)
        assertNull(answer.await().getOrThrow())
    }

    @Test
    fun aMessageTheComputerRefusesLetsTheCallListenAgainAtOnce() = asks(CoreActionResult.QueuedOffline("o", "Saved")) { thread, answer ->
        thread.value = thread.value!!.copy(outbox = waiting)
        runCurrent()
        thread.value = thread.value!!.copy(outbox = waiting.map { it.copy(status = OutboxStatus.FAILED) })
        runCurrent()
        assertTrue(answer.isCompleted)
        assertNull(answer.await().getOrThrow())
    }

    @Test
    fun aMessageThatNeverShowsUpEndsTheCall() = asks(CoreActionResult.Accepted) { _, answer ->
        advanceTimeBy(179_000)
        assertFalse(answer.isCompleted)
        advanceTimeBy(2_000)
        assertEquals(LiveV2ErrorCode.DISCONNECTED, (answer.await().exceptionOrNull() as LiveVoiceV2Error).code)
    }

    @Test
    fun aSilencedReplyIsWrittenOnly() = call("local_stt") {
        holder.toggleSpeaker()
        caption(1, "t1", "First")
        talk.answers.removeFirst().complete("One")
        test.runCurrent()
        assertEquals(emptyList<String>(), voice.spoken)
        assertEquals(listOf("First", "One"), holder.state.value.captions.map { it.text })
        assertEquals(LiveVoiceV2SessionState.LISTENING, state)
    }

    @Test
    fun theAnswerIsTheReplyToWhatWasSaid() {
        fun item(id: String, kind: ThreadMessageKind, body: String, run: String? = "r1", phase: ThreadFeedAnswerPhase? = null) =
            ThreadFeedItem(id, kind, "", body, "now", runId = run, phase = phase)
        fun thread(vararg newestFirst: ThreadFeedItem, streaming: Boolean = false, finished: Boolean = true) = ThreadDetailSnapshot(
            "t", "T", "Mac", "m", streaming, newestFirst.toList(), runBoundaries = listOf(ThreadRunBoundary("r1", 1L, if (finished) 2L else null)),
        )
        val old = item("old", ThreadMessageKind.USER, "Ship it", run = "r0")
        val asked = item("u", ThreadMessageKind.USER, "Ship  it")
        val known = setOf("old")
        assertFalse("The same words from before do not count", readLiveVoiceAnswer(thread(old), known, "Ship it").isReceived)
        val running = readLiveVoiceAnswer(thread(item("c", ThreadMessageKind.ASSISTANT, "Looking", phase = ThreadFeedAnswerPhase.COMMENTARY), asked, old, streaming = true, finished = false), known, "Ship it")
        assertTrue(running.isReceived && !running.isDone)
        val done = readLiveVoiceAnswer(
            thread(
                item("x", ThreadMessageKind.ASSISTANT, "Another run", run = "r2"),
                item("a", ThreadMessageKind.ASSISTANT, "Shipped", phase = ThreadFeedAnswerPhase.FINAL_ANSWER),
                item("c", ThreadMessageKind.ASSISTANT, "Looking", phase = ThreadFeedAnswerPhase.COMMENTARY), asked, old,
            ),
            known, "Ship it",
        )
        assertEquals("Shipped", done.text)
        assertTrue(done.isDone)
        val paged = item("older", ThreadMessageKind.USER, "Ship it", run = "r-1")
        val afterPaging = thread(item("a", ThreadMessageKind.ASSISTANT, "Shipped"), asked, old, item("oa", ThreadMessageKind.ASSISTANT, "Old answer", run = "r-1"), paged)
        assertEquals("Older messages loaded meanwhile do not count", "Shipped", readLiveVoiceAnswer(afterPaging, known, "Ship it").text)
    }

    @Test
    fun onlyWordsAreReadAloud() {
        val fence = "`".repeat(3)
        assertEquals("Done\nSee the log.\nOne", spokenLiveVoiceText("## **Done**\n${fence}sh\nrm -rf x\n$fence\n\nSee the [log](https://example.com/a).\n\n- One").replace(Regex(" ?\n ?"), "\n").replace("\n\n", "\n"))
        assertEquals("thr-1", liveVoiceConversationThreadId("bot:goat:thread:thr-1"))
        assertEquals("thr-1", liveVoiceConversationThreadId("thread:thr-1"))
        assertNull(liveVoiceConversationThreadId("bot:goat"))
    }

    // ---- the rest ----

    @Test
    fun loudnessIsTheRmsOfThePiece() {
        fun pcm(vararg samples: Int) = ByteArray(samples.size * 2) { i -> (samples[i / 2] shr (8 * (i % 2))).toByte() }
        assertEquals(0.0, pcm16LevelDb(pcm(-32768, -32768)), 0.001)
        assertEquals(-6.02, pcm16LevelDb(pcm(16384, -16384)), 0.01)
        assertEquals(-160.0, pcm16LevelDb(pcm(0, 0)), 0.0)
        assertEquals(-160.0, pcm16LevelDb(ByteArray(0)), 0.0)
        assertEquals("Only what was read counts", -160.0, pcm16LevelDb(pcm(0, 32767), length = 2), 0.0)
    }

    private class Engine(test: TestScope, private val onReport: (AndroidLiveVoiceAudioEngine) -> Unit = {}) {
        var recorders = 0
        var requests = 0
        var grants = true
        lateinit var lose: (Boolean) -> Unit
        lateinit var regain: () -> Unit
        val pauses = mutableListOf<Boolean>()
        var taken = 0
        val engine: AndroidLiveVoiceAudioEngine = AndroidLiveVoiceAudioEngine(
            permissionChecker = object : LiveVoicePermissionChecker {
                override suspend fun requestRecordAudioPermission() = true
            },
            ioDispatcher = StandardTestDispatcher(test.testScheduler),
            captureFactory = { recorders++; null },
            audioFocus = object : LiveVoiceAudioFocusController {
                override fun requestFocus(onFocusLost: (Boolean) -> Unit, onFocusGained: () -> Unit): Boolean {
                    lose = onFocusLost
                    regain = onFocusGained
                    requests++
                    return grants
                }
                override fun abandonFocus() = Unit
            },
        )

        init {
            engine.setRouteListener(object : LiveVoiceAudioRouteListener {
                override fun onRouteChanged(route: LiveVoiceAudioRoute) = Unit
                override fun onHeadsetLost(playsAloud: Boolean) = Unit
                override fun onAudioTaken() {
                    taken++
                    onReport(engine)
                }
                override fun onAudioPaused(paused: Boolean) {
                    pauses += paused
                    onReport(engine)
                }
            })
        }
    }

    @Test
    fun theAudioEngineLeavesTheMicrophoneToTheWebView() = runTest {
        val phone = Engine(this)
        phone.engine.startCallAudio()
        runCurrent()
        assertEquals(0, phone.recorders)
        phone.lose(false)
        runCurrent()
        assertEquals(true, phone.pauses.last())
        phone.regain()
        runCurrent()
        assertEquals(false, phone.pauses.last())
        phone.engine.releaseAll()
        runCurrent()
    }

    @Test
    fun aCallThatReconnectsAfterAnotherAppTookTheAudioIsHeardAgain() = runTest {
        val phone = Engine(this)
        phone.engine.startCallAudio()
        phone.lose(true)
        runCurrent()
        assertEquals(1, phone.taken)
        assertEquals(true, phone.pauses.last())
        phone.engine.startCallAudio()
        runCurrent()
        assertEquals("The WebView has the audio again", false, phone.pauses.last())
        phone.engine.releaseAll()
        runCurrent()
    }

    @Test
    fun aCallThatGetsNoAudioShowsItselfMutedUntilThePersonAsksAgain() = runTest {
        val phone = Engine(this).apply { grants = false }
        phone.engine.startCallAudio()
        runCurrent()
        assertEquals(1, phone.taken)
        assertEquals(true, phone.pauses.last())
        phone.grants = true
        phone.engine.setCaptureMuted(false)
        runCurrent()
        assertEquals(false, phone.pauses.last())
        phone.engine.releaseAll()
        runCurrent()
    }

    @Test
    fun anotherAppThatTakesTheAudioKeepsItUntilThePersonUnmutes() = runTest {
        val phone = Engine(this)
        val call = Call(this, listOf("codex_webrtc"), phone.engine)
        call.holder.start(TARGET)
        runCurrent()
        call.connect()
        assertEquals(1, phone.requests)
        phone.lose(true)
        runCurrent()
        assertEquals("The call must not take the audio back by itself", 1, phone.requests)
        assertTrue(call.holder.state.value.isMuted)
        assertEquals(LiveMediaCommand(mute = true, speaker = false, cut = false), call.peers.single().commands.last())

        call.holder.toggleMute()
        runCurrent()
        assertEquals(2, phone.requests)
        assertEquals(LiveMediaCommand(mute = false, speaker = true, cut = false), call.peers.single().commands.last())
        call.holder.dispose()
        runCurrent()
    }

    /** The call answers a report with its own lock held, and another thread can hold that lock and want the engine's. */
    @Test
    fun theAudioEngineReportsWithoutItsLock() = runTest {
        var isBlocked = false
        val phone = Engine(this) { engine ->
            val other = Thread { engine.flushPlaybackHardware() }.apply { start() }
            other.join(2_000)
            isBlocked = isBlocked || other.isAlive
        }
        phone.engine.startCallAudio()
        phone.lose(true)
        runCurrent()
        phone.engine.setCaptureMuted(false)
        runCurrent()
        phone.lose(true)
        phone.grants = false
        phone.engine.setCaptureMuted(false)
        runCurrent()
        assertTrue(phone.taken >= 2)
        assertFalse(isBlocked)
        phone.engine.releaseAll()
        runCurrent()
    }

    @Test
    fun everyLanguageHasEveryNewString() {
        val res = listOf("src/main/res", "app/src/main/res").map(::File).first(File::isDirectory)
        fun strings(folder: String) = Regex("<string name=\"([^\"]+)\">(.*)</string>")
            .findAll(File(res, "$folder/strings_b25_x1_voice.xml").readText()).associate { it.groupValues[1] to it.groupValues[2] }
        val english = strings("values")
        assertTrue(english.size >= 4)
        listOf("de", "es", "fr", "ja", "ko", "pt-rBR", "ru", "zh").forEach { locale ->
            val translated = strings("values-$locale")
            assertEquals(locale, english.keys, translated.keys)
            english.forEach { (name, text) -> assertTrue("$locale $name is still English", translated[name] != text) }
        }
    }

    // ---- harness ----

    private fun call(vararg offered: String, body: Call.() -> Unit) = runTest {
        val call = Call(this, offered.toList())
        call.holder.start(TARGET)
        runCurrent()
        try {
            call.body()
        } finally {
            call.holder.dispose()
        }
    }

    private class Call(val test: TestScope, offered: List<String>, engine: LiveVoiceAudioBridge? = null) {
        val peers = mutableListOf<Peer>()
        val kinds = mutableListOf<String>()
        val audio = Audio()
        val talk = Talk()
        val voice = Voice()
        private val sent = mutableListOf<JSONObject>()
        private var frames = Channel<LiveVoiceWsFrame>(Channel.UNLIMITED)
        private var sessions = 0
        private var seq = 0

        /** Holds the computer's answer to a start. */
        var answersStart: suspend () -> Unit = {}
        val state get() = holder.state.value.sessionState
        private val features = JSONObject().put("canType", true).put("canSaveSummary", false).put("workScopes", JSONArray().put("thread"))
            .put("playbackFeedback", true).put("observations", JSONArray())

        private val http = object : LiveVoiceHttpTransport {
            override suspend fun request(method: String, path: String, contentType: String?, body: ByteArray?): LiveVoiceHttpResponse {
                if (path.endsWith("/capabilities")) {
                    return ok(JSONObject(features.toString()).put("transports", JSONArray(offered)).put("providers", JSONArray()))
                }
                val kind = JSONObject(body!!.toString(Charsets.UTF_8)).getJSONObject("media").getString("kind").also { kinds += it }
                val media = JSONObject().put("kind", kind)
                if (kind.endsWith("webrtc")) media.put("answer", "v=0 computer") else media.put("format", "pcm16").put("sampleRateHz", 24_000)
                // As in the shipped client, a request that is cancelled fails like one the line lost.
                try {
                    answersStart()
                } catch (_: Throwable) {
                    return LiveVoiceHttpResponse(503, "{}".toByteArray())
                }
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
                    override suspend fun sendText(payload: String): Boolean = sent.add(JSONObject(payload))
                    override suspend fun sendAudio(pcm16Bytes: ByteArray) = true
                    override suspend fun close(code: Int, reason: String) = Unit
                }
            }
        }
        val byok = LiveVoiceV2ByokStore(Secrets())
        val wire = LiveVoiceV2WireClient(http, socket)
        val holder = LiveVoiceV2StateHolder(
            wireClient = wire, byokStore = byok, audioBridge = engine ?: audio,
            scope = test.backgroundScope, clockMs = { test.testScheduler.currentTime }, webRtc = { Peer().also { peers += it } },
            conversation = talk, speaker = { voice },
        )

        fun connect() {
            peers.last().emit(LiveMediaEvent.Offer("v=0"))
            peers.last().emit(LiveMediaEvent.Connected)
            test.runCurrent()
            assertEquals(LiveVoiceV2SessionState.LISTENING, state)
        }

        fun says(event: JSONObject) {
            peers.last().emit(LiveMediaEvent.Provider(event.toString()))
            test.runCurrent()
        }

        fun toProvider(): List<JSONObject> = peers.last().commands.mapNotNull { it.provider }.map(::JSONObject)

        fun controls(kind: String) = sent.filter { it.getString("kind") == kind }.map { it.optJSONObject("args") ?: JSONObject() }

        private fun frame(payload: JSONObject) {
            seq++
            val frame = JSONObject().put("v", 2).put("sessionId", "sess_$sessions").put("epoch", "ep_$sessions").put("seq", seq)
                .put("scopeRevision", 1).put("payload", payload)
            frames.trySend(LiveVoiceWsFrame.Text(frame.toString()))
            test.runCurrent()
        }

        fun phase(output: String, generation: String) =
            frame(JSONObject().put("kind", "phase").put("turnId", "t").put("input", "listening").put("output", output).put("outputGeneration", generation))

        fun caption(rev: Int, turn: String, text: String) = frame(
            JSONObject().put("kind", "caption").put("turnId", turn).put("segmentId", "s").put("utteranceId", "u")
                .put("role", "user").put("op", "final").put("rev", rev).put("text", text),
        )
    }

    private class Peer : LiveVoiceWebRtcPeer {
        private val incoming = Channel<LiveMediaEvent>(Channel.UNLIMITED)
        val commands = mutableListOf<LiveMediaCommand>()
        var isClosed = false
        override val events: Flow<LiveMediaEvent> = incoming.receiveAsFlow()
        fun emit(event: LiveMediaEvent) {
            incoming.trySend(event)
        }
        override fun send(command: LiveMediaCommand) {
            commands += command
        }
        override fun close() {
            isClosed = true
        }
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
        val spoken = mutableListOf<String>()
        private var speaking: CompletableDeferred<Unit>? = null
        override suspend fun speak(text: String) {
            spoken += text
            CompletableDeferred<Unit>().also { speaking = it }.await()
        }
        override fun stop() {
            speaking?.complete(Unit)
        }
        override fun release() = stop()
    }

    private class Audio : LiveVoiceAudioBridge {
        var captures = 0
        var callAudio = 0
        var muted = false
        var listener: LiveVoiceAudioRouteListener? = null
        override fun setRouteListener(listener: LiveVoiceAudioRouteListener) {
            this.listener = listener
        }
        override suspend fun startCallAudio() {
            callAudio++
        }
        override fun startCapture(sampleRateHz: Int, onPcmChunk: (ByteArray, Float) -> Unit): Boolean {
            captures++
            return true
        }
        override fun setCaptureMuted(muted: Boolean) {
            this.muted = muted
        }
        override fun stopCapture() = Unit
        override fun playAudioChunk(pcm16Bytes: ByteArray) = Unit
        override fun cutPlayback() = Unit
        override fun releaseAll() = Unit
    }

    private class Secrets(vararg stored: Pair<String, String>) : SecureSecretStore {
        private val map = mutableMapOf(*stored)
        override fun contains(key: String) = key in map
        override fun getString(key: String) = map[key]
        override fun putString(key: String, value: String): Boolean {
            map[key] = value
            return true
        }
        override fun remove(key: String) = map.remove(key) != null
    }

    private companion object {
        const val TARGET = "thread:thr_1"
    }
}
