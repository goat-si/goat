package si.goat.mobile.ui.features.thread

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.*

class ThreadLiveFeedPresenterTest {
    private val prompt = ThreadFeedSourceEntry.Message(
        ThreadFeedMessage(
            ThreadFeedItem("prompt", ThreadMessageKind.USER, "You", "Hello", "now"),
            "run",
            createdAt = 0,
        ),
    )

    private fun activity(id: String, lifecycle: ThreadFeedLifecycle) = ThreadFeedSourceEntry.Activity(
        ThreadFeedActivity(
            id, 1, "run", kind = ThreadFeedItemKind.COMMAND_EXECUTION,
            lifecycle = lifecycle, action = ThreadFeedToolAction.COMMAND,
            label = "Ran $id", liveLabel = "Running $id",
        ),
    )

    private fun rows(vararg entries: ThreadFeedSourceEntry): List<ThreadFeedRow> =
        ThreadFeedPresenter.rows(
            ThreadFeedSource(
                entries.toList(), ThreadFeedRun("run", ThreadFeedRunStatus.RUNNING, startedAt = 0),
                activeWorkStartedAt = 0,
            ),
            ThreadFeedDisclosure(),
        )

    @Test fun workingFollowsPromptAndLiveActivityReplacesThinking() {
        val rows = rows(prompt, activity("first", ThreadFeedLifecycle.COMPLETED),
            activity("second", ThreadFeedLifecycle.IN_PROGRESS))
        assertTrue(rows[0] is ThreadFeedRow.Message)
        assertTrue(rows[1] is ThreadFeedRow.Working)
        val group = rows[2] as ThreadFeedRow.WorkGroup
        assertEquals("Running second", group.summary)
        assertTrue(group.live)
        assertFalse(rows.any { it is ThreadFeedRow.Thinking })
    }

    @Test fun thinkingFollowsPromptWhenNoOutputHasArrived() {
        val rows = rows(prompt)
        assertEquals(3, rows.size)
        assertTrue(rows[0] is ThreadFeedRow.Message)
        assertTrue(rows[1] is ThreadFeedRow.Working)
        assertTrue(rows[2] is ThreadFeedRow.Thinking)
    }
}
