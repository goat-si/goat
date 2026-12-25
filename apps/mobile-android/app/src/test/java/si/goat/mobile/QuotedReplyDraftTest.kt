package si.goat.mobile

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.ffi.QuotedMessage
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.QuotedReplies
import si.goat.mobile.core.rpc.currentQuote
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotDrafts
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullFixtures
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullUiState
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotLoadState
import si.goat.mobile.features.bots.chat.GoatBotQueueCalls
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.bots.chat.buildGoatBotComposerRenderSlice
import si.goat.mobile.features.bots.chat.draftKey
import si.goat.mobile.features.bots.chat.quoted
import si.goat.mobile.features.bots.chat.toTranscriptState
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadMessageKind
import si.goat.mobile.features.threads.detail.ThreadDraftEntry
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.detail.ThreadViewModel
import si.goat.mobile.features.threads.detail.mergePendingEditDraft
import si.goat.mobile.features.threads.detail.quoteOfMessage
import si.goat.mobile.preview.PreviewGoatCoreClient

/** A quote stays beside the draft: it never changes the text, and it comes and goes with the message. */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class QuotedReplyDraftTest {
    private val dispatcher = StandardTestDispatcher()
    private val quote = QuotedMessage("Found it.", "msg-1", authorLabel = "GOAT", authorKind = QuotedMessage.BOT)
    private val ownersCase = QuotedReplyCoreStandIn.cases("legacy").first { it.getString("name") == "the owner's case" }

    @Before
    fun setUp() { QuotedReplies.testCore = QuotedReplyCoreStandIn(); Dispatchers.setMain(dispatcher) }

    @After
    fun tearDown() { QuotedReplies.testCore = null; Dispatchers.resetMain() }

    // ---- Threads ----

    private inner class Client(private val base: PreviewGoatCoreClient = PreviewGoatCoreClient()) : GoatCoreClient by base {
        val sent = mutableListOf<Pair<String, QuotedMessage?>>()
        var answer = CompletableDeferred<CoreActionResult>(CoreActionResult.Accepted)
        override suspend fun sendMessageWithOptions(
            threadId: String, text: String, selection: ComposerSelection, attachments: List<ComposerAttachment>,
        ): CoreActionResult {
            sent += text to currentQuote()
            return answer.await()
        }
    }

    private fun threadModel(client: Client, store: ThreadDraftStore) = ThreadViewModel(
        threadId = "thread-m3b", coreClient = client, draftStore = store, scope = kotlinx.coroutines.CoroutineScope(dispatcher),
    ).also { dispatcher.scheduler.advanceUntilIdle() }

    @Test
    fun aThreadQuoteLeavesTheDraftAloneAndGoesWithTheMessage() = runTest(dispatcher) {
        val client = Client()
        val store = ThreadDraftStore(persistence = null)
        val model = threadModel(client, store)
        model.updateDraftText("Why?")
        model.setQuote(quote); advanceUntilIdle()
        assertEquals("Why?" to quote, model.uiState.value.draftText to model.uiState.value.quote)
        model.sendMessage(); advanceUntilIdle()
        assertEquals(listOf<Pair<String, QuotedMessage?>>("Why?" to quote), client.sent)
        assertEquals("" to null, model.uiState.value.draftText to model.uiState.value.quote)
    }

    @Test
    fun theCloseButtonTakesTheQuoteOffAndLeavesTheText() = runTest(dispatcher) {
        val model = threadModel(Client(), ThreadDraftStore(persistence = null))
        model.updateDraftText("Why?"); model.setQuote(quote); model.setQuote(null); advanceUntilIdle()
        assertEquals("Why?" to null, model.uiState.value.draftText to model.uiState.value.quote)
    }

    @Test
    fun aRefusedMessageKeepsItsQuote() = runTest(dispatcher) {
        val client = Client().apply { answer = CompletableDeferred(CoreActionResult.Rejected("No")) }
        val model = threadModel(client, ThreadDraftStore(persistence = null))
        model.updateDraftText("Why?"); model.setQuote(quote)
        model.sendMessage(); advanceUntilIdle()
        assertEquals("Why?" to quote, model.uiState.value.draftText to model.uiState.value.quote)
    }

    @Test
    fun aQuoteChosenWhileAMessageGoesOutIsForTheNextOne() = runTest(dispatcher) {
        val client = Client().apply { answer = CompletableDeferred() }
        val model = threadModel(client, ThreadDraftStore(persistence = null))
        model.updateDraftText("Why?"); model.setQuote(quote)
        model.sendMessage(); advanceUntilIdle()
        val next = quote.copy(messageId = "msg-2")
        model.setQuote(next)
        client.answer.complete(CoreActionResult.Accepted); advanceUntilIdle()
        assertEquals("" to next, model.uiState.value.draftText to model.uiState.value.quote)
    }

    private fun saved() = ThreadDraftStore.createSharedPreferencesPersistence(RuntimeEnvironment.getApplication())

    @Test
    fun aDraftHasItsQuoteAgainAfterTheAppWasEnded() {
        ThreadDraftStore(persistence = saved()).mutate("env::a") { it.copy(draftText = "Why?", quote = quote) }
        ThreadDraftStore(persistence = saved()).mutate("env::b") { it.copy(quote = quote) }
        val restored = ThreadDraftStore(persistence = saved())
        assertEquals("Why?" to quote, restored.get("env::a").let { it.draftText to it.quote })
        assertEquals("A quote without words is kept as well", quote, restored.get("env::b").quote)
        restored.mutate("env::b") { it.copy(quote = null) }
        assertNull(ThreadDraftStore(persistence = saved()).get("env::b").quote)
    }

    @Test
    fun editPutsTheQuoteOfAWaitingMessageBack() {
        val waiting = OutboxMessageItem("outbox-1", "t", "Why?", status = OutboxStatus.FAILED, quote = quote)
        val merged = mergePendingEditDraft(ThreadDraftEntry(), waiting, 8)!!
        assertEquals("Why?" to quote, merged.draftText to merged.quote)
        val chosen = ThreadDraftEntry(draftText = "Also", quote = quote)
        assertEquals("The same quote stays", quote, mergePendingEditDraft(chosen, waiting, 8)!!.quote)
        assertNull("Its words would get the quote of the draft", mergePendingEditDraft(chosen, waiting.copy(quote = null), 8))
        assertNull("One of two quotes would be lost", mergePendingEditDraft(chosen, waiting.copy(quote = quote.copy(messageId = "other")), 8))
    }

    // ---- Bot chat ----

    @Test
    fun nothingNewIsQuotedWhileAQueuedMessageIsChanged() {
        val editing = GoatBotFullUiState(loadState = GoatBotLoadState.Loaded(chat), editingQueuedId = "in-1")
        assertEquals("The rows know it", "in-1", editing.toTranscriptState().toEntryBodyState("Ops").editingQueuedId)
    }

    @Test
    fun aQuoteAloneIsADraftThatEditDoesNotReplace() = runTest(dispatcher) {
        val failed = GoatBotEntry.User("m-1", "First", 1L, GoatBotDelivery.FAILED)
        val model = opened(chatWith(failed))
        model.setQuote(quote)
        assertTrue(buildGoatBotComposerRenderSlice(model.uiState.value, "GOAT").hasExtras)
        model.editFailedMessage("m-1"); advanceUntilIdle()
        assertEquals("" to quote, model.uiState.value.composerText to model.uiState.value.composerQuote)
        assertTrue(model.uiState.value.draftOccupiedAlertVisible)
    }

    private val chat = GoatBotFullFixtures.snapshot(0L).copy(activeThreadId = "thr_a", environmentId = "env-hub")

    private inner class Chat(val real: PreviewGoatBotFullService) : GoatBotFullService by real {
        val sent = mutableListOf<Pair<String, QuotedMessage?>>()
        var refuses = false
        override suspend fun sendMessage(text: String): M4CResult<GoatBotFullSnapshot> {
            sent += text to currentQuote()
            return if (refuses) M4CResult.Failure(M4CServiceError.ValidationFailed("No")) else real.sendMessage(text)
        }
        override suspend fun selectChatTab(tabId: String, threadId: String) = M4CResult.Success(chat.copy(activeThreadId = threadId))
    }

    private fun chatWith(vararg entries: GoatBotEntry) = Chat(PreviewGoatBotFullService(initial = chat.copy(entries = entries.toList()), clock = { 0L }))

    private fun TestScope.opened(service: GoatBotFullService, store: ThreadDraftStore = ThreadDraftStore(persistence = null), calls: GoatBotQueueCalls? = null) =
        GoatBotFullViewModel(service = service, clock = { 0L }, queueCalls = calls, draftStore = store).also { it.load(); advanceUntilIdle() }

    @Test
    fun aBotQuoteLeavesTheTextAloneAndGoesWithTheMessage() = runTest(dispatcher) {
        val service = chatWith()
        val model = opened(service)
        model.updateComposer("Why?")
        model.setQuote(quote)
        assertEquals("Why?" to quote, model.uiState.value.composerText to model.uiState.value.composerQuote)
        assertEquals(quote, buildGoatBotComposerRenderSlice(model.uiState.value, "GOAT").quote)
        model.send(); advanceUntilIdle()
        assertEquals(listOf<Pair<String, QuotedMessage?>>("Why?" to quote), service.sent)
        assertEquals("" to null, model.uiState.value.composerText to model.uiState.value.composerQuote)
        assertEquals(quote, (model.uiState.value.snapshot!!.entries.last { it is GoatBotEntry.User } as GoatBotEntry.User).quote)
    }

    @Test
    fun aRefusedBotMessageKeepsItsQuote() = runTest(dispatcher) {
        val service = chatWith().apply { refuses = true }
        val model = opened(service)
        model.updateComposer("Why?"); model.setQuote(quote)
        model.send(); advanceUntilIdle()
        assertEquals("Why?" to quote, model.uiState.value.composerText to model.uiState.value.composerQuote)
    }

    @Test
    fun aBotQuoteBelongsToItsChatAndIsThereAgain() = runTest(dispatcher) {
        val model = opened(chatWith(), ThreadDraftStore(persistence = saved()))
        model.setQuote(quote)
        model.selectChatTab("tab-b", "thr_b"); advanceUntilIdle()
        assertNull("The original is in another chat", model.uiState.value.composerQuote)
        model.selectChatTab("tab-a", "thr_a"); advanceUntilIdle()
        assertEquals(quote, model.uiState.value.composerQuote)
        assertEquals("After a restart as well", quote, opened(chatWith(), ThreadDraftStore(persistence = saved())).uiState.value.composerQuote)
    }

    @Test
    fun aBotQuoteStaysOutOfTheSameChatOpenedAsAThread() = runTest(dispatcher) {
        val store = ThreadDraftStore(persistence = null)
        val model = opened(chatWith(), store)
        model.setQuote(quote)
        assertEquals(quote, store.get(model.uiState.value.snapshot!!.draftKey!!).quote)
        assertNull(store.get(HostScopedThreadId.format("env-hub", "thr_a")).quote)
    }

    @Test
    fun twoScreensOfOneChatShareTheQuote() = runTest(dispatcher) {
        val store = ThreadDraftStore(persistence = null)
        val here = opened(chatWith(), store)
        val there = opened(chatWith(), store)
        here.setQuote(quote); advanceUntilIdle()
        assertEquals(quote, there.uiState.value.composerQuote)
        here.updateComposer("Why?"); here.send(); advanceUntilIdle()
        assertNull("A sent quote is not offered again", there.uiState.value.composerQuote)
        assertNull(store.get(here.uiState.value.snapshot!!.draftKey!!).quote)
    }

    @Test
    fun aQuoteGoesAlongWhenItsChatGetsATab() = runTest(dispatcher) {
        val store = ThreadDraftStore(persistence = null)
        val drafts = GoatBotDrafts(store, backgroundScope) {}
        fun at(tab: String?, its: QuotedMessage?) = GoatBotFullUiState(
            loadState = GoatBotLoadState.Loaded(chat.copy(activeChatTabId = tab, chatTabs = emptyList())), composerQuote = its,
        )
        val before = at(null, quote)
        drafts.save(GoatBotFullUiState(), before)
        val after = drafts.follow(before, at("tab-1", quote))
        drafts.save(before, after)
        assertEquals(quote, after.composerQuote)
        assertEquals(quote, store.get(after.snapshot!!.draftKey!!).quote)
        assertNull(store.get(before.snapshot!!.draftKey!!).quote)
    }

    @Test
    fun wordsThatCameBackDuringAnEditShowTheirQuoteAfterIt() = runTest(dispatcher) {
        val editing = GoatBotFullUiState(loadState = GoatBotLoadState.Loaded(chat), editingQueuedId = "in-1", composerText = "Held")
        val drafts = GoatBotDrafts(ThreadDraftStore(persistence = null), backgroundScope) { it(editing) }
        drafts.save(GoatBotFullUiState(), editing)
        drafts.giveBack(chat.draftKey, "First", null, quote)
        val ended = drafts.follow(editing, editing.copy(editingQueuedId = null, composerText = ""))
        assertEquals("First" to quote, ended.composerText to ended.composerQuote)
    }

    @Test
    fun twoDraftsOfOneChatKeepBothQuotes() = runTest(dispatcher) {
        fun at(tab: String?, text: String, its: QuotedMessage?) = GoatBotFullUiState(
            loadState = GoatBotLoadState.Loaded(chat.copy(activeChatTabId = tab, chatTabs = emptyList())), composerText = text, composerQuote = its,
        )
        val drafts = GoatBotDrafts(ThreadDraftStore(persistence = null), backgroundScope) {}
        drafts.save(GoatBotFullUiState(), at("tab-1", "First", quote))
        val typed = at(null, "Second", quote.copy(excerpt = "Other", messageId = "msg-2"))
        val joined = drafts.follow(typed, typed.copy(loadState = at("tab-1", "", null).loadState))
        assertEquals("First\n\n> Other\n\nSecond" to quote, joined.composerText to joined.composerQuote)
    }

    @Test
    fun wordsThatComeBackKeepTheirQuoteBesideAnother() = runTest(dispatcher) {
        val store = ThreadDraftStore(persistence = null)
        var state = GoatBotFullUiState(loadState = GoatBotLoadState.Loaded(chat))
        val drafts = GoatBotDrafts(store, backgroundScope) { state = it(state) }
        val key = chat.draftKey
        drafts.giveBack(key, "First", null, quote)
        assertEquals("First" to quote, state.composerText to state.composerQuote)
        val other = quote.copy(excerpt = "Other", messageId = "msg-2")
        drafts.giveBack(key, "Second", null, other)
        assertEquals(quote, state.composerQuote)
        assertEquals("First\n\n> Other\n\nSecond", state.composerText)
        val elsewhere = HostScopedThreadId.format("env-hub", "bot-chat:x:tab-z")
        drafts.giveBack(elsewhere, "Third", null, other)
        assertEquals("Third" to other, store.get(elsewhere).let { it.draftText to it.quote })
    }

    @Test
    fun selectedWordsNameTheirMessage() {
        val answer = GoatBotEntry.Bot("m-1", "**Found** it in [the log](https://a.b).", 1L, hostMessageId = "msg-1")
        val made = answer.quoted("Ops", "ops", "나", " Found\r\nit\u001b ")!!
        assertEquals("msg-1" to "Found\nit", made.messageId to made.selectedText)
        assertFalse("The excerpt is of the selected words", "log" in made.excerpt)
        val long = answer.quoted("Ops", "ops", "나", "😀".repeat(9_000))!!.selectedText!!
        assertEquals(8_000, long.codePointCount(0, long.length))
        assertNull(answer.quoted("Ops", "ops", "나")!!.selectedText)
        val row = ThreadFeedItem("r", ThreadMessageKind.ASSISTANT, "", "Found it in the log.", "", hostMessageId = "msg-2")
        assertEquals("msg-2" to "the log", quoteOfMessage(row, row.body, "나", "Assistant", "the log")!!.let { it.messageId to it.selectedText })
    }

    @Test
    fun aFailedBotMessageIsTriedAgainAndEditedWithItsQuote() = runTest(dispatcher) {
        val failed = GoatBotEntry.User("m-1", "Why?", 1L, GoatBotDelivery.FAILED, quote = quote)
        val retried = chatWith(failed)
        opened(retried).retryMessage("m-1"); advanceUntilIdle()
        assertEquals(listOf<Pair<String, QuotedMessage?>>("Why?" to quote), retried.sent)
        val model = opened(chatWith(failed))
        model.editFailedMessage("m-1"); advanceUntilIdle()
        assertEquals("Why?" to quote, model.uiState.value.composerText to model.uiState.value.composerQuote)
    }

    @Test
    fun aHeldMessageShowsItsQuoteWhileItIsEdited() = runTest(dispatcher) {
        val split = ownersCase.getJSONObject("expect")
        val old = QuotedReplies.read(ownersCase.getString("text"), false, null)
        val edits = mutableListOf<String>()
        val accepted: suspend (String, String) -> CoreActionResult = { _, _ -> CoreActionResult.Accepted }
        val calls = GoatBotQueueCalls(cancel = accepted, retry = accepted, edit = { _, _, text -> edits += text; CoreActionResult.Accepted })
        fun held(id: String, text: String, its: QuotedMessage?) = GoatBotEntry.User(id, text, 1L, GoatBotDelivery.QUEUED, quote = its)
        val model = opened(chatWith(held("inp-1", "Why?", quote), held("inp-2", old.body, old.quote)), calls = calls)

        model.editFailedMessage("inp-1"); advanceUntilIdle()
        assertEquals(quote, buildGoatBotComposerRenderSlice(model.uiState.value, "GOAT").quote)
        model.updateComposer("How?"); model.send(); advanceUntilIdle()
        assertEquals("The computer keeps a quote with a field of its own", listOf("How?"), edits)

        model.editFailedMessage("inp-2"); advanceUntilIdle()
        assertEquals(split.getString("body"), model.uiState.value.composerText)
        model.send(); advanceUntilIdle()
        assertEquals("The same quote goes back above the words", ownersCase.getString("text"), edits.last())
        assertNull(model.uiState.value.editingQueuedQuote)
    }

    @Test
    fun aBotRowIsQuotedByTheComputersIdAndItsOwnWords() {
        assertEquals(
            QuotedMessage("Done", "notify:41", authorLabel = "Ops", authorKind = QuotedMessage.BOT, authorBotId = "ops"),
            GoatBotEntry.Bot("n-1", "Done", 1L, hostMessageId = "notify:41").quoted("Ops", "ops", "나"),
        )
        assertEquals(
            QuotedMessage("Why?", "crq-1", authorLabel = "나", authorKind = QuotedMessage.PERSON),
            GoatBotEntry.User("m-1", "Why?", 1L, GoatBotDelivery.SENT, quote = quote, hostMessageId = "crq-1").quoted("Ops", "ops", "나"),
        )
        assertNotEquals("A row that was never named is quoted without an id", "m-2", GoatBotEntry.Bot("m-2", "Done", 1L).quoted("Ops", null, "나")!!.messageId)
        assertFalse(JSONObject(QuotedReplies.json(GoatBotEntry.Bot("m-2", "Done", 1L).quoted("Ops", null, "나")!!)!!).has("messageId"))
        assertTrue(GoatBotEntry.Event("e", "Reset", 1L).quoted("Ops", null, "나") == null)
    }
}
