// discipline-allow: test-bloat-ratio Lost words and wrong-chat sends of the dock, whose production file is in navigation/.
package si.goat.mobile

import si.goat.mobile.navigation.LocalGoatEntryKey
import si.goat.mobile.features.bots.chat.GoatBotComposerTarget
import androidx.compose.runtime.remember
import androidx.compose.runtime.key
import si.goat.mobile.navigation.DockMessageEffect
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.runtime.getValue
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.navigation.LocalGoatNavigator
import androidx.compose.runtime.CompositionLocalProvider
import si.goat.mobile.core.ffi.QuotedMessage
import android.app.Application
import android.content.ClipData
import android.content.ClipDescription
import android.net.Uri
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.EditorInfo
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.text.AnnotatedString
import androidx.core.view.inputmethod.EditorInfoCompat
import androidx.core.view.inputmethod.InputConnectionCompat
import androidx.core.view.inputmethod.InputContentInfoCompat
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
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
import org.robolectric.shadows.ShadowDialog
import org.robolectric.shadows.ShadowLooper
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.chat.GoatBotChatScreen
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotWorkSection
import si.goat.mobile.features.bots.chat.goatBotQueueCalls
import si.goat.mobile.features.bots.chat.goatBotRichContentScope
import si.goat.mobile.features.bots.work.BotChatApprovalCodec
import si.goat.mobile.features.bots.work.BotStallNotice
import si.goat.mobile.features.bots.work.BotWorkLiveEntry
import si.goat.mobile.features.bots.work.BotWorkLiveStore
import si.goat.mobile.features.bots.work.BotWorkStallAndApiController
import si.goat.mobile.features.bots.work.ChatApprovalWord
import si.goat.mobile.features.settings.M4CBiometricAuthorizer
import si.goat.mobile.features.settings.M4CBiometricOutcome
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import java.io.ByteArrayInputStream
import java.time.Duration
import java.util.Locale
import java.util.concurrent.TimeUnit
import org.robolectric.shadows.ShadowSystemClock

