package si.goat.mobile

import android.app.Application
import android.content.Context
import android.content.SharedPreferences
import androidx.lifecycle.ViewModelStore
import androidx.test.core.app.ApplicationProvider
import java.io.File
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.setMain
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
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.bots.chat.GoatBotAttachmentResolution
import si.goat.mobile.features.bots.chat.GoatBotChatTab
import si.goat.mobile.features.bots.chat.GoatBotComposerTarget
import si.goat.mobile.features.bots.chat.GoatBotDelivery
import si.goat.mobile.features.bots.chat.GoatBotDraftAttachment
import si.goat.mobile.features.bots.chat.GoatBotEntry
import si.goat.mobile.features.bots.chat.GoatBotFullFixtures
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.GoatBotQueueCalls
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.bots.chat.addLinkedPrompt
import si.goat.mobile.features.bots.chat.draftKey
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.threads.detail.SharedPreferencesThreadDraftPersistence
import si.goat.mobile.features.threads.detail.ThreadDraftHandOver
import si.goat.mobile.features.threads.detail.ThreadDraftStore

/** AND-B33-L5: unsent words of a bot chat stay in that chat, over tabs, bots and a restart (iOS Build31BotDraftTests). */
@OptIn(ExperimentalCoroutinesApi::class)
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = Application::class)
class Beta33BotDraftTest {
    private lateinit var file: SharedPreferences
    private lateinit var store: ThreadDraftStore

    @Before fun setUp() {
        Dispatchers.setMain(UnconfinedTestDispatcher())
        file = ApplicationProvider.getApplicationContext<Context>().getSharedPreferences("b33-drafts", Context.MODE_PRIVATE)
        store = restarted()
    }

    @After fun tearDown() = Dispatchers.resetMain()

    /** A new process reads the drafts from the file. */
    private fun restarted() = ThreadDraftStore(persistence = SharedPreferencesThreadDraftPersistence(file))

    private class Computer(botId: String, tabs: List<GoatBotChatTab> = tabsOf(botId)) : GoatBotFullService by PreviewGoatBotFullService() {
        var now: GoatBotFullSnapshot = GoatBotFullFixtures.snapshot().copy(
            botId = botId, chatTabs = tabs, activeChatTabId = tabs.firstOrNull()?.tabId, activeThreadId = "thr_$botId", activeRunId = null,
        )
        val sent = mutableListOf<String>()
        var gate: CompletableDeferred<Unit>? = null
        var opens: CompletableDeferred<Unit>? = null
        var whileSending: suspend () -> Unit = {}
        var fails = false

        override suspend fun loadSnapshot() = M4CResult.Success(now)
        override suspend fun refreshFromLocalState() = M4CResult.Success(now)
        override suspend fun selectChatTab(tabId: String, threadId: String): M4CResult<GoatBotFullSnapshot> {
            now = now.copy(activeChatTabId = tabId, activeThreadId = threadId)
            return M4CResult.Success(now)
        }
        override suspend fun resolveProposal(proposalId: String, accept: Boolean): M4CResult<GoatBotFullSnapshot> {
            opens?.await()
            return M4CResult.Success(now)
        }
        override suspend fun openChat(threadId: String): M4CResult<GoatBotFullSnapshot> {
            opens?.await()
            return selectChatTab(now.chatTabs.first { it.threadId == threadId }.tabId, threadId)
        }
        override suspend fun sendMessage(text: String): M4CResult<GoatBotFullSnapshot> {
            sent += text
            whileSending()
            gate?.await()
            return if (fails) M4CResult.Failure(M4CServiceError.ValidationFailed("No")) else M4CResult.Success(now)
        }
    }

    private fun open(computer: Computer, drafts: ThreadDraftStore = store) =
        GoatBotFullViewModel(service = computer, draftStore = drafts).also { it.load() }

