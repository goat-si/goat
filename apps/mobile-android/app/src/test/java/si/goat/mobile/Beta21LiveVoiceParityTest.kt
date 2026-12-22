package si.goat.mobile

import android.os.Looper
import android.os.SystemClock
import android.view.MotionEvent
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.node.RootForTest
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.time.Duration
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.isActive
import kotlinx.coroutines.job
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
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
import org.robolectric.shadows.ShadowChoreographer
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.voice.GlobalVoiceInputRegistry
import si.goat.mobile.features.voice.VoiceComposerController
import si.goat.mobile.features.voice.VoiceDraftBinding
import si.goat.mobile.features.voice.VoiceDraftSnapshot
import si.goat.mobile.features.voice.VoiceInputBar
import si.goat.mobile.features.voice.VoicePermission
import si.goat.mobile.features.voice.VoicePhase
import si.goat.mobile.features.voice.VoiceRecordingClock
import si.goat.mobile.features.voice.VoiceTranscriber
import si.goat.mobile.features.voice.live.HostBackedLiveVoiceSessionController
import si.goat.mobile.features.voice.live.LiveV2AudioFormat
import si.goat.mobile.features.voice.live.LiveV2Offer
import si.goat.mobile.features.voice.live.LiveV2WorkState
import si.goat.mobile.features.voice.live.LiveVoiceAudioBridge
import si.goat.mobile.features.voice.live.LiveVoiceCallHost
import si.goat.mobile.features.voice.live.LiveVoiceCallStore
import si.goat.mobile.features.voice.live.LiveVoiceCallTarget
import si.goat.mobile.features.voice.live.LiveVoiceHttpResponse
import si.goat.mobile.features.voice.live.LiveVoiceHttpTransport
import si.goat.mobile.features.voice.live.LiveVoiceStrings
import si.goat.mobile.features.voice.live.LiveVoiceV2ByokStore
import si.goat.mobile.features.voice.live.LiveVoiceV2Overlay
import si.goat.mobile.features.voice.live.LiveVoiceV2SessionState
import si.goat.mobile.features.voice.live.LiveVoiceV2StateHolder
import si.goat.mobile.features.voice.live.LiveVoiceV2WireClient
import si.goat.mobile.features.voice.live.LiveVoiceWebSocketConnection
import si.goat.mobile.features.voice.live.LiveVoiceWebSocketTransport
import si.goat.mobile.features.voice.live.LiveVoiceWorkCard
import si.goat.mobile.features.voice.live.LiveVoiceWsFrame

/**
 * Android Beta .21 lane A12: live voice work cards and approvals (P1-59), a call that survives
 * navigation (P1-06), overlay extras (P2-23) and the dictation recording clock (P2-102).
 */