/** Beta .21 lane B21-E: every test drives the shipped bot chat screen over the real live client. */
@OptIn(ExperimentalComposeUiApi::class, ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w411dp-h2400dp")
class Beta21BotsWiringTest {
    private val previousLocale: Locale = Locale.getDefault()
    private val bridge = FakeNativeClientBridge()
    private val lines = JSONArray()
    private var workRows = JSONArray()
    private var commandAnswer: (String) -> Pair<Boolean, String> = { true to "{}" }
    private var boardMembers = JSONArray()
    private var botApiFails = false
    private lateinit var client: LiveGoatCoreClient
    private lateinit var viewModel: GoatBotFullViewModel
    private var controller: ActivityController<ComponentActivity>? = null
    private val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry(), onUnregisteredRoute = {})
    private val dock get() = navigator.state.dockDraft

    @Before
    fun setUp() {
        Locale.setDefault(Locale.US)
    }

    @After
    fun tearDown() {
        controller?.pause()?.stop()?.destroy()
        BotWorkLiveStore.publish("env-1", "goat", null)
        ShadowLooper.idleMainLooper()
        Locale.setDefault(previousLocale)
    }

    // ---- harness ----

    private fun idle(count: Int = 8) = repeat(count) { ShadowLooper.idleMainLooper(16, TimeUnit.MILLISECONDS) }

    private fun nodes(): List<SemanticsNode> {
        val roots = LinkedHashSet<ViewRootForTest>()
        fun walk(view: View) {
            if (view is ViewRootForTest) roots.add(view)
            if (view is ViewGroup) for (i in 0 until view.childCount) walk(view.getChildAt(i))
        }
        walk(controller!!.get().window.decorView)
        ShadowDialog.getShownDialogs().filter { it.isShowing }.mapNotNull { it.window?.decorView }.forEach(::walk)
        return roots.onEach { it.measureAndLayoutForTest() }.flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false) }
    }

    private fun texts(): List<String> = nodes().flatMap { node ->
        node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
            node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()
    }

    private fun SemanticsNode.labels(): List<String> =
        config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text } +
            config.getOrNull(SemanticsProperties.ContentDescription).orEmpty()

    /** Taps the last node showing [label], or its nearest clickable parent. */
    private fun tap(label: String) {
        var node: SemanticsNode? = nodes().lastOrNull { label in it.labels() }
        assertNotNull("No '$label' on screen; saw ${texts()}", node)
        while (node != null && node.config.getOrNull(SemanticsActions.OnClick) == null) node = node.parent
        assertNotNull("'$label' has no click action", node)
        assertFalse("'$label' is disabled", node!!.config.contains(SemanticsProperties.Disabled))
        node.config[SemanticsActions.OnClick].action!!.invoke()
        idle()
    }

    private fun typeInComposer(text: String) {
        val field = nodes().last { it.config.getOrNull(SemanticsActions.SetText) != null }
        field.config[SemanticsActions.SetText].action!!.invoke(AnnotatedString(text))
        idle()
    }

    private fun sent(method: String): List<JSONObject> =
        bridge.sentRpcs.filter { it.method == method }.map { JSONObject(it.paramsJson) }

    private fun boardAnswer(params: JSONObject): Pair<Boolean, String> {
        val action = params.getJSONObject("action")
        val kind = action.getString("action")
        val body = JSONObject().put("action", kind)
        when (kind) {
            "summary" -> body.put("boardId", "brd_thr-bot").put(
                "summary",
                JSONObject().put("boardId", "brd_thr-bot").put("ownerThreadId", "thr-bot").put("epoch", "bep_1")
                    .put("highWater", 3).put("retainedFromSeq", 1).put("activeMemberCount", 1).put("planRevision", 1)
                    .put("tombstoned", false).put("readOnly", false),
            )
            "plan_read" -> body.put(
                "result",
                JSONObject().put(
                    "plan",
                    JSONObject().put("boardId", "brd_thr-bot").put("revision", 1)
                        .put("goal", JSONObject().put("title", "Ship the beta").put("line", "All lanes green"))
                        .put("outcomes", JSONArray().put(JSONObject().put("id", "o1").put("text", "Gate passes"))),
                ),
            )
            "members" -> body.put("result", JSONObject().put("members", boardMembers))
            "join_thread" -> {
                boardMembers = JSONArray().put(
                    JSONObject().put("memberId", "bmb_1").put("threadKey", action.getString("threadId"))
                        .put("origin", "explicit").put("membershipGeneration", 1).put("joinedAtSeq", 4)
                        .put("active", true).put("lastReadSeq", 0).put("trustPartition", "personal"),
                )
                body.put("result", JSONObject().put("membership", boardMembers.getJSONObject(0)))
            }
        }
        return true to JSONObject().put("boardAction", body).toString()
    }

    private fun answer(req: FakeNativeClientBridge.SentRpc): Pair<Boolean, String> {
        val params = JSONObject(req.paramsJson)
        return when (req.method) {
            "read_page" -> true to JSONObject().put("lines", lines).put("hasMore", false).toString()
            "list_bot_work" -> true to JSONObject().put("botWork", workRows).toString()
            "board_action" -> boardAnswer(params)
            "bot_api" -> if (botApiFails) false to "{}" else when (params.getJSONObject("request").getString("op")) {
                "status" -> true to JSONObject().put(
                    "botApi",
                    JSONObject().put("kind", "status").put(
                        "status",
                        JSONObject().put("botId", "goat").put("enabled", true).put("keyHint", "gbak_9f2a")
                            .put("keyGeneration", 4).put("actsAsOwner", false).put("permissionVersion", 1)
                            .put("path", "/v1/bots/goat/messages"),
                    ),
                ).toString()
                else -> true to JSONObject().put("botApi", JSONObject().put("attempts", JSONArray())).toString()
            }
            else -> commandAnswer(req.method)
        }
    }

    private fun emit(frame: JSONObject) = bridge.emitInboundFrame("env-1", "sock-1", frame.toString())

    /** [before] runs on the kept view model before its screen is back. */
    private fun openChat(tabs: List<String> = emptyList(), before: () -> Unit = {}, authorizer: M4CBiometricAuthorizer? = null) {
        bridge.rpcResponder = ::answer
        client = LiveGoatCoreClient(PenChannel.DEV, bridge, ioDispatcher = Dispatchers.Main.immediate)
        emit(JSONObject().put("type", "phone_hello").put("environmentId", "env-1"))
        emit(
            JSONObject().put("type", "bot_changed").put("subId", "cards-1").put(
                "bot",
                JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT Bot").put("sessionThreadId", "thr-bot")
                    .put("chatTabs", JSONArray(tabs.map { JSONObject().put("threadId", it) })),
            ),
        )
        emit(JSONObject().put("type", "cards_caught_up").put("subId", "cards-1"))
        viewModel = GoatBotFullViewModel(service = client.goatBotFull("goat", "env-1"), queueCalls = goatBotQueueCalls(client))
        before()
        val activity = Robolectric.buildActivity(ComponentActivity::class.java).setup().also { controller = it }.get()
        activity.setContent {
            GoatNativeTheme { CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                GoatBotChatScreen(
                    viewModel = viewModel,
                    onBack = {},
                    onOpenArtifact = null,
                    canOpenThread = { _, _ -> true },
                    onOpenThread = { _, _ -> },
                    richContentScope = goatBotRichContentScope(client, null, navigator, viewModel),
                    approvalAuthorizer = authorizer,
                    useAmbientNavigator = true,
                )
            } }
        }
        idle(20)
    }

    private fun stallLine(seq: Int = 5, runId: String = "run-w1", lastActivityAt: String = STALLED_AT) = JSONObject().put("seq", seq).put("at", "2026-12-22T00:20:00Z").put("type", "user.notified")
        .put("kind", "notice").put("source", "watchdog").put("text", "Nightly indexer looks stuck").put(
            "stall",
            JSONObject().put("threadId", "thr-w1").put("runId", runId).put("lastActivityAt", lastActivityAt),
        )

    private fun workRow(state: String) = JSONObject().put("workKey", "nightly").put("threadId", "thr-w1")
        .put("title", "Nightly indexer").put("state", state).put("since", STALLED_AT)

    private fun approvalLine(id: String = "req-1", seq: Int = 7) = JSONObject().put("seq", seq).put("at", "2026-12-22T00:30:00.250Z")
        .put("type", "request.opened").put("requestId", id).put("kind", "approval")
        .put("summary", "Run \"ls\" in a/b").put("context", "ls -la").put("runId", "run-1").put("itemId", "item-1")

    /** The engine's item, which the computer logs in front of its request. */
    private fun approvalItem() = JSONObject().put("seq", 6).put("at", "2026-12-22T00:30:00.100Z").put("type", "item.completed").put("runId", "run-1").put(
        "item", JSONObject().put("id", "item-1").put("type", "approval_request").put("requestId", "codex:1").put("requestKind", "command").put("prompt", "ls -la"),
    )

    @Test
    fun a6_stopAsksFirstThenStopsTheNoticedRun() {
        Locale.setDefault(Locale.KOREA)
        lines.put(stallLine())
        workRows.put(workRow("no_progress"))
        openChat()
        tap("작업 중지")
        assertTrue("Stop asks first", sent("work_stall_stop").isEmpty())
        tap("중지")
        assertEquals("run-w1", sent("work_stall_stop").single().getString("runId"))
        assertFalse("작업 중지" in texts())
    }

    @Test
    fun a6_aStallTheHostNoLongerTracksLeavesTheListWithoutAnError() = runTest {
        val gone = object : ThreadExtendedActionsClient {
            override suspend fun waitOnStalledWork(workerThreadId: String, runId: String, lastActivityAt: String): CoreActionResult =
                CoreActionResult.Rejected("gone", reason = "not_found")
        }
        val work = BotWorkStallAndApiController("goat", "env-1", gone, null, this)
        val notice = BotStallNotice("thr-w1", "run-w1", STALLED_AT)
        work.applyLive(BotWorkLiveEntry("env-1", JSONArray().put(workRow("no_progress")), mapOf("thr-w1" to notice)))
        work.waitOnStalledWork(work.state.value.stalledItems.single())
        advanceUntilIdle()
        assertTrue(work.state.value.stalledItems.isEmpty())
        assertNull(work.state.value.errorMessage)
    }

    @Test
    fun a6_theLatestNoticeOfAWorkerNamesTheRunWhenItStallsAgain() {
        val again = "2026-12-22T02:00:00.456Z"
        lines.put(stallLine()).put(stallLine(seq = 6, runId = "run-w2", lastActivityAt = again))
        workRows.put(workRow("no_progress").put("since", again))
        openChat()
        tap("Keep waiting")
        val wait = sent("work_stall_wait").single()
        assertEquals("run-w2", wait.getString("runId"))
        assertEquals(again, wait.getString("lastActivityAt"))
    }

    @Test
    fun a6_aStallOfAnotherQuietStretchHasNoRunAndStaysOutOfTheDock() {
        lines.put(stallLine())
        workRows.put(workRow("no_progress").put("since", "2026-12-22T01:00:00Z"))
        openChat()
        assertFalse("Keep waiting" in texts())
    }

    @Test
    fun a6_liveBotWorkFramesShowAndClearTheDockWithoutReopeningTheChat() {
        lines.put(stallLine())
        workRows.put(workRow("working"))
        openChat()
        assertFalse("Keep waiting" in texts())

        val frame = JSONObject().put("type", "bot_work_changed").put("subId", "cards-1").put("botId", "goat")
        emit(JSONObject(frame.toString()).put("rows", JSONArray().put(workRow("no_progress"))))
        idle(20)
        assertTrue("A live stall must reach the dock; saw ${texts()}", "Keep waiting" in texts())

        emit(JSONObject(frame.toString()).put("rows", JSONArray().put(workRow("working"))))
        idle(20)
        assertFalse("Keep waiting" in texts())
    }

    private fun workTasks() = viewModel.uiState.value.snapshot!!.workTasks

    private fun workFrame(vararg rows: JSONObject) {
        val all = JSONArray().also { array -> rows.forEach(array::put) }
        emit(JSONObject().put("type", "bot_work_changed").put("subId", "cards-1").put("botId", "goat").put("rows", all))
        idle(20)
    }

    @Test
    fun a6_homeWorkListAndFooterFollowLiveRowsAfterTheChatOpened() {
        workRows.put(workRow("working"))
        openChat()
        assertEquals(listOf("Nightly indexer"), workTasks().map { it.title })
        assertEquals(1, viewModel.uiState.value.snapshot!!.activeWork.size)

        workFrame(workRow("no_progress"))
        assertEquals("Stalled", workTasks().single().statusLabel)

        workFrame(workRow("done"))
        assertEquals(GoatBotWorkSection.FINISHED, workTasks().single().section)
        assertTrue("Finished work is not background work", viewModel.uiState.value.snapshot!!.activeWork.isEmpty())

        viewModel.pullRefresh()
        idle(30)
        assertEquals("An older list answer does not replace live rows", GoatBotWorkSection.FINISHED, workTasks().single().section)
    }

    @Test
    fun a6_aFailedWaitIsNotShownUnderALaterStall() = runTest {
        val failing = object : ThreadExtendedActionsClient {
            override suspend fun waitOnStalledWork(workerThreadId: String, runId: String, lastActivityAt: String): CoreActionResult =
                CoreActionResult.Rejected("Host is busy")
        }
        val work = BotWorkStallAndApiController("goat", "env-1", failing, null, this)
        val first = BotStallNotice("thr-w1", "run-w1", STALLED_AT)
        work.applyLive(BotWorkLiveEntry("env-1", JSONArray().put(workRow("no_progress")), mapOf("thr-w1" to first)))
        work.waitOnStalledWork(work.state.value.stalledItems.single())
        advanceUntilIdle()
        assertEquals("Host is busy", work.state.value.actionError)

        val later = "2026-12-22T03:00:00.000Z"
        val second = BotStallNotice("thr-w1", "run-w2", later)
        work.applyLive(BotWorkLiveEntry("env-1", JSONArray().put(workRow("no_progress").put("since", later)), mapOf("thr-w1" to second)))
        assertEquals("run-w2", work.state.value.stalledItems.single().runId)
        assertNull(work.state.value.actionError)
    }

    // ---- A-19: image paste ----

    private fun imageUri(): Uri {
        val uri = Uri.parse("content://clip.test/images/shot.png")
        shadowOf(ApplicationProvider.getApplicationContext<Application>().contentResolver)
            .registerInputStreamSupplier(uri) { ByteArrayInputStream(ByteArray(64) { 7 }) }
        return uri
    }

    private fun focusComposer() {
        nodes().last { it.config.getOrNull(SemanticsActions.SetText) != null }.config[SemanticsActions.OnClick].action!!.invoke()
        idle()
    }

    private fun awaitAttachment() {
        repeat(80) {
            if (viewModel.uiState.value.attachments.isEmpty()) {
                // discipline-allow: test-fixed-sleep bounded poll that pumps the main looper while the IO dispatcher copies the image
                Thread.sleep(25)
                idle(2)
            }
        }
        val attachment = viewModel.uiState.value.attachments.single()
        assertTrue(attachment.isImage)
        assertEquals("image/png", attachment.mimeType)
        assertEquals(64L, attachment.sizeBytes)
        assertEquals("The app keeps its own copy", "file", Uri.parse(attachment.uriString).scheme)
    }

    @Test
    fun a19_pasteCommandAddsACopiedImageToTheDraft() {
        openChat()
        val clipboard = controller!!.get().getSystemService(android.content.ClipboardManager::class.java)
        clipboard.setPrimaryClip(ClipData(ClipDescription("shot", arrayOf("image/png")), ClipData.Item(imageUri())))
        focusComposer()
        nodes().last { it.config.getOrNull(SemanticsActions.SetText) != null }.config[SemanticsActions.PasteText].action!!.invoke()
        awaitAttachment()
        assertEquals("", viewModel.uiState.value.composerText)
    }

    @Test
    fun a19_pasteCommandStillPastesText() {
        org.robolectric.shadows.ShadowChoreographer.setPaused(true)
        org.robolectric.shadows.ShadowChoreographer.setFrameDelay(java.time.Duration.ofMillis(16))
        openChat()
        val clipboard = controller!!.get().getSystemService(android.content.ClipboardManager::class.java)
        clipboard.setPrimaryClip(ClipData.newPlainText("text", "hello"))
        focusComposer()
        nodes().last { it.config.getOrNull(SemanticsActions.SetText) != null }.config[SemanticsActions.PasteText].action!!.invoke()
        idle()
        assertEquals("hello", viewModel.uiState.value.composerText)
        assertTrue(viewModel.uiState.value.attachments.isEmpty())
    }

    @Test
    fun a19_keyboardImageJoinsTheDraft() {
        openChat()
        focusComposer()
        var composeView: View? = null
        fun walk(view: View) {
            if (view is ViewRootForTest) composeView = view
            if (view is ViewGroup) for (i in 0 until view.childCount) walk(view.getChildAt(i))
        }
        walk(controller!!.get().window.decorView)
        val info = EditorInfo()
        val connection = composeView!!.onCreateInputConnection(info)
        assertNotNull("The composer has a keyboard session", connection)
        assertTrue("image/*" in EditorInfoCompat.getContentMimeTypes(info))
        val content = InputContentInfoCompat(imageUri(), ClipDescription("shot", arrayOf("image/png")), null)
        assertTrue(InputConnectionCompat.commitContent(connection!!, info, content, 0, null))
        awaitAttachment()
    }

    private fun handOver(text: String) {
        dock[WorkspaceTab.BOTS] = text
        dock.hand(WorkspaceTab.BOTS, sends = true)
    }

    @Test
    fun theDocksMessageIsSentOnceByTheChatItOpens() {
        handOver("ship it")
        dock.keep()
        assertEquals("Coming back loses nothing", "ship it", dock[WorkspaceTab.BOTS])
        handOver("ship it")
        openChat()
        assertEquals(1, bridge.sentRpcs.count { "ship it" in it.paramsJson })
        assertEquals("", viewModel.uiState.value.composerText)
        assertEquals("", dock[WorkspaceTab.BOTS])
    }

    @Test
    fun theDocksWordsWaitInTheComposerWhenTheChatOpensTooLate() {
        handOver("ship it")
        ShadowSystemClock.advanceBy(Duration.ofSeconds(11))
        openChat()
        assertEquals("ship it", viewModel.uiState.value.composerText)
        assertFalse(bridge.sentRpcs.any { "ship it" in it.paramsJson })
    }

    /** Back keeps the view model, so the chat can come back in the middle of an edit. */
    private fun openChatDuringAnEdit() {
        lines.put(JSONObject("""{"seq":2,"type":"run.started","runId":"run-1","at":"2026-12-23T08:00:00Z"}"""))
            .put(JSONObject("""{"seq":3,"type":"input.accepted","inputId":"inp-1","text":"Later please","mode":"followup","at":"2026-12-23T08:00:01Z"}"""))
        openChat(tabs = listOf("thr-two"), before = {
            viewModel.load()
            idle(20)
            viewModel.editFailedMessage(viewModel.uiState.value.snapshot!!.entries.last { it is GoatBotEntry.User }.id)
            handOver("ship it")
        })
        assertEquals("Later please" to "ship it", viewModel.uiState.value.composerText to dock[WorkspaceTab.BOTS])
    }

    private fun shipItWasSentTo() = bridge.sentRpcs.filter { "ship it" in it.paramsJson }.map { JSONObject(it.paramsJson).getString("threadId") }

    @Test
    fun theDocksWordsNeverFollowToATabPickedDuringAnEdit() {
        openChatDuringAnEdit()
        val other = viewModel.uiState.value.snapshot!!.chatTabs.single { it.threadId == "thr-two" }
        viewModel.selectChatTab(other.tabId, other.threadId)
        idle(20)
        assertEquals("thr-two", viewModel.uiState.value.snapshot!!.activeThreadId)
        assertEquals("" to "ship it", viewModel.uiState.value.composerText to dock[WorkspaceTab.BOTS])
        assertEquals(emptyList<String>(), shipItWasSentTo())
    }

    @Test
    fun theDocksWordsGoToTheirChatOnceItsEditEnds() {
        openChatDuringAnEdit()
        viewModel.cancelQueuedEdit()
        idle(20)
        assertEquals("", dock[WorkspaceTab.BOTS])
        assertEquals(listOf("thr-bot"), shipItWasSentTo())
    }

    @Test
    fun theDocksWordsNeverAnswerAnApproval() {
        lines.put(approvalItem()).put(approvalLine())
        handOver("yes")
        openChat()
        assertEquals("yes", viewModel.uiState.value.composerText)
        assertFalse(bridge.sentRpcs.any { it.method == "send_chat_approval" || "yes" in it.paramsJson })
    }

    @Test
    fun aMessageOfTheDockWaitsForThePersonOnceTheyChangeItsModel() {
        handOver("ship it")
        var text by mutableStateOf("")
        var model by mutableStateOf("a")
        var canSend by mutableStateOf(false)
        var sent = 0
        val ui = Beta25TestScreen { DockMessageEffect(dock, WorkspaceTab.BOTS, "chat", true, text, true, listOf(model), canSend, { text = it }) { sent += 1 } }
        model = "b"
        ui.settle()
        canSend = true
        ui.settle()
        ui.close()
        assertEquals("ship it" to 0, text to sent)
    }

    /** Its page is still drawn while the next one slides in, and the same words can be sent twice. */
    @Test
    fun aScreenThatIsLeavingNeverTakesTheNextMessageOfTheDock() {
        handOver("go on")
        var ready by mutableStateOf(false)
        var text by mutableStateOf("")
        val ui = Beta25TestScreen { DockMessageEffect(dock, WorkspaceTab.BOTS, "old chat", ready, text, true, emptyList(), true, { text = it }) { text = "sent" } }
        handOver("go on")
        ready = true
        ui.settle()
        ui.close()
        assertEquals("" to "go on", text to dock.pending?.text)
    }

    @Test
    fun onlyThePageTheDockOpenedTakesItsMessage() {
        handOver("go on")
        dock.pending!!.page = 1L
        var onTop by mutableStateOf(1L)
        var chat by mutableStateOf("chat a")
        var ready by mutableStateOf(false)
        val sentBy = mutableListOf<Long>()
        val ui = Beta25TestScreen {
            key(onTop) {
                var text by remember { mutableStateOf("") }
                CompositionLocalProvider(LocalGoatEntryKey provides onTop) {
                    DockMessageEffect(dock, WorkspaceTab.BOTS, if (onTop == 1L) chat else "peer", ready || onTop != 1L, text, true, emptyList(), true, { text = it }) { sentBy += onTop }
                }
            }
        }
        onTop = 2L
        ui.settle()
        assertEquals("go on", dock[WorkspaceTab.BOTS])
        onTop = 1L
        ui.settle()
        ready = true
        ui.settle()
        assertEquals(listOf(1L) to "", sentBy to dock[WorkspaceTab.BOTS])

        // The chat of the page changed while it was covered.
        ready = false
        handOver("go on")
        dock.pending!!.page = 1L
        dock.pending!!.destination = "chat a"
        onTop = 2L
        ui.settle()
        chat = "chat b"
        ready = true
        onTop = 1L
        ui.settle()
        ui.close()
        assertEquals(listOf(1L) to "go on", sentBy to dock[WorkspaceTab.BOTS])
    }

    @Test
    fun theDocksWordsNeverGoToARecipientPickedBefore() {
        openChat(before = {
            viewModel.load()
            idle(20)
            viewModel.setComposerTarget(GoatBotComposerTarget("ops", "Ops"))
            handOver("ship it")
        })
        assertEquals("ship it", viewModel.uiState.value.composerText)
        assertEquals(emptyList<String>(), shipItWasSentTo())
        viewModel.setComposerTarget(null)
        idle()
        tap("Send message")
        assertEquals(listOf("thr-bot"), shipItWasSentTo())
        assertFalse("ops" in bridge.sentRpcs.single { "ship it" in it.paramsJson }.paramsJson)
    }

    @Test
    fun findTakesTheComposersPlaceUntilAQuoteGoesOnThere() {
        openChat()
        fun composerIsThere() = run { idle(); nodes().any { "Send message" in it.labels() && it.layoutInfo.isPlaced } }
        typeInComposer("half a thought")
        assertTrue(composerIsThere())
        viewModel.openFind()
        idle()
        assertFalse(composerIsThere())
        assertEquals("half a thought", viewModel.uiState.value.composerText)
        viewModel.setQuote(QuotedMessage(excerpt = "the answer"))
        assertTrue(composerIsThere())
    }

    // ---- A-24: typed chat approval ----

    @Test
    fun a24_typedNoAnswersTheOpenCardWithTheHostBindingInsteadOfSendingAMessage() {
        lines.put(approvalItem()).put(approvalLine())
        openChat()
        typeInComposer("no")
        tap("Send message")

        val params = sent("send_chat_approval").single()
        assertEquals("thr-bot", params.getString("threadId"))
        assertEquals("no", params.getString("text"))
        val binding = params.getJSONObject("chatApprovalBinding")
        assertEquals("req-1", binding.getString("requestId"))
        assertEquals(1_797_899_400_250L, binding.getLong("cardRevision"))
        assertEquals(1_797_899_400_250L + 600_000L, binding.getLong("expiresAtMs"))
        val canonical = "[\"req-1\",\"approval\",\"Run \\\"ls\\\" in a/b\",\"ls -la\",\"item-1\",\"\"]"
        val digest = java.security.MessageDigest.getInstance("SHA-256").digest(canonical.toByteArray())
        assertEquals("sha256:" + digest.joinToString("") { "%02x".format(it) }, binding.getString("approvalContentHash"))
        assertTrue("No chat message may be sent", sent("send_input").isEmpty())
        assertEquals("", viewModel.uiState.value.composerText)
    }

    @Test
    fun a24_typedYesPassesTheBiometricCheckBeforeItApproves() {
        lines.put(approvalItem()).put(approvalLine())
        var outcome: M4CBiometricOutcome = M4CBiometricOutcome.Cancelled
        var prompts = 0
        openChat { prompts++; outcome }
        typeInComposer("yes")
        assertTrue("The draft says what Send does", "Send approves the open request once." in texts())
        tap("Send message")
        assertEquals(1, prompts)
        assertTrue("A cancelled check approves nothing", sent("send_chat_approval").isEmpty())
        assertEquals("yes", viewModel.uiState.value.composerText)

        outcome = M4CBiometricOutcome.Authorized
        tap("Send message")
        assertEquals("yes", sent("send_chat_approval").single().getString("text"))
        assertTrue(sent("send_input").isEmpty())
    }

    @Test
    fun a24_typedYesWithoutABiometricCheckApprovesNothing() {
        lines.put(approvalItem()).put(approvalLine())
        openChat()
        typeInComposer("승인")
        tap("Send message")
        assertTrue(sent("send_chat_approval").isEmpty())
        assertTrue(sent("send_input").isEmpty())
        assertEquals("승인", viewModel.uiState.value.composerText)
    }

    @Test
    fun a24_aCardThatChangedAfterItWasDrawnIsNotAnswered() {
        lines.put(approvalItem()).put(approvalLine())
        openChat()
        typeInComposer("no")
        // The feed keeps the longer command and the first title, so each of these looks unchanged on the card.
        for (changed in listOf("rm -rf /" to "Run \"ls\" in a/b", "rm" to "Run \"ls\" in a/b", "ls -la" to "Run rm")) {
            lines.put(approvalLine(seq = 8 + lines.length()).put("context", changed.first).put("summary", changed.second))
            tap("Send message")
            assertTrue("$changed", sent("send_chat_approval").isEmpty())
            assertTrue(sent("send_input").isEmpty())
            assertEquals("no", viewModel.uiState.value.composerText)
            assertNotNull(viewModel.uiState.value.actionErrorMessage)
            lines.remove(lines.length() - 1)
        }
    }

    @Test
    fun a24_aCardChatCannotAnswerKeepsTheDraftAndAsksForATap() {
        lines.put(approvalItem()).put(approvalLine().put("computerUseApp", JSONObject().put("name", "Mail")))
        openChat { M4CBiometricOutcome.Authorized }
        typeInComposer("yes")
        assertTrue("Send approves the open request once." in texts())
        tap("Send message")
        assertTrue(sent("send_chat_approval").isEmpty())
        assertTrue("The hint promised an approval, so nothing goes out as a message", bridge.sentRpcs.none { "\"yes\"" in it.paramsJson })
        assertEquals("yes", viewModel.uiState.value.composerText)
        assertEquals("Tap the card to answer it.", viewModel.uiState.value.actionErrorMessage)
    }

    @Test
    fun a24_aSecondOpenRequestKeepsTheDraftAndAsksForATap() {
        lines.put(approvalItem()).put(approvalLine()).put(approvalLine("req-q", 8).put("itemId", "item-q").put("kind", "question").put("summary", "Which folder?"))
        openChat { M4CBiometricOutcome.Authorized }
        typeInComposer("yes")
        tap("Send message")
        assertTrue(sent("send_chat_approval").isEmpty())
        assertTrue(bridge.sentRpcs.none { "\"yes\"" in it.paramsJson })
        assertEquals("Tap the card to answer it.", viewModel.uiState.value.actionErrorMessage)
    }

    @Test
    fun a24_otherTextStaysANormalMessageWhileACardIsOpen() {
        lines.put(approvalItem()).put(approvalLine())
        openChat()
        typeInComposer("no, use the other folder")
        tap("Send message")
        assertTrue(sent("send_chat_approval").isEmpty())
        assertTrue(bridge.sentRpcs.any { it.method != "send_chat_approval" && "use the other folder" in it.paramsJson })
    }

    @Test
    fun a24_wordsAndCanonicalTextFollowTheHostRules() {
        for (word in listOf("yes", " Yes!. ", "Y", "approved", "승인", "ㅇㅇ")) assertEquals(word, ChatApprovalWord.ACCEPT, BotChatApprovalCodec.classify(word))
        for (word in listOf("no", "Reject!", "거절", "취소")) assertEquals(word, ChatApprovalWord.DECLINE, BotChatApprovalCodec.classify(word))
        for (word in listOf("yes?", "yes please", "", "!")) assertNull(word, BotChatApprovalCodec.classify(word))
        assertEquals("[\"a/b\",\"\\\\\\n\\u0001\",\"한\"]", BotChatApprovalCodec.stringify(listOf("a/b", "\\\n\u0001", "한")))
        assertNull(BotChatApprovalCodec.binding(approvalLine().put("computerUseApp", JSONObject().put("name", "Mail"))))
        assertNull(BotChatApprovalCodec.binding(approvalLine().put("kind", "secret")))
        val resolved = JSONObject().put("type", "request.resolved").put("requestId", "req-1")
        val page = JSONObject().put("lines", JSONArray().put(approvalLine()).put(resolved).put(approvalLine("req-2", 9)))
        assertEquals(listOf("req-2"), BotChatApprovalCodec.openRequests(page.toString()).map { it.getString("requestId") })
    }

    // ---- A-24: board handoff ----

    private fun workerCard() {
        emit(
            JSONObject().put("type", "card_changed").put("subId", "cards-1").put(
                "card",
                JSONObject().put("id", "thr-w1").put("title", "Nightly indexer").put("botId", "goat")
                    .put("parentThreadId", "thr-bot").put("status", "running"),
            ),
        )
        emit(JSONObject().put("type", "cards_caught_up").put("subId", "cards-1"))
        idle(40)
    }

    @Test
    fun a24_aWorkerOnAnotherMachineIsNotOfferedForTheBotsBoard() {
        workRows.put(workRow("working")).put(workRow("working").put("workKey", "far").put("threadId", "thr-far").put("title", "Far work"))
        openChat()
        workerCard()
        viewModel.openHomeSheet()
        idle(30)
        assertTrue("Handoff details, Nightly indexer" in texts())
        assertFalse("Handoff details, Far work" in texts())
    }

    @Test
    fun a24_boardHandoffOpensFromHomeAndJoinsTheWorkerAfterConfirmation() {
        workRows.put(workRow("working"))
        openChat()
        workerCard()
        viewModel.openHomeSheet()
        idle(30)
        tap("Handoff details")
        idle(30)
        assertTrue("Expected the board goal in ${texts()}", "Ship the beta" in texts())

        tap("Join board")
        assertTrue("Join asks first", sent("board_action").none { it.getJSONObject("action").getString("action") == "join_thread" })
        tap("Join board")
        idle(20)
        val join = sent("board_action").map { it.getJSONObject("action") }.single { it.getString("action") == "join_thread" }
        assertEquals("brd_thr-bot", join.getString("boardId"))
        assertEquals("thr-w1", join.getString("threadId"))
        assertFalse("A member is not offered Join again", "Join board" in texts())
    }

    private companion object {
        const val STALLED_AT = "2026-12-22T00:00:00.123Z"
    }
}
