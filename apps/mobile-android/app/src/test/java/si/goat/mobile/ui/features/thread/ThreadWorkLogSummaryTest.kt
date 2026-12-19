package si.goat.mobile.ui.features.thread

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.core.*

class ThreadWorkLogSummaryTest {
    private fun item(id: String, action: ThreadFeedToolAction, files: List<String> = emptyList()) =
        ThreadFeedActivity(id, 0, "r", kind = ThreadFeedItemKind.COMMAND_EXECUTION, lifecycle = ThreadFeedLifecycle.COMPLETED, action = action, label = id, changedFiles = files)

    @Test fun durationMatchesMobileFormatting() {
        assertEquals("850ms", formatThreadWorkDuration(850.0))
        assertEquals("4.2s", formatThreadWorkDuration(4200.0))
        assertEquals("42s", formatThreadWorkDuration(42000.0))
        assertEquals("1m 5s", formatThreadWorkDuration(65000.0))
        assertEquals("1h 2m 0s", formatThreadWorkDuration(3720000.0))
    }

    @Test fun distinctFilesCountOnceAndActionsJoinNaturally() {
        val entries = listOf(item("1", ThreadFeedToolAction.EDIT, listOf("a")), item("2", ThreadFeedToolAction.EDIT, listOf("a", "b")), item("3", ThreadFeedToolAction.COMMAND))
        assertEquals("Changed 2 files and ran 1 command", summarizeThreadWork(entries).summary)
    }

    @Test fun thoughtsCountSeparatelyFromTools() {
        val thought = ThreadFeedActivity("1", 0, "r", kind = ThreadFeedItemKind.REASONING, lifecycle = ThreadFeedLifecycle.COMPLETED, label = "thought")
        assertEquals("Thought (×2)", summarizeThreadWork(listOf(thought, thought.copy(id = "2"))).summary)
    }
}