    private val GoatBotFullViewModel.box: String get() = uiState.value.composerText
    private fun GoatBotFullViewModel.second() = selectChatTab("tab_main_2", "thr_main_2")
    private fun GoatBotFullViewModel.first() = selectChatTab("tab_main", "thr_main")

    @Test fun everyChatKeepsItsOwnWords() {
        val model = open(Computer("main"))
        model.updateComposer("for the first chat")
        model.second()
        assertEquals("another chat starts empty", "", model.box)
        model.updateComposer("for the second chat")
        model.first()
        assertEquals("for the first chat", model.box)
        model.second()
        assertEquals("for the second chat", model.box)
        val ops = open(Computer("ops"))
        assertEquals("another bot starts empty", "", ops.box)
        ops.updateComposer("for ops")
        assertEquals("for the second chat", model.box)
    }

    @Test fun theWordsSurviveARestart() {
        val model = open(Computer("main"))
        model.updateComposer("Half a thought")
        model.second()
        model.updateComposer("Another one")
        val again = open(Computer("main"), restarted())
        assertEquals("Half a thought", again.box)
        again.second()
        assertEquals("Another one", again.box)
    }

    @Test fun sendingTakesTheWordsAwayAndAFailureKeepsThem() {
        val computer = Computer("main")
        val model = open(computer)
        computer.fails = true
        model.updateComposer("Done now")
        model.send()
        assertEquals("Done now", model.box)
        assertEquals("Done now", open(Computer("main"), restarted()).box)
        computer.fails = false
        model.send()
        assertEquals("", model.box)
        assertEquals("", open(Computer("main"), restarted()).box)
        assertEquals(listOf("Done now", "Done now"), computer.sent)
    }

    /** The computer can move to another chat while a message is on its way. */
    @Test fun aSentMessageLeavesNoDraftInTheChatItWasWrittenIn() {
        val computer = Computer("main")
        val model = open(computer)
        computer.gate = CompletableDeferred()
        model.updateComposer("On its way")
        model.send()
        computer.now = computer.now.copy(activeChatTabId = "tab_main_2", activeThreadId = "thr_main_2")
        computer.gate!!.complete(Unit)
        assertEquals("", model.box)
        model.first()
        assertEquals("it went out", "", model.box)
    }

    @Test fun filesAndTheRecipientStayWithTheirChatToo() {
        val model = open(Computer("main"))
        val photo = GoatBotDraftAttachment("p", "photo.jpg", "image/jpeg", 10L, "content://p", isImage = true)
        model.updateComposer("Deploy")
        model.setComposerTarget(GoatBotComposerTarget("ops", "Ops"))
        model.addAttachments(listOf(photo))
        val reading = CompletableDeferred<GoatBotAttachmentResolution>()
        model.importAttachments(model.uiState.value.snapshot?.draftKey, 1, "Too many files") { reading.await() }
        assertFalse(model.uiState.value.canSubmit)
        model.second()
        reading.complete(GoatBotAttachmentResolution(photo.copy(id = "late")))
        assertTrue(model.uiState.value.attachments.isEmpty())
        assertNull(model.uiState.value.composerTarget)
        model.first()
        assertEquals(listOf(photo, photo.copy(id = "late")), model.uiState.value.attachments)
        assertEquals("Ops", model.uiState.value.composerTarget?.name)
        // The words for Ops must not go to this chat's bot after a restart.
        assertEquals(GoatBotComposerTarget("ops", "Ops"), open(Computer("main"), restarted()).uiState.value.composerTarget)
    }

    @Test fun aDictationThatEndsLaterAddsToItsOwnChat() {
        val model = open(Computer("main"))
        model.updateComposer("Before.")
        val began = model.uiState.value.snapshot?.draftKey
        model.second()
        model.updateComposerOf(began, "Before. After.")
        assertEquals("", model.box)
        model.first()
        assertEquals("Before. After.", model.box)
    }

