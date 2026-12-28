package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.Composable
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.Beta22TestScreen
import si.goat.mobile.core.ffi.RustSideChatState
import si.goat.mobile.core.models.ThreadSummary
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.features.threads.ThreadSideChat
import si.goat.mobile.features.threads.ThreadSideChats

/** The side chats of a main thread on its one status line above the composer, and the list behind it. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], application = android.app.Application::class)
class ThreadSideChatsLineTest {
    private val goal = ThreadGoal("Ship the beta", "active", tokensUsed = 12_000, tokenBudget = 50_000, timeUsedSeconds = 3_900, checks = 2)
    private val noWork = ThreadStatusLineState(null, false, ThreadRunningWork())

    private fun chat(id: String, state: RustSideChatState = RustSideChatState.IDLE) = ThreadSideChat(
        ThreadSummary(id = id, title = "Chat $id", projectName = "", environmentName = "", updatedRelativeLabel = "", lastMessagePreview = "Answer $id"), state,
    )

    private fun shown(content: @Composable () -> Unit, check: (Beta22TestScreen) -> Unit) {
        val screen = Beta22TestScreen { GoatNativeTheme { Column { content() } } }
        try {
            screen.settle()
            check(screen)
        } finally {
            screen.close()
        }
    }

    private fun line(sideChats: ThreadSideChats, line: ThreadStatusLineState, taps: MutableList<String>): @Composable () -> Unit = {
        ThreadStatusLine(line, isStopping = false, canStop = true, onOpen = { taps += "work" }, onStop = {}, sideChats = sideChats, onOpenSideChats = { taps += "side" })
    }

    @Test
    fun aloneItIsTheWholeLine() {
        val taps = mutableListOf<String>()
        shown(line(ThreadSideChats(listOf(chat("a", RustSideChatState.NEW_ANSWER)), RustSideChatState.NEW_ANSWER), noWork, taps)) { screen ->
            assertTrue("Side chat" in screen.texts() && "New answer" in screen.texts())
            assertFalse(screen.hasTag("thread_status_line_text"))
            assertTrue(screen.sizesOf("thread_side_chats").single().second >= 48f)
            screen.clickTag("thread_side_chats")
            assertEquals(listOf("side"), taps)
        }
    }

    @Test
    fun besideOtherWorkItKeepsItsOwnTapOnTheSameLine() {
        val taps = mutableListOf<String>()
        val chats = ThreadSideChats(listOf(chat("a"), chat("b", RustSideChatState.WORKING)), RustSideChatState.WORKING)
        shown(line(chats, ThreadStatusLineState(goal, isWorking = true, ThreadRunningWork()), taps)) { screen ->
            assertEquals("one line", 1, screen.sizesOf("thread_status_line").size)
            assertTrue(screen.has("Side chats: 2 · Working"))
            assertTrue("a dot says that there is something to see", screen.hasTag("thread_side_chats_dot"))
            assertTrue(screen.sizesOf("thread_side_chats").single().let { it.first >= 48f && it.second >= 48f })
            screen.clickTag("thread_side_chats")
            screen.click(screen.texts().first { "12" in it })
            assertEquals(listOf("side", "work"), taps)
        }
    }

    @Test
    fun withoutSideChatsTheLineIsAsBefore() {
        shown(line(ThreadSideChats(), ThreadStatusLineState(goal, isWorking = true, ThreadRunningWork()), mutableListOf())) { screen ->
            assertFalse(screen.hasTag("thread_side_chats"))
        }
    }

    @Test
    fun theListOpensEachOneAndStartsAnother() {
        val events = mutableListOf<String>()
        val chats = ThreadSideChats(listOf(chat("a"), chat("b", RustSideChatState.NEEDS_YOU)), RustSideChatState.NEEDS_YOU)
        shown({ ThreadSideChatsList(chats, onOpen = { events += it.thread.id }, onStart = { events += "new" }, onClose = { events += "close" }) }) { screen ->
            assertTrue("Needs you" in screen.texts() && "Answer a" in screen.texts())
            screen.click("Chat b")
            screen.click("New side chat")
            assertEquals(listOf("close", "b", "close", "new"), events)
        }
    }

    @Test
    fun theMenuOffersAnotherOneOnlyBesideAnExistingOne() {
        val chrome = ThreadChromeSnapshot(threadId = "t", environmentId = "e", sideChat = ThreadSideChatRole.MainThread(canOpen = true))
        fun ids(destinations: ThreadChromeDestinations) = threadActionsMenuItems(chrome, destinations).map { it.id }.filter { it.startsWith("side-chat") }
        assertEquals(listOf("side-chat-open"), ids(ThreadChromeDestinations(openSideChat = {})))
        assertEquals(listOf("side-chat-open", "side-chat-new"), ids(ThreadChromeDestinations(openSideChat = {}, newSideChat = {})))
    }
}
