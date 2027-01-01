package si.goat.mobile

import android.app.Application
import android.net.Uri
import android.os.SystemClock
import android.view.InputDevice
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.collectAsState
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.SoftwareKeyboardController
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import java.io.ByteArrayInputStream
import java.io.File
import java.time.ZoneOffset
import java.util.Locale
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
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
import org.robolectric.RuntimeEnvironment
import org.robolectric.android.controller.ActivityController
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowChoreographer
import org.robolectric.shadows.ShadowDialog
import org.robolectric.shadows.ShadowLooper
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.ffi.NativeOutboxEntryRecord
import si.goat.mobile.core.ffi.NativeOutboxKind
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.chat.GoatBotChatScreen
import si.goat.mobile.features.bots.chat.GoatBotChatRow
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotProactiveBriefingItem
import si.goat.mobile.features.bots.chat.GoatBotScrollAnchor
import si.goat.mobile.features.bots.chat.GoatBotStepsOpenState
import si.goat.mobile.features.bots.chat.GoatBotTimeline
import si.goat.mobile.features.bots.chat.GoatBotTranscript
import si.goat.mobile.features.bots.chat.GoatBotTranscriptState
import si.goat.mobile.features.bots.chat.GoatBotUserAttachment
import si.goat.mobile.features.bots.chat.GoatBotViewModelHolder
import si.goat.mobile.features.bots.chat.canReturnToComposer
import si.goat.mobile.features.bots.chat.goatBotQueueCalls
import si.goat.mobile.features.bots.chat.goatBotRichContentScope
import si.goat.mobile.features.bots.pool.BotHostStatus
import si.goat.mobile.features.bots.pool.BotHostStatusStore
import si.goat.mobile.features.bots.pool.BotPoolBrain
import si.goat.mobile.features.bots.pool.botHomeMoveTarget
import si.goat.mobile.features.bots.proactive.BotProactiveController
import si.goat.mobile.features.bots.work.BotPastedImages
import si.goat.mobile.features.bots.work.BotWorkLiveStore
import si.goat.mobile.features.bots.work.promptWasCut
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.notes.NoteLinkedThreadCard
import si.goat.mobile.features.notes.NoteOutboxRow
import si.goat.mobile.features.notes.NoteStatus
import si.goat.mobile.features.notes.NoteSummaryItem
import si.goat.mobile.features.notes.NoteThreadLink
import si.goat.mobile.features.notes.NotesDestination
import si.goat.mobile.features.notes.NotesEnvironmentAccess
import si.goat.mobile.features.notes.NotesFeedSnapshot
import si.goat.mobile.features.notes.NotesOutboxRegistry
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.ServerQueueAndHoldStore
import si.goat.mobile.features.threads.ThreadCardStateStore
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.testsupport.LinkedSecretStore
import si.goat.mobile.testsupport.pairedHostStore

