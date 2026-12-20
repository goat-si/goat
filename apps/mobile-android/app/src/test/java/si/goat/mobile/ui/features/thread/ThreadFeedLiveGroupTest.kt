package si.goat.mobile.ui.features.thread

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedRun
import si.goat.mobile.features.threads.ThreadFeedRunStatus
import si.goat.mobile.features.threads.ThreadFeedSource
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.features.threads.detail.ThreadFeedDisclosure
import si.goat.mobile.features.threads.detail.ThreadFeedPresenter
import si.goat.mobile.features.threads.detail.ThreadFeedRow

class ThreadFeedLiveGroupTest {
    @Test fun liveGroupUsesLatestActiveLabelAndLastToolOutcome() {
        val failed = ThreadFeedActivity(
            "failed", 1, "r", kind = ThreadFeedItemKind.COMMAND_EXECUTION,
            lifecycle = ThreadFeedLifecycle.FAILED, label = "Failed",
        )
        val active = failed.copy(
            id = "active", createdAt = 2, lifecycle = ThreadFeedLifecycle.IN_PROGRESS,
            label = "Running", liveLabel = "Running now",
        )
        val completed = failed.copy(id = "done", createdAt = 3, lifecycle = ThreadFeedLifecycle.COMPLETED)
        val source = ThreadFeedSource(
            listOf(failed, active, completed).map { ThreadFeedSourceEntry.Activity(it) },
            ThreadFeedRun("r", ThreadFeedRunStatus.RUNNING), activeWorkStartedAt = 1,
        )
        val group = ThreadFeedPresenter.rows(source, ThreadFeedDisclosure())
            .filterIsInstance<ThreadFeedRow.WorkGroup>().single()
        assertEquals("Running now", group.summary)
        assertFalse(group.hasFailure)
    }
}
