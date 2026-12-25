package si.goat.mobile

import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberCoroutineScope
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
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
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowChoreographer
import si.goat.mobile.core.ffi.NativeChangeKind
import si.goat.mobile.core.ffi.NativeClientChange
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.bots.chat.GoatBotComposerTarget
import si.goat.mobile.features.bots.chat.GoatBotComposerTriggerController
import si.goat.mobile.features.bots.chat.GoatBotDraftAttachment
import si.goat.mobile.features.bots.chat.GoatBotFullFixtures
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotSendContext
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.bots.chat.buildBotSendContextRecords
import si.goat.mobile.features.bots.chat.buildGoatBotComposerRenderSlice
import si.goat.mobile.features.bots.chat.rememberGoatBotComposerTriggerController
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.threads.detail.PersistedThreadDraft
import si.goat.mobile.features.threads.detail.ThreadDraftPersistence
import si.goat.mobile.features.threads.detail.ThreadDraftStore

/** Beta .27: a bot-chat message goes to the bot it was written to, or stays in the message box. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w411dp-h891dp")
class Beta27BotRecipientSendTest {
    private val dispatcher = StandardTestDispatcher()
    private val ops = GoatBotComposerTarget("ops", "Ops")
    private val chat = GoatBotFullFixtures.snapshot(0L).copy(activeThreadId = "thr_a", environmentId = "env-hub")

    @Before
    fun setUp() = Dispatchers.setMain(dispatcher)

    @After
    fun tearDown() = Dispatchers.resetMain()

    /** The preview chat, with every message that leaves the phone written down as "recipient: text". */
    private inner class Chat(
        val real: PreviewGoatBotFullService = PreviewGoatBotFullService(initial = chat, clock = { 0L }),
    ) : GoatBotFullService by real {
        val sent = mutableListOf<String>()
        var resets = 0
        var refusesUploads = false
        var tab = CompletableDeferred<GoatBotFullSnapshot>()

        override suspend fun sendMessage(text: String) = real.sendMessage(text).also { sent += "own: $text" }
        override suspend fun resetSession() = real.resetSession().also { resets++ }
        override suspend fun uploadAttachments(attachments: List<GoatBotDraftAttachment>, context: GoatBotSendContext): M4CResult<List<GoatBotDraftAttachment>> =
            if (refusesUploads) M4CResult.Failure(M4CServiceError.ValidationFailed("No upload")) else M4CResult.Success(attachments)

        override suspend fun sendMessageWithContext(text: String, attachments: List<GoatBotDraftAttachment>, context: GoatBotSendContext): M4CResult<GoatBotFullSnapshot> {
            sent += (if (context.isRouted) "other: " else "own: ") + (context.text ?: text)
            return real.loadSnapshot()
        }

        override suspend fun selectChatTab(tabId: String, threadId: String) = M4CResult.Success(tab.await())
        override suspend fun resolveProposal(proposalId: String, accept: Boolean) = M4CResult.Success(tab.await())
    }

    private fun toOps(text: String, thread: String = "thr_a") = GoatBotSendContext(thread, buildBotSendContextRecords(ops, text))

    /** Since beta .33 the words wait in the chat they were written in, and the chat that opened instead has none. */
    private fun TestScope.assertWaitsInItsOwnChat(service: Chat, vm: GoatBotFullViewModel, text: String) {
        assertEquals("The other chat does not get it", "", vm.uiState.value.composerText)
        assertNull(vm.uiState.value.composerTarget)
        service.tab = CompletableDeferred(chat)
        vm.selectChatTab("tab-a", "thr_a"); advanceUntilIdle()
        assertEquals(text, vm.uiState.value.composerText)
    }

    private fun TestScope.opened(service: GoatBotFullService) = GoatBotFullViewModel(service = service, clock = { 0L }).also { it.load(); advanceUntilIdle() }

    @Test
    fun nothingIsSentWhileAnotherChatOpens() = runTest(dispatcher) {
        val service = Chat()
        val vm = opened(service)
        vm.setComposerTarget(ops)
        vm.updateComposer("Roll back")
        vm.selectChatTab("tab-b", "thr_b"); runCurrent()
        assertFalse(buildGoatBotComposerRenderSlice(vm.uiState.value, "GOAT").canSubmit)
        vm.send(toOps("Roll back")); runCurrent()
        service.tab.complete(chat.copy(activeThreadId = "thr_b")); advanceUntilIdle()
        assertEquals(emptyList<String>(), service.sent)
        assertWaitsInItsOwnChat(service, vm, "Roll back")
        assertEquals(ops, vm.uiState.value.composerTarget)
        assertEquals(emptyList<String>(), service.sent)
    }

    @Test
    fun aMessageWhoseChatChangedWhileItWaitedStaysInItsOwnChat() = runTest(dispatcher) {
        val service = Chat()
        val vm = opened(service)
        vm.updateComposer("Roll back")
        // Another change holds the chat, and its answer comes from a different one.
        vm.resolveProposal("p", accept = true); runCurrent()
        vm.send(); runCurrent()
        service.tab.complete(chat.copy(activeThreadId = "thr_b")); advanceUntilIdle()
        assertEquals(emptyList<String>(), service.sent)
        assertTrue(vm.uiState.value.actionErrorMessage.orEmpty().startsWith("The chat changed"))
        assertWaitsInItsOwnChat(service, vm, "Roll back")
    }

    @Test
    fun aFailedMessageToAnotherBotLeavesNothingForTheNextOne() = runTest(dispatcher) {
        val service = Chat().apply { refusesUploads = true }
        val vm = opened(service)
        vm.setComposerTarget(ops)
        vm.addAttachments(listOf(GoatBotDraftAttachment(id = "f", name = "a.txt", mimeType = "text/plain", sizeBytes = 1L, uriString = "content://a", isImage = false)))
        vm.updateComposer("Look")
        vm.send(toOps("Look")); advanceUntilIdle()
        assertEquals(emptyList<String>(), service.sent)
        assertEquals(ops, vm.uiState.value.composerTarget)
        vm.sendFollowUp("Yes, go on"); advanceUntilIdle()
        assertEquals(listOf("own: Yes, go on"), service.sent)
    }

    @Test
    fun clearIsNotOfferedWhileTheTextIsForAnotherBot() {
        val service = Chat()
        val vm = GoatBotFullViewModel(service = service, clock = { 0L })
        vm.load(); dispatcher.scheduler.advanceUntilIdle()
        lateinit var composer: GoatBotComposerTriggerController
        ShadowChoreographer.setPaused(false)
        val shown = Beta22TestScreen {
            val state by vm.uiState.collectAsState()
            composer = rememberGoatBotComposerTriggerController(buildGoatBotComposerRenderSlice(state, "GOAT"), vm, null, rememberCoroutineScope())
        }
        fun settle() { dispatcher.scheduler.advanceUntilIdle(); shown.settle() }
        fun titles() = composer.sections.flatMap { it.rows }.map { it.title }
        try {
            vm.updateComposer("/"); settle()
            assertTrue("/clear" in titles())
            val clear = composer.sections.flatMap { it.rows }.first { it.title == "/clear" }
            vm.setComposerTarget(ops); settle()
            assertFalse("/clear" in titles())
            composer.onSelectRow(clear); settle()
            assertEquals("A row from before the bot was picked resets nothing", 0, service.resets)
            assertEquals("/", vm.uiState.value.composerText)
            // The typed way is refused as well, and the text stays.
            vm.updateComposer("/clear"); settle()
            composer.onDispatchSend(); settle()
            assertEquals(0, service.resets)
            assertEquals(emptyList<String>(), service.sent)
        } finally {
            shown.close()
        }
    }

    @Test
    fun aRelayedChatSendsAHandleAsPlainText() {
        val service = Chat(PreviewGoatBotFullService(initial = chat.copy(addressesBots = false), clock = { 0L }))
        val vm = GoatBotFullViewModel(service = service, clock = { 0L })
        vm.load(); dispatcher.scheduler.advanceUntilIdle()
        lateinit var composer: GoatBotComposerTriggerController
        ShadowChoreographer.setPaused(false)
        val shown = Beta22TestScreen {
            val state by vm.uiState.collectAsState()
            composer = rememberGoatBotComposerTriggerController(buildGoatBotComposerRenderSlice(state, "GOAT"), vm, null, rememberCoroutineScope())
        }
        try {
            vm.updateComposer("@Ops hello"); dispatcher.scheduler.advanceUntilIdle(); shown.settle()
            composer.onDispatchSend(); dispatcher.scheduler.advanceUntilIdle(); shown.settle()
            assertEquals(listOf("own: @Ops hello"), service.sent)
        } finally {
            shown.close()
        }
    }

    @Test
    fun theComputerGetsTheRecipientWithItsOwnMessageOnly() = runTest(dispatcher) {
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "read_page" -> true to JSONObject().put("lines", JSONArray()).toString()
                "send_input" -> true to JSONObject().put("inputId", "in_1").toString()
                else -> true to JSONObject().put("ok", true).toString()
            }
        }
        val live = LiveGoatCoreClient(penChannel = PenChannel.DEV, bridge = bridge, ioDispatcher = UnconfinedTestDispatcher(testScheduler))
        bridge.emitChange(NativeClientChange(revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = "env-hub", socketId = "s", attachmentEpoch = 1L, connected = true))
        fun frame(json: JSONObject) = bridge.emitInboundFrame("env-hub", "s", json.toString())
        frame(JSONObject().put("type", "phone_hello").put("environmentId", "env-hub").put("label", "Hub")
            .put("scopes", JSONArray().put("orchestration:operate").put("orchestration:read")))
        frame(JSONObject().put("type", "bot_changed").put("subId", "cards-1").put("bot",
            JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT").put("sessionThreadId", "t-bot-main")))
        runCurrent()
        val service = live.goatBotFull(botId = "goat", rosterEnvironmentId = "env-hub")
        service.loadSnapshot()
        fun inputs() = bridge.sentRpcs.filter { it.method == "send_input" }.map { JSONObject(it.paramsJson) }

        val wrong = service.sendMessageWithContext("Look", emptyList(), toOps("Look", thread = "thr_other"))
        assertTrue("A message written in another chat is refused: $wrong", wrong is M4CResult.Failure)
        assertEquals(0, inputs().size)

        assertTrue(service.sendMessageWithContext("Look", emptyList(), toOps("Look", thread = "env-hub::t-bot-main")) is M4CResult.Success)
        val record = inputs().single().getJSONArray("contextRecords").getJSONObject(0)
        assertEquals("bot", record.getString("kind"))
        assertEquals("ops", record.getString("botId"))

        assertTrue(service.sendMessage("Next") is M4CResult.Success)
        assertNull(inputs().last().optJSONArray("contextRecords"))
        assertEquals("Next", inputs().last().getString("text"))
    }

    /** With the real client: while the computer is asked, the outbox holds the message and a restart must not offer it a second time. */
    @Test
    fun theOutboxTakesTheSavedDraftBeforeTheComputerAnswers() = runTest(dispatcher) {
        var file = emptyMap<String, PersistedThreadDraft>()
        val atSend = mutableListOf<List<String>>()
        val bridge = FakeNativeClientBridge()
        bridge.rpcResponder = { rpc ->
            when (rpc.method) {
                "read_page" -> true to JSONObject().put("lines", JSONArray()).toString()
                "send_input" -> { atSend += file.values.map { it.draftText }; true to JSONObject().put("inputId", "in_1").toString() }
                else -> true to JSONObject().put("ok", true).toString()
            }
        }
        val live = LiveGoatCoreClient(penChannel = PenChannel.DEV, bridge = bridge, ioDispatcher = UnconfinedTestDispatcher(testScheduler))
        bridge.emitChange(NativeClientChange(revision = 1L, kind = NativeChangeKind.SOCKET_STATE_CHANGED, environmentId = "env-hub", socketId = "s", attachmentEpoch = 1L, connected = true))
        fun frame(json: JSONObject) = bridge.emitInboundFrame("env-hub", "s", json.toString())
        frame(JSONObject().put("type", "phone_hello").put("environmentId", "env-hub").put("label", "Hub")
            .put("scopes", JSONArray().put("orchestration:operate").put("orchestration:read")))
        frame(JSONObject().put("type", "bot_changed").put("subId", "cards-1").put("bot",
            JSONObject().put("botId", "goat").put("role", "main").put("name", "GOAT").put("sessionThreadId", "t-bot-main")))
        runCurrent()
        val drafts = ThreadDraftStore(persistence = object : ThreadDraftPersistence {
            override fun loadAll() = file
            override fun saveAll(drafts: Map<String, PersistedThreadDraft>) { file = drafts }
        })
        val vm = GoatBotFullViewModel(service = live.goatBotFull(botId = "goat", rosterEnvironmentId = "env-hub"), clock = { 0L }, draftStore = drafts)
        vm.load(); runCurrent()
        vm.updateComposer("Only once"); runCurrent()
        assertEquals(listOf("Only once"), file.values.map { it.draftText })
        vm.send(); runCurrent()
        assertEquals(listOf(emptyList<String>()), atSend)
        assertEquals("", vm.uiState.value.composerText)
        assertEquals(emptyList<String>(), file.values.map { it.draftText })
    }
}
