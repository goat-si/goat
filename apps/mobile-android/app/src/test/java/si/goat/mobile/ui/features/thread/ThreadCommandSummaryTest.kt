package si.goat.mobile.ui.features.thread

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedCommandAction
import si.goat.mobile.features.threads.ThreadFeedCommandActionType
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedToolAction
import si.goat.mobile.features.threads.detail.summarizeThreadWork

class ThreadCommandSummaryTest {
    @Test fun mixedCommandActionsCountEachSearchAndListAndDeduplicateReads() {
        fun action(type: ThreadFeedCommandActionType, path: String? = null) = ThreadFeedCommandAction(type, path)
        fun command(id: String, actions: List<ThreadFeedCommandAction>) =
            ThreadFeedActivity(
                id, 0, "r", kind = ThreadFeedItemKind.COMMAND_EXECUTION,
                lifecycle = ThreadFeedLifecycle.COMPLETED, action = ThreadFeedToolAction.COMMAND, label = id,
                commandActions = actions,
            )
        val commands = listOf(
            command("first", listOf(
                action(ThreadFeedCommandActionType.READ, "a"), action(ThreadFeedCommandActionType.READ, "b"),
                action(ThreadFeedCommandActionType.LIST), action(ThreadFeedCommandActionType.LIST),
            )),
            command("second", listOf(
                action(ThreadFeedCommandActionType.READ, "a"),
                action(ThreadFeedCommandActionType.SEARCH), action(ThreadFeedCommandActionType.SEARCH),
            )),
        )
        assertEquals("Explored 2 files, 2 searches, 2 lists", summarizeThreadWork(commands).summary)
    }
}
