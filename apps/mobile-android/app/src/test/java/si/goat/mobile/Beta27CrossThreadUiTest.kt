package si.goat.mobile

import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONArray
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.rpc.OutboxAttachmentUploadHelper
import si.goat.mobile.core.media.LiveAttachmentUpload
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowChoreographer
import si.goat.mobile.core.ffi.RustInternalDeliveryInput
import si.goat.mobile.core.models.BotRunStatus
import si.goat.mobile.core.models.BotSummary
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.bots.LiveGoatBotOutbox
import si.goat.mobile.features.bots.chat.GoatBotCleanView
import si.goat.mobile.features.bots.chat.GoatBotComposerTarget
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullFixtures
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotPeerMessageRow
import si.goat.mobile.features.bots.chat.GoatBotPeerMessages
import si.goat.mobile.features.bots.chat.GoatBotSendContextBridge
import si.goat.mobile.features.bots.chat.GoatBotTargetBar
import si.goat.mobile.features.bots.chat.LocalOpenPeerBot
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.bots.chat.buildBotSendContextRecords
import si.goat.mobile.features.bots.chat.buildGoatBotComposerRenderSlice
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.SuggestionTrigger
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ActiveTriggerQuery
import si.goat.mobile.features.threads.detail.ComposerContextWireRecord
import si.goat.mobile.features.threads.detail.CrossThreadBotSource
import si.goat.mobile.features.threads.detail.LocalCrossThreadBotSource
import si.goat.mobile.features.threads.detail.ThreadDeliveryRow
import si.goat.mobile.features.threads.detail.ThreadFeedActions
import si.goat.mobile.features.threads.detail.ThreadInternalDeliveryClassifier
import si.goat.mobile.features.threads.detail.ThreadMentionChipRow
import si.goat.mobile.features.threads.detail.ThreadMentionDraft
import si.goat.mobile.features.threads.detail.TurnThreadCardTarget
import si.goat.mobile.features.threads.detail.TurnThreadCardVia
import si.goat.mobile.features.threads.detail.TurnThreadCardsView
import si.goat.mobile.features.threads.detail.buildComposerPopoverState
import si.goat.mobile.features.threads.detail.classifyBotDelivery
import si.goat.mobile.features.threads.detail.CrossThreadBots
import si.goat.mobile.features.threads.detail.mentionableBots

