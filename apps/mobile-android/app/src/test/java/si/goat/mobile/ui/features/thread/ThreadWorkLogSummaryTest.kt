package si.goat.mobile.ui.features.thread

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedToolAction
import si.goat.mobile.features.threads.detail.ThreadWorkGlyph
import si.goat.mobile.features.threads.detail.formatThreadWorkDuration
import si.goat.mobile.features.threads.detail.summarizeThreadWork
import si.goat.mobile.features.threads.detail.threadWorkGlyph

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

    @Test fun exploredMergesReadSearchAndList() {
        val items = listOf(
            item("1", ThreadFeedToolAction.READ, listOf("a")),
            item("2", ThreadFeedToolAction.READ, listOf("a", "b")),
            item("3", ThreadFeedToolAction.CODE_SEARCH),
            item("4", ThreadFeedToolAction.LIST),
        )
        assertEquals("Explored 2 files, 1 search, 1 list", summarizeThreadWork(items).summary)
        assertEquals(ThreadWorkGlyph.SEARCH, threadWorkGlyph(items))
        assertEquals(ThreadWorkGlyph.FILE, threadWorkGlyph(listOf(items.first())))
    }

    @Test fun threePhrasesSummarizeRemainingActions() {
        val items = listOf(
            item("1", ThreadFeedToolAction.COMMAND), item("2", ThreadFeedToolAction.EDIT),
            item("3", ThreadFeedToolAction.SEARCH), item("4", ThreadFeedToolAction.OTHER),
            item("5", ThreadFeedToolAction.UPDATE),
        )
        assertEquals(
            "Ran 1 command, changed 1 file, searched the web 1 time, and performed 2 other actions",
            summarizeThreadWork(items).summary,
        )
    }
}