    /** The first answer of the computer may not name the tab yet. */
    @Test fun aChatThatLearnsItsTabKeepsTheWords() {
        val computer = Computer("main")
        val known = computer.now
        computer.now = known.copy(activeChatTabId = null)
        val model = open(computer)
        model.updateComposer("Typed early")
        computer.now = known
        model.load()
        assertEquals("Typed early", model.box)
        assertEquals(1, SharedPreferencesThreadDraftPersistence(file).loadAll().size)
    }

    @Test fun theSameChatOnAnotherScreenFollows() {
        val below = open(Computer("main"))
        val above = open(Computer("main"))
        above.updateComposer("newer")
        assertEquals("newer", below.box)
        above.send()
        assertEquals("sent words are not offered again", "", below.box)
    }

    // MARK: What else writes into the box

    @Test fun theTextOfALinkGoesToTheChatTheLinkOpens() {
        val computer = Computer("main")
        val model = open(computer)
        model.second()
        model.updateComposer("mine in the second")
        model.first()
        model.updateComposer("mine in the first")
        computer.opens = CompletableDeferred()
        model.openChat("thr_main_2")
        model.addLinkedPrompt("From the link")
        assertEquals("not in the chat that is still open", "mine in the first", model.box)
        computer.opens!!.complete(Unit)
        assertEquals("mine in the second\n\nFrom the link", model.box)
        model.first()
        assertEquals("mine in the first", model.box)
    }

    @Test fun aLinkThatOpensTheBotKeepsTheSavedDraft() {
        open(Computer("main")).updateComposer("Saved earlier")
        val model = GoatBotFullViewModel(service = Computer("main"), draftStore = restarted())
        model.addLinkedPrompt("From the link")
        assertEquals("", model.box)
        model.load()
        assertEquals("Saved earlier\n\nFrom the link", model.box)
    }

    @Test fun wordsTypedBeforeTheChatIsKnownJoinItsDraft() {
        open(Computer("main")).updateComposer("Saved earlier")
        val model = GoatBotFullViewModel(service = Computer("main"), draftStore = restarted())
        model.updateComposer("Typed at once")
        model.load()
        assertEquals("Saved earlier\n\nTyped at once", model.box)
    }

    /** The phone keeps showing a chat that another device closed, and the first tab then counts as the open one. */
    @Test fun aChatClosedElsewhereDoesNotTakeTheDraftOfTheFirstTab() {
        val computer = Computer("main")
        val model = open(computer)
        model.updateComposer("for the first chat")
        model.second()
        model.updateComposer("for the second chat")
        computer.now = computer.now.copy(chatTabs = computer.now.chatTabs.take(1), activeChatTabId = "tab_main")
        model.load()
        assertEquals("for the second chat", model.box)
        model.openChat("thr_main")
        assertEquals("for the first chat", model.box)
    }

    @Test fun aRecipientChosenFirstStaysWhileThePersonTypes() {
        val model = open(Computer("main"))
        val ops = GoatBotComposerTarget("ops", "Ops")
        model.setComposerTarget(ops)
        for (text in listOf("D", "De", "Deploy")) {
            model.updateComposer(text)
            assertEquals(text, model.box)
            assertEquals("after '$text'", ops, model.uiState.value.composerTarget)
        }
        assertEquals("ops", open(Computer("main"), restarted()).uiState.value.composerTarget?.botId)
        model.updateComposer("")
        assertEquals("an emptied box keeps its recipient", ops, model.uiState.value.composerTarget)
    }

    @Test fun wordsAddedAfterTheTapAreNotLost() {
        val computer = Computer("main")
        val model = open(computer)
        computer.opens = CompletableDeferred()
        model.updateComposer("hi")
        // Another change holds the chat, so the message waits for its turn.
        model.resolveProposal("p", accept = true)
        model.send()
        model.updateComposer("hi and more")
        computer.opens!!.complete(Unit)
        assertEquals(listOf("hi"), computer.sent)
        assertEquals("hi and more", model.box)
        assertEquals("hi and more", open(Computer("main"), restarted()).box)
    }