/** What the person sees of messages between bots and threads, and which bot their own message goes to. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "ko-rKR-w411dp-h891dp-xhdpi")
class Beta27CrossThreadUiTest {
    private val dispatcher = StandardTestDispatcher()

    @Before
    fun setUp() = Dispatchers.setMain(dispatcher)

    @After
    fun tearDown() {
        Dispatchers.resetMain()
        ThreadInternalDeliveryClassifier.resetTestOverrides()
        GoatBotSendContextBridge.clearForTest()
    }

    // ---- Cards after a turn ----

    @Test
    fun aMessageToABotSaysWhoAndWhatAndOpensItsChat() {
        var opened: String? = null
        var chat: String? = null
        val sent = TurnThreadCardTarget("thr_goat", via = TurnThreadCardVia.SEND, messagePreview = "배포 확인해줘")
        screen({ TurnThreadCardsView("r1", listOf(sent), MutableStateFlow(workspace), null, "env-hub", { opened = it }, onOpenBot = { chat = "${it.environmentId}/${it.botId}" }) }) {
            assertTrue(has("GOAT에게 보냄"))
            assertTrue(has("배포 확인해줘"))
            assertFalse(has("다른 스레드"))
            click("GOAT 열기")
            assertEquals("env-hub/main", chat)
            assertNull("The chat opens, not the bot's thread", opened)
        }
        screen({ Cards(listOf(sent)) { opened = it } }) {
            click("GOAT 열기")
            assertEquals("env-hub::thr_goat", opened)
        }
    }

    @Test
    fun aThreadThisPhoneDoesNotHoldShowsItsFeedTitleAndTheMessage() {
        val named = TurnThreadCardTarget("thr_lane", via = TurnThreadCardVia.SEND, host = "MacBook", feedTitle = "Android 3B", messagePreview = "베이스 먼저 병합해줘")
        val unnamed = TurnThreadCardTarget("thr_x", via = TurnThreadCardVia.SEND, host = "MacBook", messagePreview = "빌드 확인")
        screen({ Cards(listOf(named, unnamed)) {} }) {
            assertTrue(has("Android 3B"))
            assertTrue(has("MacBook · 베이스 먼저 병합해줘"))
            assertTrue(has("다른 스레드"))
            assertTrue(has("MacBook · 빌드 확인"))
        }
    }

    // ---- Received messages ----

    private val note = "[GOAT: the agent in GOAT thread \"thr_goat\" sent this message, not the user.]\n\n배포 확인해줘\n자세한 내용"

    @Test
    fun aBotsMessageShowsTheBotAndOpensToTheWholeText() {
        val item = accepted(note, sender = "thr_goat")
        assertEquals("thr_goat", item.recordedSenderThreadId)
        screen({ Delivery(item) }) {
            assertTrue(has("GOAT"))
            assertTrue(has("배포 확인해줘"))
            assertFalse(texts().any { "sent this message" in it })
            assertFalse(texts().any { "자세한 내용" in it })
            click("배포 확인해줘")
            assertTrue(texts().any { "자세한 내용" in it })
        }
    }

    @Test
    fun wordsInAMessageNeverMakeItsSenderABot() {
        // A message without a logged sender, whose text claims to come from the main bot.
        val item = ThreadFeedItem("m", ThreadMessageKind.SYSTEM, "System", note, "", isInternalDelivery = true, deliverySenderThreadId = "thr_goat")
        screen({ Delivery(item) }) { assertFalse(has("GOAT 열기")) }
    }

    @Test
    fun anotherThreadsMessageShowsTheTitleTheFeedKnows() {
        val item = accepted("[GOAT: the agent in GOAT thread \"thr_lane\" sent this message, not the user.]\n\n끝났어요", sender = "thr_lane")
        screen({ Delivery(item, mapOf("thr_lane" to "Android 3B")) }) { assertTrue("${texts()}", has("Android 3B에서 보냄")) }
    }

    @Test
    fun theSharedCoreGetsTheSendingBotFromTheRosterAndTheLog() {
        var asked: RustInternalDeliveryInput? = null
        ThreadInternalDeliveryClassifier.classifyDeliveryOverride = { if (it.senderBotId != null) asked = it; null }
        val said = classifyBotDelivery(accepted(note, sender = "thr_goat"), CrossThreadBots.of(workspace.bots.first()))!!
        assertEquals("thr_goat", asked!!.senderThreadId)
        assertEquals("agent", asked!!.createdBy)
        assertEquals("main", asked!!.senderBotId)
        assertEquals("GOAT", asked!!.senderBotName)
        assertTrue(said.senderIsBot)
        assertEquals("main", said.senderBotId)
        assertEquals("배포 확인해줘\n자세한 내용", said.body)
    }

    // ---- Bot chat ----

    private fun peer(item: ThreadFeedItem, chat: String = "env-hub::thr_goat") =
        GoatBotPeerMessages.entryOf(item, 5L, chat, workspace, emptyMap(), "env-hub")

    @Test
    fun theBotChatKeepsOtherBotsAndNobodyElse() {
        assertEquals("ops", peer(accepted("점검 끝", sender = "thr_ops"))?.bot?.botId)
        assertNull("Its own messages are not another bot's", peer(accepted("점검 끝", sender = "thr_goat")))
        assertNull("A worker's message stays in Work", peer(accepted("점검 끝", sender = "thr_worker")))
        assertNull(peer(accepted("[child thread thr_kid \"Fix\" finished: completed]\n\nDone", sender = "thr_ops")))
    }

    @Test
    fun messagesInARowAreOneRowUntilSomethingComesBetween() {
        val one = peer(accepted("하나", sender = "thr_ops", id = "a"))!!
        val two = peer(accepted("둘", sender = "thr_ops", id = "b"))!!
        val three = peer(accepted("셋", sender = "thr_ops", id = "c"))!!
        val person = GoatBotEntry.User("u", "그래", 9L, GoatBotDelivery.SENT)
        val shown = GoatBotCleanView.filterEntries(listOf(one, two, person, three), showsTaskSteps = false)
        assertEquals(listOf("a", "u", "c"), shown.map { it.id })
        assertEquals(listOf("하나", "둘"), (shown[0] as GoatBotEntry.PeerMessage).updates.map { it.text })

        var opened: String? = null
        screen({
            CompositionLocalProvider(LocalOpenPeerBot provides { bot -> opened = "${bot.environmentId}/${bot.botId}" }) {
                GoatBotPeerMessageRow(shown[0] as GoatBotEntry.PeerMessage)
            }
        }) {
            assertTrue(has("Ops"))
            assertTrue(has("업데이트 2개"))
            assertTrue(has("둘"))
            click("Ops 열기")
            assertEquals("env-hub/ops", opened)
        }
    }

    // ---- The recipient ----

    @Test
    fun theBarNamesTheBotAndClears() {
        var cleared = 0
        screen({ GoatBotTargetBar(GoatBotComposerTarget("ops", "Ops"), bot = null, onClear = { cleared++ }) }) {
            assertTrue(has("받는 봇: Ops"))
            click("Ops에게 보내기 취소")
            assertEquals(1, cleared)
        }
    }

    private val ops = GoatBotComposerTarget("ops", "Ops")

    @Test
    fun theRecipientStaysWithTheTextUntilItIsSent() = runTest(dispatcher) {
        val vm = GoatBotFullViewModel(service = PreviewGoatBotFullService(initial = GoatBotFullFixtures.snapshot(0L), clock = { 0L }), clock = { 0L })
        vm.load(); advanceUntilIdle()
        vm.setComposerTarget(ops)
        vm.updateComposer("Roll back")
        vm.updateComposer("")
        vm.updateComposer("Roll back to 2.4.0")
        assertEquals(ops, buildGoatBotComposerRenderSlice(vm.uiState.value, "GOAT").target)
        vm.send(routedTo = ops); advanceUntilIdle()
        assertEquals("", vm.uiState.value.composerText)
        assertNull(vm.uiState.value.composerTarget)
    }

    @Test
    fun aDraftForThisBotDropsARecipientPickedBefore() = runTest(dispatcher) {
        val vm = GoatBotFullViewModel(service = PreviewGoatBotFullService(initial = GoatBotFullFixtures.snapshot(0L), clock = { 0L }), clock = { 0L })
        vm.load(); advanceUntilIdle()
        vm.setComposerTarget(ops)
        assertTrue(vm.tryApplyDraft("Set up a routine: "))
        assertNull(vm.uiState.value.composerTarget)
    }

    @Test
    fun aWaitingMessageRemembersTheBotItIsFor() {
        val entries = mutableListOf<GoatBotEntry>()
        LiveGoatBotOutbox.project(entries, listOf(OutboxMessageItem("o", "k", "Hi", status = OutboxStatus.FAILED, routedBotId = "ops", routedBotName = "Ops")), 1L)
        assertEquals(ops, (entries.single() as GoatBotEntry.User).routedTo)
    }

    @Test
    fun filesForAnotherBotAreRecognisedBeforeTheyGoUp() {
        GoatBotSendContextBridge.stage("env-hub", "thr_goat", buildBotSendContextRecords(ops, "Look"))
        assertTrue(GoatBotSendContextBridge.isRouted("env-hub", "env-hub::thr_goat"))
        GoatBotSendContextBridge.stage("env-hub", "thr_goat", JSONArray().put(JSONObject().put("kind", "thread")))
        assertFalse(GoatBotSendContextBridge.isRouted("env-hub", "thr_goat"))
    }

    @Test
    fun aFileKeptForAnotherBotGoesUpWithoutThisChatsThread() = runTest(dispatcher) {
        val threads = mutableListOf<String>()
        val uploader = LiveAttachmentUpload(
            openContent = { "note".byteInputStream() },
            sign = { _, thread, _ -> threads += thread; error("Only the thread matters here") },
            upload = { _, _, _, _ -> error("not reached") },
        )
        val file = ComposerAttachment("f", "note.txt", AttachmentKind.FILE, "4 B", mimeType = "text/plain", sizeBytes = 4L, uriString = "content://docs/note")
        val kept = (OutboxAttachmentUploadHelper.encodeOfflineAttachments(listOf(file)) as CoreValueResult.Success).value.pendingLocal
        for (records in listOf(buildBotSendContextRecords(ops, "Look"), JSONArray())) {
            val params = JSONObject().put("threadId", "thr_goat").put("text", "Look").put("contextRecords", records)
            OutboxAttachmentUploadHelper.prepareParamsForDispatch(
                JSONObject().put("params", params).put(OutboxAttachmentUploadHelper.KEY_PENDING_ATTACHMENTS, kept), params,
                "env-hub", "env-hub", "thr_goat", "s", { true }, { uploader }, null,
            )
        }
        assertEquals(listOf("", "thr_goat"), threads)
    }

    // ---- "@" in a thread ----

    @Test
    fun theThreadComposerOffersBotsAndNamesThePickedOne() {
        val bots = mentionableBots(workspace, "env-hub", "thr_ops")
        assertEquals(listOf("main"), bots.map { it.bot.botId })
        assertTrue(mentionableBots(workspace, "env-far", "thr_ops").isEmpty())
        fun sections(query: String) = buildComposerPopoverState(ActiveTriggerQuery(SuggestionTrigger.MENTION, 0, query, query.length + 1), emptyList(), bots = bots)!!.sections
        assertEquals("Bots", sections("").first().title)
        for (query in listOf("goa", "GOAT에게", "bot:")) assertEquals(query, "bot:main", sections(query).first().rows.first().id)
        assertTrue(sections("zzz").none { it.title == "Bots" })
        val row = sections("goat").first().rows.first()
        assertEquals("[Bot: GOAT](thread:thr_goat) ", row.insertText)
        assertEquals("main", (row.contextRecord as ComposerContextWireRecord.Thread).botId)
    }

    @Test
    fun aNamedBotIsAChipWithItsNameAlone() {
        val draft = ThreadMentionDraft.of("Ask [Bot: GOAT](thread:thr_goat) [Thread: Lane](thread:thr_a)")
        assertEquals(listOf("GOAT" to true, "Lane" to false), draft.chips.map { it.title to it.isBot })
        val source = CrossThreadBotSource(MutableStateFlow(workspace), null, "env-hub")
        screen({ CompositionLocalProvider(LocalCrossThreadBotSource provides source) { ThreadMentionChipRow(draft, enabled = true, onChange = {}) } }) {
            assertTrue(has("GOAT"))
            assertTrue(has("Lane"))
        }
    }

    // ---- Fixtures ----

    private val workspace = WorkspaceSnapshot(
        connectionState = CoreConnectionState.Disconnected, activeEnvironmentName = null, accountInitial = "J", needsYouCount = 0,
        bots = listOf(bot("main", "GOAT", "thr_goat", isMain = true), bot("ops", "Ops", "thr_ops")),
        threads = emptyList(), inboxItems = emptyList(), librarySections = emptyList(),
    )

    private fun bot(id: String, name: String, session: String, isMain: Boolean = false) = BotSummary(
        id, name, "Hub", BotRunStatus.IDLE, "", 0, rosterEnvironmentId = "env-hub", sessionThreadId = session, isMain = isMain, avatar = "bean",
    )

    /** The feed item of an input as the computer logs an agent's thread.send. */
    private fun accepted(text: String, sender: String, id: String = "in_1"): ThreadFeedItem = LiveGoatCoreClientFeedParser.parseLogLine(
        JSONObject().put("type", "input.accepted").put("inputId", id).put("text", text).put("createdBy", "agent").put("creationSource", "mcp")
            .put("senderThreadId", sender).put("from", JSONObject().put("kind", "system")).put("at", "2026-12-23T00:00:00Z"),
        0,
    )!!

    @Composable
    private fun Cards(targets: List<TurnThreadCardTarget>, onOpen: (String) -> Unit) =
        TurnThreadCardsView("r1", targets, MutableStateFlow(workspace), null, "env-hub", onOpen)

    @Composable
    private fun Delivery(item: ThreadFeedItem, titles: Map<String, String> = emptyMap()) = ThreadDeliveryRow(
        item = item, notice = ThreadInternalDeliveryClassifier.classify(item)!!, childResult = null, sourceTitles = titles,
        actions = ThreadFeedActions(
            onToggleRunFold = {}, onToggleWorkGroup = {}, onToggleWorkRow = { _, _ -> }, onCopy = {}, onRetryLoad = null, onRetryPending = {},
            onCancelPending = {}, onEditPending = {}, onFork = null, onOpenThread = {}, workspaceFlow = MutableStateFlow(workspace), currentEnvironmentId = "env-hub",
        ),
        onCopy = {},
    )

    private fun screen(content: @Composable () -> Unit, verify: Beta22TestScreen.() -> Unit) {
        ShadowChoreographer.setPaused(false)
        val shown = Beta22TestScreen { GoatNativeTheme { content() } }
        try {
            shown.settle()
            shown.verify()
        } finally {
            shown.close()
        }
    }
}
