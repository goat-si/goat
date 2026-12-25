package si.goat.mobile

import android.app.Application
import android.content.Context
import android.content.SharedPreferences
import androidx.lifecycle.ViewModelStore
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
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
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.bots.chat.GoatBotChatTab
import si.goat.mobile.features.bots.chat.GoatBotComposerTarget
import si.goat.mobile.features.bots.chat.GoatBotDraftAttachment
import si.goat.mobile.features.bots.chat.GoatBotFullFixtures
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotFullSnapshot
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.bots.chat.draftKey
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.threads.detail.SharedPreferencesThreadDraftPersistence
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
        var fails = false

        override suspend fun loadSnapshot() = M4CResult.Success(now)
        override suspend fun refreshFromLocalState() = M4CResult.Success(now)
        override suspend fun selectChatTab(tabId: String, threadId: String): M4CResult<GoatBotFullSnapshot> {
            now = now.copy(activeChatTabId = tabId, activeThreadId = threadId)
            return M4CResult.Success(now)
        }
        override suspend fun sendMessage(text: String): M4CResult<GoatBotFullSnapshot> {
            sent += text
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
        model.second()
        assertTrue(model.uiState.value.attachments.isEmpty())
        assertNull(model.uiState.value.composerTarget)
        model.first()
        assertEquals(listOf(photo), model.uiState.value.attachments)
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