    @Test fun shortWordsJoinADraftThatContainsThem() {
        open(Computer("main")).updateComposer("Look at the ok button")
        val model = GoatBotFullViewModel(service = Computer("main"), draftStore = restarted())
        model.updateComposer("ok")
        model.load()
        assertEquals("Look at the ok button\n\nok", model.box)
    }

    @Test fun anotherScreenOfTheChatKeepsTheRecipient() {
        val computer = Computer("main")
        val below = open(computer)
        val above = open(Computer("main"))
        above.updateComposer("Deploy")
        above.setComposerTarget(GoatBotComposerTarget("ops", "Ops"))
        assertEquals("ops", below.uiState.value.composerTarget?.botId)
        below.load()
        assertEquals("ops", open(Computer("main"), restarted()).uiState.value.composerTarget?.botId)
    }

    @Test fun aMessageTakenBackReturnsToItsOwnChat() {
        val computer = Computer("main")
        val waiting = GoatBotEntry.User(id = "outbox-1", text = "Take me back", createdAtMillis = 1L, delivery = GoatBotDelivery.QUEUED)
        computer.now = computer.now.copy(entries = listOf(waiting))
        val cancelled = CompletableDeferred<CoreActionResult>()
        val calls = GoatBotQueueCalls(cancel = { _, _ -> cancelled.await() }, retry = { _, _ -> CoreActionResult.Accepted }, edit = { _, _, _ -> CoreActionResult.Accepted })
        val model = GoatBotFullViewModel(service = computer, queueCalls = calls, draftStore = store).also { it.load() }
        model.editFailedMessage("outbox-1")
        model.second()
        model.updateComposer("for the second chat")
        cancelled.complete(CoreActionResult.Accepted)
        assertEquals("for the second chat", model.box)
        model.first()
        assertEquals("Take me back", model.box)
    }

    /** The outbox holds the message before the send returns. A restart in between offers nothing that will go out anyway. */
    @Test fun aMessageTheOutboxHoldsIsNotOfferedAfterARestart() {
        val computer = Computer("main")
        computer.gate = CompletableDeferred()
        computer.whileSending = { currentCoroutineContext()[ThreadDraftHandOver]!!.onOutboxAccepted() }
        val model = open(computer)
        model.updateComposer("Once is enough")
        model.send()
        assertEquals("", open(Computer("main"), restarted()).box)
        computer.gate!!.complete(Unit)
        assertEquals("", model.box)
        assertEquals("", open(Computer("main"), restarted()).box)
    }

    @Test fun aKeyPressForTheChatThatJustClosedStaysThere() {
        val model = open(Computer("main"))
        model.updateComposer("one")
        val first = model.uiState.value.snapshot?.draftKey
        model.second()
        model.updateComposer("two")
        model.updateComposerOf(first, "one more")
        assertEquals("two", model.box)
        model.first()
        assertEquals("one more", model.box)
        // Every edit of the box names its chat.
        val source = File("src/main/java/si/goat/mobile/features/bots/chat/GoatBotTriggerPopover.kt").readText()
        assertFalse("viewModel.updateComposer(" in source)
    }

    /** Removing a computer clears every draft whose key names it. */
    @Test fun theKeyNamesTheComputerAndIsNotThatOfTheThread() {
        val snapshot = Computer("main").now
        val key = checkNotNull(snapshot.draftKey)
        assertEquals("env-studio", HostScopedThreadId.parse(key).environmentId)
        assertFalse(key == HostScopedThreadId.format("env-studio", "thr_main"))
        assertNull(snapshot.copy(activeChatTabId = null, activeThreadId = null).draftKey)
        assertNull(snapshot.copy(environmentId = null).draftKey)
    }

    private companion object {
        fun tabsOf(bot: String) = listOf(GoatBotChatTab("tab_$bot", "Main", "thr_$bot"), GoatBotChatTab("tab_$bot" + "_2", "Second", "thr_$bot" + "_2"))
    }
}