@OptIn(ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xxhdpi")
class Beta21LiveVoiceParityTest {

    private val cleanups = ArrayDeque<() -> Unit>()

    @Before
    fun setUp() {
        // Frames take time, so a spinner does not keep the looper busy for ever.
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(Duration.ofMillis(16))
    }

    @After
    fun tearDown() {
        while (cleanups.isNotEmpty()) cleanups.removeLast().invoke()
        idle()
    }

    // P1-59: work cards and approvals.

    @Test
    fun p1_59_workFrameShowsApprovalCardAndApproveSendsDecideOnce() {
        val call = startedCall()
        call.emit(1, work(state = "needs_confirmation", summary = "Ship the release notes"))

        val root = render { call.Overlay() }
        val labels = labels(root)
        assertTrue("Exact payload must be on screen: $labels", "Ship the release notes" in labels)
        assertTrue("Decline must be offered: $labels", "Decline" in labels)

        click(root, "Approve")
        assertEquals(listOf(true), call.decisions("req-1"))
        assertFalse("A decided request offers no second decision", "Approve" in labels(root) && isEnabled(root, "Approve"))
    }

    @Test
    fun p1_59_approvalWithoutItsPayloadCanOnlyBeDeclined() {
        val call = startedCall()
        call.emit(1, work(state = "needs_confirmation", summary = null))
        val root = render { call.Overlay() }
        val names = labels(root)
        assertTrue("Decline" in names)
        assertFalse("Approve" in names)
        call.holder.decide("req-1", true)
        assertEquals(emptyList<Boolean>(), call.decisions("req-1"))
        click(root, "Decline")
        assertEquals(listOf(false), call.decisions("req-1"))
    }

    @Test
    fun p1_59_answeredRequestNeverReopensAcrossOldRevisionsAndResync() {
        val call = startedCall()
        val ask = { work(revision = 2, state = "needs_confirmation", summary = "Ship it") }
        call.emit(1, ask())
        assertTrue(call.holder.state.value.needsYou)
        call.holder.decide("req-1", true)
        call.holder.decide("req-1", false)
        call.emit(2, ask())
        // Seq 5 leaves a gap, and the snapshot that heals it still lists the same request.
        call.emit(5, work(jobId = "job-2", state = "running"))
        call.emit(
            6,
            JSONObject().put("throughSeq", 6).put("recentFinals", JSONArray()).put("activeSegments", JSONArray())
                .put("generations", JSONArray()).put("notices", JSONArray())
                .put("jobs", JSONArray().put(ask()).put(work(jobId = "job-2", state = "running")).put(JSONObject().put("jobId", ""))),
            kind = "snapshot",
        )
        assertFalse(call.holder.state.value.needsYou)
        assertEquals(1, call.holder.state.value.runningWork.size)
        call.holder.decide("req-1", false)
        assertEquals(listOf(true), call.decisions("req-1"))

        call.emit(7, work(revision = 1, state = "failed"))
        assertEquals(LiveV2WorkState.NEEDS_CONFIRMATION, call.card("job-1").work.state)
        call.emit(8, work(revision = 3, state = "succeeded"))
        assertEquals(LiveV2WorkState.SUCCEEDED, call.card("job-1").work.state)
    }

    @Test
    fun p1_59_answerTheSocketRefusedCanBeGivenAgain() {
        val call = startedCall()
        call.emit(1, work(state = "needs_confirmation", summary = "Ship it"))
        call.socket.accepts = false
        call.holder.decide("req-1", true)
        idle()
        assertTrue(call.holder.state.value.needsYou)
        call.socket.accepts = true
        call.holder.decide("req-1", true)
        idle()
        assertEquals(listOf(true), call.decisions("req-1"))
    }

    @Test
    fun p1_59_endingTheCallDeclinesAnUnansweredRequestBeforeStop() {
        val call = startedCall()
        call.emit(1, work(state = "needs_confirmation", summary = "Ship it"))
        call.holder.stop()
        idle()
        assertEquals(listOf(false), call.decisions("req-1"))
        assertEquals("stop", call.controls().last().getString("kind"))
        assertTrue(call.socket.closed)
        assertTrue(call.holder.state.value.workCards.isEmpty())
    }

    @Test
    @Config(sdk = [34], qualifiers = "ko-rKR-w411dp-h891dp-xxhdpi")
    fun p1_59_messageApprovalReadsInKorean() {
        val call = startedCall()
        call.emit(1, work(state = "needs_confirmation", summary = "배포해 줘", activity = "thread_send", threadLabel = "릴리스"))
        val root = render { call.Overlay() }
        val names = labels(root)
        listOf("음성 대화", "‘릴리스’에 보낼까요?", "확인 필요", "배포해 줘", "보내지 않기", "음소거", "종료")
            .forEach { assertTrue("$it missing in $names", it in names) }
        click(root, "보내기")
        assertEquals(listOf(true), call.decisions("req-1"))
    }

    @Test
    fun p1_59_controlsStayOnScreenOnAShortWindow() {
        val call = startedCall()
        repeat(12) { call.emit(it + 1, caption(it, "Line $it of a long conversation")) }
        repeat(4) {
            call.emit(13 + it, work(jobId = "j$it", state = "needs_confirmation", summary = "Step\nby\nstep\n$it", requestId = "r$it"))
        }
        val root = render { Box(Modifier.height(420.dp)) { call.Overlay() } }
        val end = button(root, "End").boundsInRoot
        assertTrue("End is cut off: $end", end.height > 0f && end.bottom <= 420 * 3f)
        assertTrue("End lost its touch target: $end", end.height >= 48 * 3f - 1f)
    }

    @Test
    fun p1_59_approvalsNeverTakeHeightFromTheThreadComposer() {
        val call = startedCall()
        repeat(12) { call.emit(it + 1, caption(it, "Line $it of a long conversation")) }
        repeat(2) {
            call.emit(13 + it, work(jobId = "j$it", state = "needs_confirmation", summary = "Step\nby\nstep\n$it", requestId = "r$it"))
        }
        // The thread screen's column: header, feed, call card, composer.
        val root = render {
            Column(Modifier.height(720.dp)) {
                Box(Modifier.height(64.dp))
                Box(Modifier.weight(1f))
                Box(Modifier.padding(vertical = 6.dp)) { call.Overlay() }
                Box(Modifier.fillMaxWidth().height(112.dp).semantics { contentDescription = "composer" })
            }
        }
        val composer = nodes(root).first { "composer" in it.names() }.boundsInRoot
        assertEquals(112 * 3f, composer.height, 1f)
        assertTrue("Approve" in labels(root))
    }

    @Test
    fun p1_59_messageTitlesOnlyClaimWhatTheHostReported() {
        val call = startedCall()
        fun title(revision: Int, state: String): String {
            call.emit(revision, work(revision = revision, state = state, summary = "Turn", activity = "thread_send", threadLabel = "Release"))
            return LiveVoiceStrings.English.workTitle(call.card("job-1"))
        }
        assertEquals("Sent to Release", title(1, "accepted"))
        // A delivered message whose turn failed or was interrupted was still sent.
        listOf("failed", "cancelled", "unknown").forEachIndexed { i, state ->
            assertEquals(state, "Message to Release", title(2 + i, state))
        }
        assertEquals("Not sent", title(5, "declined"))
        assertEquals("Not sent", title(6, "expired"))
    }

    @Test
    fun p2_23_transcriptKeepsTheLatestWordsWhenAnApprovalShrinksIt() {
        val call = startedCall()
        val root = render { call.Overlay() }
        repeat(14) { call.emit(it + 1, caption(it, "Line $it")) }
        assertTrue("Line 13" in labels(root))
        call.emit(15, work(state = "needs_confirmation", summary = "Ship it"))
        assertTrue("Line 13" in labels(root))
        assertFalse("Jump to latest" in labels(root))
    }

    // P1-06: the call survives navigation.

    @Test
    fun p1_06_callSurvivesTheThreadScreenAndTheScreenScope() {
        val store = store()
        val showThread = mutableStateOf(true)
        var call: Call? = null
        val root = render {
            if (showThread.value) {
                val screenScope = rememberCoroutineScope()
                DisposableEffect(Unit) {
                    store.open(target("thr_1")) { scope -> Call(scope).also { call = it }.controller }
                    onDispose {
                        store.minimize()
                        screenScope.cancel()
                    }
                }
            }
            LiveVoiceCallHost(store = store)
        }
        val live = call!!
        click(root, "Start")
        assertTrue("Minimize call" in labels(root))

        showThread.value = false
        idle()
        assertTrue("Leaving the thread ended the call", live.holder.state.value.isActive)
        assertFalse(live.socket.closed)
        assertTrue("Open live voice" in labels(root))
        assertTrue("Listening" in labels(root))

        live.emit(1, caption(0, "Still talking"))
        live.emit(2, work(state = "needs_confirmation", summary = "Ship it"))
        assertTrue("Needs your OK" in labels(root))
        click(root, "Mute")
        assertTrue(live.holder.state.value.isMuted)

        click(root, "Open live voice")
        assertTrue("Still talking" in labels(root))
        click(root, "Minimize call")
        click(root, "End call")
        assertNull(store.call.value)
        awaitClosed(live.socket)
        assertEquals(listOf(false), live.decisions("req-1"))
        assertFalse("The call scope leaked", live.scope.isActive)
        assertFalse("Open live voice" in labels(root))
    }

    @Test
    fun p1_06_aSecondThreadShowsTheRunningCallAndAnIdleOneIsReplaced() {
        val store = store()
        var created = 0
        val open = { id: String -> store.open(target(id)) { scope -> created++; Call(scope).controller } }
        val idleCall = open("thr_1")
        val running = open("thr_2")
        assertFalse(idleCall.controller === running.controller)
        running.controller.start()
        idle()
        store.minimize()
        val shown = open("thr_3")
        assertTrue(shown.controller === running.controller)
        assertTrue(shown.expanded)
        assertEquals("thr_2 stays the target", "thread:thr_2", shown.target.targetRef)
        assertEquals(2, created)
    }

    @Test
    fun p1_06_unstartedCallGoesAwayAndBackgroundEndsAMinimizedCall() {
        val store = store()
        store.open(target("thr_1")) { Call(it).controller }
        store.minimize()
        assertNull("There is no call to minimize", store.call.value)

        lateinit var call: Call
        store.open(target("thr_1")) { scope -> Call(scope).also { call = it }.controller }.controller.start()
        idle()
        store.minimize()
        lifecycle.registry.currentState = Lifecycle.State.CREATED
        idle()
        assertTrue(call.audio.releases > 0)
        awaitClosed(call.socket)
        assertNull(store.call.value)
        assertEquals("The store still observes the app", 0, lifecycle.registry.observerCount)
    }

    @Test
    fun p1_06_aFailedCallOpensAgainWithItsRetry() {
        val store = store()
        lateinit var call: Call
        store.open(target("thr_1")) { scope -> Call(scope).also { call = it }.controller }.controller.start()
        idle()
        store.minimize()
        call.emit(1, JSONObject().put("code", "provider_error").put("recoverable", false), kind = "error")
        assertEquals(true, store.call.value?.expanded)
        assertTrue("Retry" in labels(render { LiveVoiceCallHost(store = store) }))
    }

    // P2-23: overlay extras.

    @Test
    fun p2_23_silencedRepliesAreNotPlayedAndTheOverlaySaysSo() {
        val call = startedCall()
        val root = render { call.Overlay() }
        val chunk = LiveVoiceWsFrame.BinaryAudio(ByteArray(320))
        call.emit(1, playing())
        call.socket.frames.tryEmit(chunk)
        idle()
        assertEquals(1, call.audio.played.size)

        click(root, "Silence replies")
        assertTrue("Replies silenced" in labels(root))
        assertEquals(1, call.audio.cuts)
        call.socket.frames.tryEmit(chunk)
        idle()
        assertEquals(1, call.audio.played.size)

        click(root, "Speak replies")
        call.socket.frames.tryEmit(chunk)
        idle()
        assertEquals(2, call.audio.played.size)
    }

    @Test
    fun p2_23_runningToolShowsAsOneRowAndMovesIntoTheTranscriptWhenDone() {
        val call = startedCall()
        call.emit(1, work(state = "running", title = "git.status", activity = "mcp_call"))
        val root = render { call.Overlay() }
        assertEquals(1, labels(root).count { it == "git.status" })
        call.emit(2, work(revision = 2, state = "failed", title = "git.status", activity = "mcp_call"))
        assertEquals(1, labels(root).count { it == "git.status" })
        assertTrue(call.holder.state.value.runningWork.isEmpty())
    }

    @Test
    fun p2_23_transcriptStaysWhereThePersonScrolledUntilTheyJumpToLatest() {
        val call = startedCall()
        val root = render { call.Overlay() }
        repeat(14) { call.emit(it + 1, caption(it, "Line $it")) }
        assertTrue("Line 13 missing in ${labels(root)}", "Line 13" in labels(root))
        assertFalse("Jump to latest" in labels(root))

        nodes(root).first { it.config.getOrNull(SemanticsActions.ScrollBy) != null }
            .config[SemanticsActions.ScrollBy].action?.invoke(0f, -1_500f)
        idle(1_000)
        assertTrue("Jump to latest" in labels(root))
        call.emit(15, caption(14, "Line 14"))
        assertFalse("New words moved the transcript", "Line 14" in labels(root))

        click(root, "Jump to latest")
        assertTrue("Line 14" in labels(root))
        assertFalse("Jump to latest" in labels(root))
    }

    @Test
    fun p2_23_newWordsDuringADragDoNotStopTheTranscriptFollowing() {
        val call = startedCall()
        val root = render { call.Overlay() }
        repeat(14) { call.emit(it + 1, caption(it, "Line $it")) }
        assertTrue("Line 13" in labels(root))
        val list = nodes(root).first { it.config.getOrNull(SemanticsActions.ScrollBy) != null }.boundsInRoot
        fun touch(action: Int, dy: Float) {
            val now = SystemClock.uptimeMillis()
            val event = MotionEvent.obtain(now, now, action, list.center.x, list.center.y + dy, 0)
            (root as ViewRootForTest).view.dispatchTouchEvent(event)
            idle(16)
        }
        touch(MotionEvent.ACTION_DOWN, 0f)
        for (step in 1..6) touch(MotionEvent.ACTION_MOVE, -30f * step)
        call.emit(15, caption(14, "Line 14"))
        labels(root)
        touch(MotionEvent.ACTION_UP, -180f)
        if ("Jump to latest" in labels(root)) click(root, "Jump to latest")
        call.emit(16, caption(15, "Line 15"))
        assertTrue("Following stopped: ${labels(root)}", "Line 15" in labels(root))
    }

    // P2-102: the recording clock.

    @Test
    fun p2_102_cancelStopsTheClockAndLeavesNoCoroutine() {
        val dictation = Dictation()
        dictation.composer.start()
        idle(2_300)
        assertEquals(2.0, dictation.elapsed, 0.0)
        assertEquals(1, dictation.running)
        dictation.composer.cancel()
        idle()
        assertEquals(0, dictation.running)
        idle(3_000)
        assertEquals(VoicePhase.IDLE, dictation.phase)
        assertEquals(0.0, dictation.elapsed, 0.0)

        dictation.composer.start()
        idle(1_300)
        assertEquals("A new recording starts from zero", 1.0, dictation.elapsed, 0.0)
        dictation.registry.stopActive()
        idle()
        assertEquals(VoicePhase.IDLE, dictation.phase)
        assertEquals(0, dictation.running)
    }

    @Test
    fun p2_102_retryFromThePillCountsAgain() {
        val dictation = Dictation()
        dictation.transcriber.failRecord = true
        dictation.composer.start()
        dictation.composer.detach()
        idle()
        assertEquals(VoicePhase.ERROR, dictation.phase)
        dictation.transcriber.failRecord = false
        dictation.registry.retryActive()
        idle(2_300)
        assertEquals(VoicePhase.RECORDING, dictation.phase)
        assertEquals(2.0, dictation.elapsed, 0.0)
        assertEquals(1, dictation.running)
    }

    @Test
    fun p2_102_theComposerBarShowsTheTimeCounting() {
        val dictation = Dictation()
        val root = render {
            VoiceInputBar(
                ownerKey = "thread:7",
                draft = dictation.draft,
                onSend = null,
                transcriber = dictation.transcriber,
                registry = dictation.registry,
            )
        }
        click(root, "Start dictation")
        assertTrue("0:00" in labels(root))
        idle(2_100)
        assertTrue("Clock stuck: \${labels(root)}", "0:02" in labels(root))
        click(root, "Cancel dictation")
        assertFalse(labels(root).any { it.startsWith("0:0") })
    }

    @Test
    fun p2_102_recordingClockTicksWhileRecordingAndStopsOnFinish() {
        val dictation = Dictation()
        dictation.composer.start()
        idle()
        assertEquals(VoicePhase.RECORDING, dictation.phase)
        assertEquals(0.0, dictation.elapsed, 0.0)

        idle(3_100)
        assertEquals(3.0, dictation.elapsed, 0.0)

        dictation.composer.detach()
        idle(2_000)
        assertEquals("The clock keeps running off screen", 5.0, dictation.elapsed, 0.0)

        dictation.transcriber.holdTranscript = true
        dictation.registry.stopActive()
        idle(4_000)
        assertEquals(VoicePhase.TRANSCRIBING, dictation.phase)
        assertEquals("The clock stops with the recording", 5.0, dictation.elapsed, 0.0)
    }

    // Harness.

    /** A call that ends with its scope closes the socket on a background thread. */
    private fun awaitClosed(socket: Socket) =
        assertTrue("The socket stayed open", socket.closing.await(10, TimeUnit.SECONDS))

    private val lifecycle = object : LifecycleOwner {
        val registry = LifecycleRegistry(this)
        override val lifecycle: Lifecycle get() = registry
    }

    private fun store(): LiveVoiceCallStore {
        lifecycle.registry.currentState = Lifecycle.State.RESUMED
        return LiveVoiceCallStore(appLifecycle = { lifecycle.registry }).also { cleanups.addLast(it::end) }
    }

    private fun target(id: String) = LiveVoiceCallTarget("env-1", "thread:$id", "Release notes")

    private fun caption(index: Int, text: String): JSONObject = JSONObject()
        .put("kind", "caption").put("turnId", "t$index").put("segmentId", "s$index").put("utteranceId", "u$index")
        .put("role", if (index % 2 == 0) "user" else "assistant").put("op", "final").put("rev", 1).put("text", text)

    private fun playing(): JSONObject = JSONObject()
        .put("kind", "phase").put("turnId", "t1").put("input", "listening").put("output", "playing").put("outputGeneration", "gen-1")

    private fun idle(ms: Long = 250) = shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(ms))

    private fun work(
        jobId: String = "job-1",
        revision: Int = 1,
        state: String,
        title: String = "thread.send:queue",
        summary: String? = null,
        requestId: String? = if (state == "needs_confirmation") "req-1" else null,
        actions: List<String> = if (state == "needs_confirmation") listOf("approve", "decline") else emptyList(),
        activity: String? = null,
        threadLabel: String? = null,
    ): JSONObject = JSONObject()
        .put("jobId", jobId).put("revision", revision).put("state", state)
        .put("targetRef", "thread:thr_1").put("title", title)
        .put("actions", JSONArray(actions))
        .put(
            "links",
            JSONArray().apply {
                threadLabel?.let { put(JSONObject().put("kind", "thread").put("targetRef", "thread:thr_1").put("label", it)) }
            },
        )
        .apply {
            summary?.let { put("summary", it) }
            requestId?.let { put("requestId", it) }
            activity?.let { put("activity", it) }
        }

    private fun startedCall() = Call().apply { start() }

    private inner class Call(val scope: CoroutineScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)) {
        val sockets = mutableListOf<Socket>()
        val audio = Audio()
        private val wire = LiveVoiceV2WireClient(Http(), object : LiveVoiceWebSocketTransport {
            override suspend fun connect(path: String): LiveVoiceWebSocketConnection = Socket().also { sockets += it }
        })
        private val byok = LiveVoiceV2ByokStore(MemorySecretStore())
        val holder = LiveVoiceV2StateHolder(
            wireClient = wire,
            byokStore = byok,
            audioBridge = audio,
            scope = scope,
            baseReconnectDelayMs = 200L,
        )
        val controller = HostBackedLiveVoiceSessionController("thread:thr_1", wire, byok, scope, holder)
        val socket get() = sockets.last()

        init {
            cleanups.addLast {
                holder.dispose()
                scope.cancel()
            }
        }

        fun start() {
            holder.start("thread:thr_1", LiveV2Offer.GeminiPcm(LiveV2AudioFormat.PCM16, 16_000))
            idle()
            assertEquals(LiveVoiceV2SessionState.LISTENING, holder.state.value.sessionState)
        }

        fun emit(seq: Int, payload: JSONObject, kind: String = "work") {
            val n = sockets.size
            val frame = JSONObject().put("v", 2).put("sessionId", "sess_$n").put("epoch", "ep_$n")
                .put("seq", seq).put("scopeRevision", 1).put("payload", if (payload.has("kind")) payload else payload.put("kind", kind))
            assertTrue(socket.frames.tryEmit(LiveVoiceWsFrame.Text(frame.toString())))
            idle()
        }

        fun card(jobId: String): LiveVoiceWorkCard = holder.state.value.workCards.first { it.work.jobId == jobId }

        fun controls(of: Socket = socket): List<JSONObject> = of.sent.map(::JSONObject)

        fun decisions(requestId: String, of: Socket = socket): List<Boolean> = controls(of)
            .filter { it.getString("kind") == "decide" && it.getJSONObject("args").getString("requestId") == requestId }
            .map { it.getJSONObject("args").getBoolean("approve") }

        @Composable
        fun Overlay() {
            val snap by holder.state.collectAsStateWithLifecycle()
            LiveVoiceV2Overlay(snap, {}, {}, {}, {}, {}, {}, { _, _ -> }, {})
        }
    }

    private class Socket : LiveVoiceWebSocketConnection {
        val frames = MutableSharedFlow<LiveVoiceWsFrame>(extraBufferCapacity = 32)
        val sent = mutableListOf<String>()
        var accepts = true
        val closing = CountDownLatch(1)
        val closed get() = closing.count == 0L
        override val incomingFrames: Flow<LiveVoiceWsFrame> = frames
        override suspend fun sendText(payload: String): Boolean {
            if (accepts) sent += payload
            return accepts
        }
        override suspend fun sendAudio(pcm16Bytes: ByteArray): Boolean = true
        override suspend fun close(code: Int, reason: String) {
            closing.countDown()
        }
    }

    private class Audio : LiveVoiceAudioBridge {
        val played = mutableListOf<ByteArray>()
        var cuts = 0
        var releases = 0
        override fun startCapture(sampleRateHz: Int, onPcmChunk: (ByteArray, Float) -> Unit): Boolean = true
        override fun setCaptureMuted(muted: Boolean) = Unit
        override fun stopCapture() = Unit
        override fun playAudioChunk(pcm16Bytes: ByteArray) {
            played += pcm16Bytes
        }
        override fun cutPlayback() {
            cuts++
        }
        override fun releaseAll() {
            releases++
        }
    }

    private class Http : LiveVoiceHttpTransport {
        private var sessions = 0
        private val features =
            """"canType":true,"canSaveSummary":false,"workScopes":["thread"],"playbackFeedback":true,"observations":[]"""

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
        val transcriber = Transcriber()
        val draft = Draft("thread:7")
        private val clockScope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
        val running get() = clockScope.coroutineContext.job.children.count { it.isActive }
        val composer = VoiceComposerController(
            ownerKey = "thread:7",
            draft = draft,
            transcriber = transcriber,
            locale = "en",
            registry = registry,
            clock = VoiceRecordingClock(clockScope),
        )
        val phase get() = registry.snapshot.value.state.phase
        val elapsed get() = registry.snapshot.value.state.elapsedSeconds

        init {
            composer.attach()
            cleanups.addLast {
                registry.dispose()
                scope.cancel()
                clockScope.cancel()
            }
        }
    }

    private class Draft(private val owner: String) : VoiceDraftBinding {
        private var text = "Hello"
        override fun capture() = VoiceDraftSnapshot(ownerKey = owner, text = text, selectionStart = text.length, selectionEnd = text.length, revision = 0L)
        override fun commit(text: String, caret: Int) {
            this.text = text
        }
    }

    private class Transcriber : VoiceTranscriber {
        var holdTranscript = false
        var failRecord = false
        override suspend fun requestPermission() = VoicePermission(granted = true, canAskAgain = true)
        override suspend fun prepare(locale: String) = Unit
        override suspend fun record(forDurationSeconds: Int) {
            check(!failRecord) { "mic busy" }
        }
        override suspend fun stop(): String = "rec://1"
        override suspend fun transcribe(uri: String, locale: String): String {
            if (holdTranscript) kotlinx.coroutines.awaitCancellation()
            return "done"
        }
        override fun release(uri: String?) = Unit
    }

    private fun render(content: @Composable () -> Unit): RootForTest {
        val controller: ActivityController<ComponentActivity> = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        cleanups.addLast { controller.pause().stop().destroy() }
        lateinit var root: RootForTest
        controller.get().setContent {
            root = LocalView.current as RootForTest
            GoatNativeTheme(darkTheme = true) { Box(Modifier.fillMaxSize()) { content() } }
        }
        idle()
        return root
    }

    private fun nodes(root: RootForTest): List<SemanticsNode> {
        // Nothing draws in Robolectric, and lazy rows only compose during a layout pass.
        repeat(3) {
            root.measureAndLayoutForTest()
            idle(50)
        }
        fun walk(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::walk)
        return walk(root.semanticsOwner.rootSemanticsNode)
    }

    private fun SemanticsNode.names(): List<String> =
        config.getOrNull(SemanticsProperties.Text)?.map { it.text }.orEmpty() +
            config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

    private fun labels(root: RootForTest): List<String> = nodes(root).flatMap { it.names() }

    private fun button(root: RootForTest, label: String): SemanticsNode = nodes(root).first {
        label in it.names() && it.config.getOrNull(SemanticsActions.OnClick) != null
    }

    private fun isEnabled(root: RootForTest, label: String): Boolean =
        button(root, label).config.getOrNull(SemanticsProperties.Disabled) == null

    private fun click(root: RootForTest, label: String) {
        assertTrue("$label must be enabled", isEnabled(root, label))
        button(root, label).config[SemanticsActions.OnClick].action?.invoke()
        idle()
    }
}