/** Beta .22 lane A2: bot Home, bot chat, relayed Hub bots and notes. Tests drive the shipped screens over the live client. */
@OptIn(ExperimentalComposeUiApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h900dp", application = Application::class)
class Beta22BotsAndNotesTest {
    private val previousLocale: Locale = Locale.getDefault()
    private val bridge = FakeNativeClientBridge()
    private val native = DispatchedAckBridge(bridge)
    private var pairing: LinkedSecretStore? = null
    private var socketId = "sock-1"
    private val lines = JSONArray()
    private val workRows = JSONArray()
    private var answers: (FakeNativeClientBridge.SentRpc) -> Pair<Boolean, String>? = { null }
    private var keyboardHides = 0
    private lateinit var client: LiveGoatCoreClient
    private lateinit var viewModel: GoatBotFullViewModel
    private var controller: ActivityController<ComponentActivity>? = null

    private val keyboard = object : SoftwareKeyboardController {
        override fun show() = Unit
        override fun hide() { keyboardHides += 1 }
    }

    @Before
    fun setUp() {
        Locale.setDefault(Locale.US)
        // A pending animation must advance with the test clock, not loop forever inside idle().
        ShadowChoreographer.setPaused(true)
        ShadowChoreographer.setFrameDelay(java.time.Duration.ofMillis(16))
    }

    @After
    fun tearDown() {
        controller?.pause()?.stop()?.destroy()
        BotWorkLiveStore.publish("env-1", "goat", null)
        BotHostStatusStore.clear("env-1")
        ServerQueueAndHoldStore.clearAllForTests()
        ShadowLooper.idleMainLooper()
        Locale.setDefault(previousLocale)
    }

    // ---- harness ----

    /**
     * Like the native outbox (outbox_delivery/dispatch.rs), it hands out only the oldest message of each thread, holds the
     * later ones back behind a failed one, and takes an ack only for a message it handed out.
     */
    private class DispatchedAckBridge(private val fake: FakeNativeClientBridge) : NativeClientBridge by fake {
        private val dispatched = HashSet<String>()

        override fun takeReadyOutboxEntries(environmentId: String, socketGeneration: Long, nowMs: Long, maxEntries: Int): List<NativeOutboxEntryRecord> =
            fake.listOutboxEntries(environmentId).distinctBy { it.threadId }.filter { it.status == OutboxStatus.QUEUED }.take(maxEntries)
                .onEach { dispatched += it.clientRequestId }

        override fun ackOutboxDelivered(clientRequestId: String, nowMs: Long) {
            if (clientRequestId in dispatched) fake.ackOutboxDelivered(clientRequestId, nowMs)
        }
    }

    private fun idle(count: Int = 12) = repeat(count) {
        ShadowLooper.idleMainLooper(16, TimeUnit.MILLISECONDS)
        if (controller != null) roots().forEach { it.measureAndLayoutForTest() }
    }

    private fun roots(): List<ViewRootForTest> {
        val found = LinkedHashSet<ViewRootForTest>()
        fun walk(view: View) {
            if (view is ViewRootForTest) found.add(view)
            if (view is ViewGroup) for (i in 0 until view.childCount) walk(view.getChildAt(i))
        }
        walk(controller!!.get().window.decorView)
        ShadowDialog.getShownDialogs().filter { it.isShowing }.mapNotNull { it.window?.decorView }.forEach(::walk)
        return found.toList()
    }

    private fun nodes(): List<SemanticsNode> = roots().flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false) }

    private fun SemanticsNode.labels(): List<String> = config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
        config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

    private fun texts(): List<String> = nodes().flatMap { it.labels() }

    private fun shows(part: String) = texts().any { part in it }

    private fun tap(label: String) {
        var node: SemanticsNode? = nodes().lastOrNull { label in it.labels() }
        assertNotNull("No '$label' on screen; saw ${texts()}", node)
        while (node != null && node.config.getOrNull(SemanticsActions.OnClick) == null) node = node.parent
        assertNotNull("'$label' has no click action", node)
        node!!.config[SemanticsActions.OnClick].action!!.invoke()
        idle()
    }

    private fun type(text: String) {
        nodes().last { it.config.getOrNull(SemanticsActions.SetText) != null }
            .config[SemanticsActions.SetText].action!!.invoke(AnnotatedString(text))
        idle()
    }

    private fun sent(method: String) = bridge.sentRpcs.filter { it.method == method }.map { JSONObject(it.paramsJson) }

    private fun answer(req: FakeNativeClientBridge.SentRpc): Pair<Boolean, String> = answers(req) ?: when (req.method) {
        "read_page" -> true to JSONObject().put("lines", lines).put("hasMore", false).toString()
        "list_bot_work" -> true to JSONObject().put("botWork", workRows).toString()
        else -> true to "{}"
    }

    private fun emit(frame: JSONObject) {
        bridge.emitInboundFrame("env-1", socketId, frame.toString())
        idle()
    }

    private fun hostStatus(change: JSONObject.() -> Unit) = emit(JSONObject().put("type", "host_status").put("contractsVersion", 2).apply(change))

    private fun connect() {
        bridge.rpcResponder = ::answer
        client = LiveGoatCoreClient(PenChannel.DEV, native, pairing, Dispatchers.Main.immediate)
        if (pairing != null) socketId = bridge.openedManagedSockets.last().second.socketId
        emit(JSONObject().put("type", "phone_hello").put("environmentId", "env-1"))
        val bot = JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT Bot").put("sessionThreadId", "thr-bot")
        emit(JSONObject().put("type", "bot_changed").put("subId", "cards-1").put("bot", bot))
        emit(JSONObject().put("type", "cards_caught_up").put("subId", "cards-1"))
    }

    private fun openChat(before: () -> Unit = {}) {
        connect()
        before()
        viewModel = GoatBotViewModelHolder().forBot(client, "goat", "env-1")
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().also { controller = it }.get()
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry(), onUnregisteredRoute = {})
        activity.setContent {
            GoatNativeTheme {
                CompositionLocalProvider(LocalSoftwareKeyboardController provides keyboard) {
                    GoatBotChatScreen(
                        viewModel = viewModel,
                        onBack = {},
                        onOpenArtifact = null,
                        canOpenThread = { _, _ -> true },
                        onOpenThread = { _, threadId -> openedThreads += threadId },
                        richContentScope = goatBotRichContentScope(client, null, navigator, viewModel),
                    )
                }
            }
        }
        idle(24)
    }

    private val openedThreads = mutableListOf<String>()

    private fun openHome() {
        viewModel.openHomeSheet()
        idle(30)
    }

    private fun work(key: String, state: String) = JSONObject().put("workKey", key).put("title", key).put("state", state).put("since", SINCE)

    private fun line(seq: Int, type: String) = JSONObject().put("v", 1).put("seq", seq).put("at", "2026-12-22T00:%02d:00Z".format(seq)).put("type", type)

    private fun reply(seq: Int, text: String) = line(seq, "item.completed").put("runId", "run-$seq")
        .put("item", JSONObject().put("id", "msg-$seq").put("type", "assistant_message").put("text", text))

    private fun pushLine(line: JSONObject) = emit(JSONObject().put("type", "thread_event").put("threadId", "thr-bot").put("line", line))

    // ---- B1: Home work fold ----

    @Test
    fun b1_homeCapsActiveRowsKeepsThreeWaitingAndRevealsTwentyMore() {
        repeat(30) { workRows.put(work("run-%02d".format(it), "working")) }
        repeat(5) { workRows.put(work("ask-%02d".format(it), "waiting_for_you")) }
        openChat()
        openHome()
        fun rows(prefix: String) = texts().filter { it.matches(Regex("$prefix-\\d\\d")) }.distinct().size
        assertEquals("Six active rows, three of them waiting", 3 to 3, rows("run") to rows("ask"))
        tap("Show more (29)")
        assertEquals("The first tap shows twenty rows", 20, rows("run") + rows("ask"))
        tap("Show more (15)")
        assertEquals(35, rows("run") + rows("ask"))
        tap("Show less")
        assertEquals(6, rows("run") + rows("ask"))
    }

    @Test
    fun b2_workWaitingForAUsageResetIsNotWaitingForAnAnswer() {
        workRows.put(work("limited", "waiting_reset")).put(work("asks", "waiting_for_you"))
        openChat()
        openHome()
        assertTrue("Only one row waits for the person: ${texts()}", shows("1 waiting for your answer"))
        assertTrue("limited" in texts())
    }

    // ---- IA1: keyboard and scroll ----

    private fun touch(action: Int, x: Float, y: Float, at: Long, down: Long) {
        val event = MotionEvent.obtain(down, at, action, x, y, 0).apply { source = InputDevice.SOURCE_TOUCHSCREEN }
        controller!!.get().window.decorView.dispatchTouchEvent(event)
        event.recycle()
        ShadowLooper.idleMainLooper()
    }

    private fun gesture(node: SemanticsNode, holdMs: Long = 40, dy: Float = 0f) {
        val center = node.boundsInWindow.center
        val down = SystemClock.uptimeMillis()
        touch(MotionEvent.ACTION_DOWN, center.x, center.y, down, down)
        if (dy != 0f) for (step in 1..4) touch(MotionEvent.ACTION_MOVE, center.x, center.y + dy * step / 4, down + step * 10, down)
        ShadowLooper.idleMainLooper(holdMs, TimeUnit.MILLISECONDS)
        touch(MotionEvent.ACTION_UP, center.x, center.y + dy, down + holdMs, down)
        idle()
    }

    private fun feed() = nodes().first { it.config.getOrNull(SemanticsActions.ScrollToIndex) != null }

    @Test
    fun ia101_aTapOrDragOnTheChatClosesTheKeyboardAndKeepsTheDraft() {
        lines.put(reply(2, "Hello there"))
        openChat()
        type("안녕하")
        val message = nodes().last { node -> node.labels().any { "Hello there" in it } }
        gesture(message)
        assertEquals("A tap closes the keyboard once", 1, keyboardHides)
        gesture(feed(), dy = 160f)
        assertEquals("A drag closes it", 2, keyboardHides)
        gesture(message, holdMs = 900)
        assertEquals("A long press selects text and leaves the keyboard", 2, keyboardHides)
        assertEquals("안녕하", viewModel.uiState.value.composerText)
    }

    private fun paragraphTop() = nodes().first { node -> node.labels().any { "Paragraph 1 " in it } }.positionInRoot.y

    /** Beta .23 folds long replies: open this one and go back to its end, where the reader starts. */
    private fun openLongReply() {
        tap("Show more")
        feed().config[SemanticsActions.ScrollToIndex].action!!.invoke(0)
        idle(24)
    }

    private fun longReply() = (1..160).joinToString("\n\n") { "Paragraph $it of a long reply" }

    @Test
    fun ia103_aReaderInsideALongReplyIsNotPulledDownByANewMessage() {
        lines.put(reply(2, longReply()))
        openChat()
        openLongReply()
        val end = paragraphTop()
        gesture(feed(), dy = 700f)
        idle(80)
        val reading = paragraphTop()
        assertTrue("The reader scrolled up: $end to $reading", reading > end + 500f)
        pushLine(reply(3, "A newer message"))
        idle(20)
        assertEquals("The reader stays where they were", reading, paragraphTop(), 2f)
    }

    @Test
    fun ia103_aReaderInsideAStreamingReplyKeepsTheirPlaceWhileItGrowsAndWhenItSettles() {
        val stream = MutableStateFlow<GoatBotEntry.Bot?>(GoatBotEntry.Bot("streaming-t", longReply(), 2L))
        val transcript = MutableStateFlow(GoatBotTranscriptState(hasStreaming = true, streamingId = "streaming-t"))
        showTranscript(transcript, stream)
        val end = paragraphTop()
        gesture(feed(), dy = 700f)
        idle(80)
        val reading = paragraphTop()
        assertTrue("The reader scrolled up: $end to $reading", reading > end + 300f)
        stream.value = GoatBotEntry.Bot("streaming-t", longReply() + "\n\nOne more\n\nAnd another", 2L)
        idle(20)
        assertEquals("New text below does not push the reader", reading, paragraphTop(), 2f)
        val settled = listOf(GoatBotEntry.Bot("msg-2", stream.value!!.text, 2L))
        transcript.value = GoatBotTranscriptState(settledRows = GoatBotTimeline.build(settled, ZoneOffset.UTC, 3L, Locale.US))
        stream.value = null
        idle(20)
        assertEquals("Settling does not move the reader", reading, paragraphTop(), 2f)
    }

    @Test
    fun ia103_settlingAboveAWaitingMessageKeepsTheReadersPlace() {
        val stream = MutableStateFlow<GoatBotEntry.Bot?>(GoatBotEntry.Bot("streaming-t", longReply(), 2L))
        val transcript = MutableStateFlow(GoatBotTranscriptState(hasStreaming = true, streamingId = "streaming-t"))
        showTranscript(transcript, stream)
        gesture(feed(), dy = 700f)
        idle(80)
        val reading = paragraphTop()
        val settled = listOf(
            GoatBotEntry.Bot("msg-2", stream.value!!.text, 2L),
            GoatBotEntry.User("outbox-1", "Next one", 3L, GoatBotDelivery.QUEUED),
        )
        transcript.value = GoatBotTranscriptState(settledRows = GoatBotTimeline.build(settled, ZoneOffset.UTC, 4L, Locale.US))
        stream.value = null
        idle(20)
        assertEquals(reading, paragraphTop(), 2f)
    }

    @Test
    fun ia103_aRestoredPlaceInsideTheChatIsNotTakenForTheEnd() {
        assertFalse(GoatBotScrollAnchor(LazyListState(0, 400)).followsNewest)
        assertFalse(GoatBotScrollAnchor(LazyListState(5, 0)).followsNewest)
        assertTrue(GoatBotScrollAnchor(LazyListState()).followsNewest)
    }

    @Test
    fun ia103_someoneAtTheNewestEndFollowsNewMessages() {
        lines.put(reply(2, longReply()))
        openChat()
        openLongReply()
        val end = paragraphTop()
        pushLine(reply(3, "A newer message"))
        idle(20)
        assertTrue("The new message comes into view", paragraphTop() < end)
    }

    private fun showTranscript(transcript: MutableStateFlow<GoatBotTranscriptState>, stream: MutableStateFlow<GoatBotEntry.Bot?>) {
        val steps = GoatBotStepsOpenState()
        show {
            GoatBotTranscript(
                transcript = transcript.collectAsState().value, streamingFlow = stream, botName = "GOAT Bot", focusedEntryId = null,
                onLoadOlderHistory = {}, loadAvatarImage = null, onOpenArtifact = null, onAnswer = { _, _ -> }, onAnswerFreeform = { _, _ -> }, onAnswerForm = { _, _ -> },
                onRespond = { _, _ -> }, onResolve = { _, _ -> }, onRetryMessage = {}, onEditMessage = {}, onDiscardMessage = {},
                onRecordVisit = {}, stepsOpenState = steps, conversationKey = "c",
            )
        }
    }

    // ---- Pasted images (IC-14) ----

    private val app: Application get() = RuntimeEnvironment.getApplication()

    private fun paste(name: String): File {
        val source = Uri.parse("content://clipboard.test/$name.png")
        shadowOf(app.contentResolver).registerInputStream(source, ByteArrayInputStream(name.toByteArray()))
        val pasted = kotlinx.coroutines.runBlocking { BotPastedImages.copy(app, source) }
        return File(pasted!!.file.path!!)
    }

    @Test
    fun ic14_clearingTheCachesKeepsAnUnsentPastedImage() {
        val image = paste("unsent")
        app.cacheDir.deleteRecursively()
        assertTrue("Clear caches destroyed an unsent image: $image", image.isFile)
        assertEquals("unsent", image.readText())
    }

    @Test
    fun ic14_anotherPasteKeepsAnOlderImageStillInTheDraftAndDropsLeftovers() {
        val image = paste("draft")
        val leftover = File(image.parentFile, "from-an-earlier-run.png").apply { writeText("old") }
        val twoDaysAgo = System.currentTimeMillis() - 48 * 60 * 60 * 1000L
        assertTrue(image.setLastModified(twoDaysAgo) && leftover.setLastModified(twoDaysAgo))
        paste("next")
        assertTrue("The draft may still hold this image", image.isFile)
        assertFalse(leftover.exists())
    }

    // ---- Approval choices, routines ----

    private fun approval(options: JSONArray?) = line(7, "request.opened").put("requestId", "req-1").put("kind", "approval")
        .put("summary", "Run ls").put("context", "ls -la").put("runId", "run-1").put("itemId", "item-1")
        .put("item", JSONObject().put("requestKind", "command").put("prompt", "ls -la").apply { options?.let { put("options", it) } })

    private fun approvalLabels() = viewModel.uiState.value.snapshot!!.entries.filterIsInstance<GoatBotEntry.Approval>()
        .single().request.effectiveOptions.map { it.id to it.label }

    @Test
    fun b1g2_theApprovalCardOffersOnlyTheRequestsChoices() {
        lines.put(approval(JSONArray().put(JSONObject().put("decision", "accept").put("label", "Allow once")).put(JSONObject().put("decision", "decline").put("label", "No"))))
        openChat()
        assertEquals(listOf("accept" to "Allow once", "decline" to "No"), approvalLabels())
    }

    @Test
    fun b1g2_aRequestWithoutChoicesNeverOffersASessionGrant() {
        lines.put(approval(null))
        openChat()
        assertEquals(listOf("accept", "decline"), approvalLabels().map { it.first })
    }

    @Test
    fun a7_aFailedRoutineListSaysSoAndCanBeRetried() {
        answers = { if (it.method == "list_scheduled_tasks") false to "Scheduler is down" else null }
        openChat()
        openHome()
        assertTrue("The failure must show: ${texts()}", shows("Couldn’t load routines"))
        assertFalse("A failure is not an empty list", shows("No routines yet"))
        answers = { null }
        val before = sent("list_scheduled_tasks").size
        tap("Try again")
        assertTrue(sent("list_scheduled_tasks").size > before)
        idle(20)
        assertFalse(shows("Couldn’t load routines"))
    }

    @Test
    fun a15_aRoutineWhoseRunsCouldNotBeReadSaysSo() {
        val task = JSONObject().put("scheduledTaskId", "r1").put("title", "Morning check").put("prompt", "Check").put("enabled", true)
            .put("schedule", JSONObject().put("type", "interval").put("everyMs", 3_600_000)).put("recentRunsIncomplete", true)
        answers = { if (it.method == "list_scheduled_tasks") true to JSONObject().put("scheduledTasks", JSONArray().put(task)).toString() else null }
        openChat()
        openHome()
        assertTrue("The gap must show: ${texts()}", shows("Morning check") && shows("Couldn’t read runs"))
    }

    @Test
    fun b3_aRequestCutByTheHostIsRecognised() {
        assertFalse(promptWasCut(null) || promptWasCut("x".repeat(3_999)))
        assertTrue(promptWasCut("x".repeat(4_000)))
        assertFalse("Emoji are one character to the host", promptWasCut("\uD83D\uDE00".repeat(2_000)))
    }

    @Test
    fun b6_aDraftReplyWhoseCheckFailedCanBeCheckedAgain() {
        connect()
        val controller = BotProactiveController(client.goatBotFull("goat", "env-1"), kotlinx.coroutines.MainScope(), { 0L }, ZoneOffset.UTC) {}
        answers = { if (it.method == "proactive_action") false to "busy" else null }
        controller.openReview(GoatBotProactiveBriefingItem("i1", "PR", "", draftId = "d1"), emptyList())
        idle()
        assertTrue(controller.state.value.review!!.needsCheck)
        answers = { null }
        val before = sent("proactive_action").size
        controller.checkAgain()
        idle()
        assertEquals("The host is asked for the approval again", before + 1, sent("proactive_action").size)
    }

    // ---- Stall dock, Automatic Hub ----

    private fun stalled() {
        lines.put(
            line(5, "user.notified").put("kind", "notice").put("source", "watchdog").put("text", "Nightly looks stuck")
                .put("stall", JSONObject().put("threadId", "thr-w1").put("runId", "run-w1").put("lastActivityAt", SINCE)),
        )
        workRows.put(work("nightly", "no_progress").put("threadId", "thr-w1").put("title", "Nightly indexer"))
    }

    @Test
    fun b4_aHostWithoutTheFencedStopOffersOpenTaskAndOneWithoutAlertsOffersNothing() {
        stalled()
        openChat { hostStatus { put("botStallAlerts", true) } }
        assertTrue("Keep waiting" in texts())
        assertFalse("This host cannot stop the exact run", "Stop run" in texts())
        tap("Open task")
        assertEquals(listOf("thr-w1"), openedThreads)
        hostStatus { put("botStallAlerts", false) }
        assertFalse("Keep waiting" in texts())
    }

    @Test
    fun b4g2_automaticHubModeShowsWhoAnswersWithoutAPicker() {
        openChat {
            hostStatus {
                put("poolBrain", JSONObject().put("machine", "env-1").put("primary", "env-1").put("answering", "env-1"))
                put("poolOwner", owner("env-1"))
            }
        }
        openHome()
        assertTrue("Who answers stays visible: ${texts()}", shows("Answering now"))
        assertFalse("The host refuses pool_primary_set here", shows("Choose the primary computer"))
    }

    @Test
    fun b5_anOfflineHomeMovesToAConnectedComputerOfItsPool() {
        fun status(primary: String, hub: Boolean = false) =
            BotHostStatus(BotPoolBrain(machine = "env-b", primary = primary), automaticHub = hub)
        val hosts = notesWorkspace().hosts
        assertEquals("env-b", botHomeMoveTarget("env-a", hosts, mapOf("env-b" to status("env-a")))?.nodeId)
        assertNull("Another Pool", botHomeMoveTarget("env-a", hosts, mapOf("env-b" to status("env-x"))))
        assertNull("The Hub decides itself", botHomeMoveTarget("env-a", hosts, mapOf("env-b" to status("env-a", hub = true))))
        assertNull("Offline", botHomeMoveTarget("env-a", hosts.map { it.copy(isOnline = false) }, mapOf("env-b" to status("env-a"))))
    }

    // ---- Relayed Hub bots (phone_roster.rs) ----

    private fun owner(node: String) = JSONObject().put("clusterId", "cls-1").put("generation", "2").put("rosterRevision", "4")
        .put("nodeId", node).put("phase", "ready").put("roster", JSONObject().put("goat", "goat").put("helper", "helper"))

    private fun relayedService(botId: String): si.goat.mobile.features.bots.chat.GoatBotFullService {
        connect()
        hostStatus {
            put("poolOwner", owner("hub-remote"))
            put("poolMain", JSONObject().put("nodeId", "hub-remote").put("botId", "goat"))
        }
        val bots = JSONArray()
            .put(JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT Bot").put("sessionThreadId", "thr-hub"))
            .put(JSONObject().put("botId", "helper").put("role", "member").put("name", "Helper").put("sessionThreadId", "thr-helper"))
        answers = { req ->
            when (req.method) {
                "list_bots" -> true to JSONObject().put("bots", bots).toString()
                "bot_chat_tab" -> true to JSONObject().put("threadId", "thr-new").toString()
                else -> null
            }
        }
        return client.goatBotFull(botId, "hub-remote")
    }

    private fun <T> run(call: suspend () -> T): T = kotlinx.coroutines.runBlocking(Dispatchers.Main.immediate) { call() }.also { idle() }

    @Test
    fun a13_relayedHubBotsClearTheirSessionResetMemoryAndSwitchTabs() {
        val service = relayedService("goat")
        val snapshot = (run { service.loadSnapshot() } as M4CResult.Success).value
        assertTrue(snapshot.canResetSession && snapshot.canResetBotMemory && snapshot.chatTabsSupported)
        assertTrue(run { service.resetSession() } is M4CResult.Success)
        assertTrue(run { service.resetBotMemory() } is M4CResult.Success)
        assertTrue(run { service.openNewChat() } is M4CResult.Success)
        for (method in listOf("clear_session", "reset_bot_memory", "bot_chat_tab")) {
            val params = sent(method).single()
            assertEquals("$method goes to the Hub", "hub-remote", params.getJSONObject("machine").getString("nodeId"))
        }
        assertEquals("2", sent("reset_bot_memory").single().getJSONObject("expectedPoolOwner").getString("generation"))
        assertEquals("4", sent("bot_chat_tab").single().getJSONObject("expectedPoolOwner").getString("rosterRevision"))
    }

    @Test
    fun a12_aRelayedMemberIsNotEditedFromATrimmedProfile() {
        val snapshot = (run { relayedService("helper").loadSnapshot() } as M4CResult.Success).value
        assertTrue(snapshot.isMember)
        assertFalse("The Hub relay sends no instructions and refuses every profile edit", snapshot.canEditBot)
    }

    // ---- TS-03, TS-05: steer and queued state ----

    @Test
    fun ts05_aMessageHeldByTheHostReadsQueuedAndCanBeCancelled() {
        lines.put(line(2, "run.started").put("runId", "run-1"))
        lines.put(line(3, "input.accepted").put("inputId", "inp-1").put("text", "Later please").put("mode", "followup"))
        openChat()
        val entry = viewModel.uiState.value.snapshot!!.entries.filterIsInstance<GoatBotEntry.User>().single { it.text == "Later please" }
        assertEquals(GoatBotDelivery.QUEUED, entry.delivery)
        viewModel.discardMessage(entry.id)
        idle(20)
        assertEquals("inp-1", sent("cancel_queued").single().getString("inputId"))
        assertTrue(viewModel.uiState.value.snapshot!!.entries.none { it.id == entry.id })
    }

    @Test
    fun ts03_whileTheBotWorksAMessageSteersOrWaitsAsChosen() {
        lines.put(line(2, "run.started").put("runId", "run-1"))
        openChat()
        type("Use the other branch")
        tap("Steer")
        viewModel.send()
        idle(20)
        assertEquals("steer", sent("send_input").last().getString("mode"))
        type("And then the docs")
        tap("Queue")
        viewModel.send()
        idle(20)
        assertEquals("followup", sent("send_input").last().getString("mode"))
    }

    @Test
    fun ts04_messagesWaitingForTheTurnShowAndTheFirstCanSteer() {
        lines.put(line(2, "run.started").put("runId", "run-1"))
        lines.put(line(3, "input.accepted").put("inputId", "inp-1").put("text", "Later please").put("mode", "followup"))
        openChat()
        assertTrue("The queue must show: ${texts()}", shows("Messages waiting for this turn: 1"))
        tap("Steer, Later please")
        assertTrue("The first message steers: ${bridge.sentRpcs.map { it.method }}", bridge.sentRpcs.any { "inp-1" in it.paramsJson })
    }

    @Test
    fun ts04_theBotRowOffersSteerOnlyWhenTheTurnTakesIt() {
        lines.put(line(2, "run.started").put("runId", "run-1"))
        lines.put(line(3, "input.accepted").put("inputId", "inp-1").put("text", "Later please").put("mode", "followup"))
        openChat()
        assertTrue("Steer, Later please" in texts())
        ThreadCardStateStore.recordCard("env-1::thr-bot", JSONObject().put("id", "thr-bot").put("canPromoteToSteer", false))
        idle(20)
        assertTrue("The queue still shows: ${texts()}", shows("Messages waiting for this turn: 1"))
        assertFalse("Steer, Later please" in texts())
        ThreadCardStateStore.remove("env-1::thr-bot")
    }

    @Test
    fun ts06_aMessageWrittenOfflineSurvivesAnAppKillAndGoesOutOnce() {
        writeOffline("Do this when you are back")
        val kept = bridge.outbox.single()
        assertEquals("Do this when you are back", JSONObject(kept.payloadJson).getString("text"))
        assertEquals("", viewModel.uiState.value.composerText)
        val row = viewModel.uiState.value.snapshot!!.entries.filterIsInstance<GoatBotEntry.User>().single()
        assertEquals(GoatBotDelivery.QUEUED, row.delivery)
        assertTrue("Its row says that it waits", viewModel.uiState.value.rows.filterIsInstance<GoatBotChatRow.Item>().single().showReceipt)
        assertFalse("Nothing says it a second time", shows("Unsent messages"))
        // The app dies. Only the native outbox is left, and the next process reads it.
        restartClient()
        idle(40)
        val sends = bridge.sentRpcs.filter { it.method == "send_input" && "Do this when you are back" in it.paramsJson }
        assertTrue("The next run of the app sends it", sends.isNotEmpty())
        assertEquals("Every attempt has the same id, so the host takes it once", setOf(kept.clientRequestId), sends.map { it.clientRequestId }.toSet())
        assertTrue(bridge.outbox.isEmpty())
    }

    @Test
    fun ts06_aRowSeenWaitingDuringTheSendIsNotWaitingAfterIt() {
        openChat()
        answers = { req ->
            // Another refresh can read the outbox while the host still answers.
            if (req.method == "send_input") client.runtime.refreshOutboxSnapshots()
            null
        }
        type("Quick one")
        viewModel.send()
        idle(20)
        val row = viewModel.uiState.value.snapshot!!.entries.filterIsInstance<GoatBotEntry.User>().single()
        assertEquals("Quick one" to GoatBotDelivery.SENT, row.text to row.delivery)
    }

    @Test
    fun ts06_aDeliveredMessageLeavesTheOutbox() {
        openChat()
        type("Hello")
        viewModel.send()
        idle(20)
        assertEquals(1, sent("send_input").size)
        assertTrue("A message left behind is sent again after a reconnect: ${bridge.outbox}", bridge.outbox.isEmpty())
        assertEquals(GoatBotDelivery.SENT, viewModel.uiState.value.snapshot!!.entries.filterIsInstance<GoatBotEntry.User>().single().delivery)
    }

    @Test
    fun ts06_messagesTheConnectedComputerDidNotAnswerAreTriedAgainInOrder() {
        var answering = false
        val taken = mutableListOf<String>()
        answers = { req ->
            if (req.method == "send_input") {
                check(answering) { "No answer" }
                taken += JSONObject(req.paramsJson).getString("text")
            }
            null
        }
        openChat()
        for (message in listOf("First", "Second")) {
            type(message)
            viewModel.send()
            idle(10)
        }
        assertEquals(2, bridge.outbox.size)
        assertEquals("", viewModel.uiState.value.composerText)
        answering = true
        idle(300)
        assertEquals(listOf("First", "Second"), taken)
        assertTrue(bridge.outbox.isEmpty())
    }

    private fun writeOffline(vararg messages: String) {
        pairing = pairedHostStore("env-1")
        openChat()
        bridge.emitChange(NativeClientChange(
            kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = "env-1", socketId = socketId,
            connected = false, attachmentEpoch = 1L, closeCode = 1006, revision = 2L,
        ))
        idle(20)
        val offline = viewModel.uiState.value.snapshot!!
        assertTrue(!offline.isOnline && offline.canQueueOffline)
        for (message in messages) {
            type(message)
            viewModel.send()
            idle(20)
        }
        assertTrue(sentTexts().isEmpty())
        assertEquals(messages.toList(), bridge.outbox.map { JSONObject(it.payloadJson).getString("text") })
    }

    private fun restartClient() {
        controller!!.pause().stop().destroy()
        controller = null
        connect()
    }

    private fun sentTexts() = sent("send_input").map { it.getString("text") }

    @Test
    fun ts06_everyMessageWrittenOfflineGoesOutInOrderWithoutOpeningTheChat() {
        writeOffline("One", "Two", "Three")
        restartClient()
        hostStatus { }
        idle(60)
        assertEquals(listOf("One", "Two", "Three"), sentTexts())
        assertTrue(bridge.outbox.isEmpty())
    }

    @Test
    fun ts06_discardingAFailedMessageLetsTheNextOnesGo() {
        openChat()
        bridge.enqueueOutboxMessage(
            "outbox-old", "crq-old", "env-1", "thr-bot", JSONObject().put("threadId", "thr-bot").put("text", "Old").toString(), 1L, NativeOutboxKind.THREAD_MESSAGE,
        )
        bridge.recordOutboxFailure("crq-old", 1L, "No", permanent = true, nowMs = 1L)
        type("New")
        viewModel.send()
        idle(20)
        assertEquals("The failed message holds the next one back", emptyList<String>(), sentTexts())
        viewModel.discardMessage("outbox-old")
        idle(60)
        assertEquals(listOf("New"), sentTexts())
    }

    @Test
    fun ts06_aMessageCancelledBeforeItsTurnNeverReadsSent() {
        openChat()
        val pass = client.runtime.frames.threadModels.delivery("env-1")
        assertTrue("Another pass over the outbox runs", pass.tryLock())
        type("Never mind")
        viewModel.send()
        idle(10)
        assertEquals(CoreActionResult.Accepted, run { goatBotQueueCalls(client).cancel("env-1::thr-bot", bridge.outbox.single().entryId) })
        pass.unlock()
        idle(20)
        assertEquals(emptyList<String>(), sentTexts())
        assertTrue("It must not read Sent: ${viewModel.uiState.value.snapshot!!.entries}", viewModel.uiState.value.snapshot!!.entries.none { it is GoatBotEntry.User })
    }

    @Test
    fun ts06_aDeliveredMessageCannotBeTakenBack() {
        openChat()
        val calls = goatBotQueueCalls(client)
        assertTrue(run { calls.cancel("env-1::thr-bot", "outbox-gone") } is CoreActionResult.Rejected)
    }

    @Test
    fun ts06_aRefusedMessageStaysInTheComposerAndLeavesTheOutbox() {
        answers = { if (it.method == "send_input") false to "No" else null }
        openChat()
        type("Hello")
        viewModel.send()
        idle(20)
        assertEquals("Hello", viewModel.uiState.value.composerText)
        assertNotNull(viewModel.uiState.value.actionErrorMessage)
        assertTrue(bridge.outbox.isEmpty())
    }

    @Test
    fun ts05_editIsNotOfferedWhereItWouldDropFiles() {
        val file = GoatBotUserAttachment("a1", "photo.png", "image/png", "1 KB", true, 1_024L)
        fun row(id: String, delivery: GoatBotDelivery, files: List<GoatBotUserAttachment> = emptyList()) =
            GoatBotEntry.User(id, "Hi", 1L, delivery, attachments = files).canReturnToComposer
        assertTrue(row("outbox-1", GoatBotDelivery.QUEUED) && row("m1", GoatBotDelivery.FAILED))
        assertTrue("The host changes the text of a message it holds and keeps its files", row("inp-1", GoatBotDelivery.QUEUED, listOf(file)))
        assertFalse(row("outbox-1", GoatBotDelivery.QUEUED, listOf(file)) || row("m1", GoatBotDelivery.FAILED, listOf(file)))
    }

    @Test
    fun ts06_anUnsentMessageCanBeTakenBack() {
        writeOffline("Never mind")
        viewModel.discardMessage(bridge.outbox.single().entryId)
        idle(20)
        assertTrue("A cancelled message must not go out later", bridge.outbox.isEmpty())
        assertFalse(shows("Never mind"))
    }

    /** An effect's delay runs on real time here, so the test waits for the text it ends with. */
    private fun waitFor(part: String) {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(30)
        while (!shows(part) && System.nanoTime() < deadline) {
            Thread.sleep(50) // discipline-allow: test-fixed-sleep polls with a deadline, because an effect delay runs on real time here
            idle(2)
        }
        assertTrue("'$part' never showed: ${texts()}", shows(part))
    }

    @Test
    fun ts07_aStopTheComputerDoesNotActOnSaysSo() {
        lines.put(line(2, "run.started").put("runId", "run-1"))
        openChat()
        viewModel.stopActiveRun()
        idle(20)
        assertFalse("A normal stop is quiet", shows("Asked env-1 to stop"))
        waitFor("Asked env-1 to stop")
        assertTrue("The wait must show: ${texts()}", shows("Asked env-1 to stop"))
        waitFor("env-1 isn’t responding")
        val before = sent("stop_thread").size
        tap("Stop again")
        assertEquals(before + 1, sent("stop_thread").size)
    }

    // ---- Notes ----

    private class NotesHost(private val listed: () -> List<NoteSummaryItem>) : GoatCoreClient by PreviewGoatCoreClient() {
        val state = MutableStateFlow(notesWorkspace())
        val drafts = linkedMapOf<String, NoteOutboxRow>()
        var feedReads = 0
        override val workspace get() = state
        override suspend fun loadNotesEnvironmentAccess(environmentId: String): CoreValueResult<NotesEnvironmentAccess> =
            CoreValueResult.Success(NotesEnvironmentAccess(canWrite = true, connected = true, knownEnvironment = true))
        override suspend fun loadNotesFeed(environmentId: String): CoreValueResult<NotesFeedSnapshot> {
            feedReads += 1
            return CoreValueResult.Success(NotesFeedSnapshot(listed()))
        }
        override suspend fun listNoteOutboxRows(environmentId: String?): CoreValueResult<List<NoteOutboxRow>> = CoreValueResult.Success(drafts.values.toList())
        override suspend fun saveNoteOutboxRow(row: NoteOutboxRow): CoreValueResult<Unit> = CoreValueResult.Success(Unit).also { drafts[row.path] = row }
        override suspend fun removeNoteOutboxRow(environmentId: String, path: String): CoreValueResult<Unit> =
            CoreValueResult.Success(Unit).also { drafts.remove(path) }
    }

    private fun show(content: @androidx.compose.runtime.Composable () -> Unit) {
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().also { controller = it }.get()
        activity.setContent {
            GoatNativeTheme {
                CompositionLocalProvider(LocalGoatNavigator provides GoatNavigator(GoatNavigationState(), GoatDestinationRegistry()), content = content)
            }
        }
        idle(24)
    }

    @Test
    fun n2_aNoteDeliveredFromTheOutboxStaysInTheList() {
        var onHub = emptyList<NoteSummaryItem>()
        val host = NotesHost { onHub }
        host.drafts["plan.md"] = NoteOutboxRow("env-a", "plan.md", "# Offline plan", NoteStatus.IDEA, null, 10L)
        show { NotesDestination(host) }
        assertTrue("Offline plan" in texts())
        val reads = host.feedReads
        onHub = listOf(NoteSummaryItem(path = "plan.md", folder = null, title = "Offline plan", status = NoteStatus.IDEA, revision = "r1", updatedAt = "2026-12-22T00:00:00Z"))
        host.drafts.clear()
        run { NotesOutboxRegistry.controllerFor(host).discard("env-a", "plan.md", 10L) }
        idle(24)
        assertTrue("The list is read again after a delivery", host.feedReads > reads)
        assertTrue("The new note must not vanish: ${texts()}", "Offline plan" in texts())
    }

    @Test
    fun n3_anOnlineHubStaysOnlineWhileTheActiveMachineIsAway() {
        val host = NotesHost { emptyList() }
        host.state.value = notesWorkspace().copy(isOffline = true)
        show { NotesDestination(host) }
        assertFalse("The flag describes another machine: ${texts()}", shows("offline") || shows("Offline"))
    }

    @Test
    fun n1_linkedThreadsResolveHostScopedIdsAndRefuseAnAmbiguousName() {
        val threads = listOf(ThreadSummary("env-a::thr-9", "Ship the beta", "goat", "Studio", "now", environmentId = "env-a"))
        show {
            NoteLinkedThreadCard("env-a", NoteThreadLink("thr-9"), notesWorkspace().hosts, threads)
        }
        assertTrue("The title must resolve: ${texts()}", shows("Ship the beta"))
        controller!!.pause().stop().destroy()
        val twins = notesWorkspace().hosts.map { it.copy(name = "Studio") }
        show {
            NoteLinkedThreadCard("env-b", NoteThreadLink("thr-9", host = "Studio"), twins, threads)
        }
        assertFalse("Two machines share this name, so neither is guessed", shows("Ship the beta"))
    }

    private companion object {
        const val SINCE = "2026-12-22T00:00:00Z"

        fun notesWorkspace(): WorkspaceSnapshot = PreviewGoatCoreClient().workspace.value.copy(
            isOffline = false,
            hosts = listOf("env-a" to "Studio", "env-b" to "Mini").map { (id, name) ->
                HostConnectionSummary(id, name, ConnectionRouteKind.PEN_RELAY, "", isActive = id == "env-a", isOnline = true)
            },
        )
    }
}
