package si.goat.mobile.ui.features.thread

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.threads.OutboxMessageItem
import si.goat.mobile.features.threads.OutboxStatus
import si.goat.mobile.features.threads.ThreadFeedRun
import si.goat.mobile.features.threads.ThreadFeedRunStatus
import si.goat.mobile.features.threads.ThreadFeedSource
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.features.threads.detail.ThreadFeedDisclosure
import si.goat.mobile.features.threads.detail.ThreadFeedPresenter
import si.goat.mobile.features.threads.detail.ThreadFeedRow

class ThreadLiveFeedPresenterTest {
    private fun rows(vararg entries: ThreadFeedSourceEntry): List<ThreadFeedRow> =
        ThreadFeedPresenter.rows(
            ThreadFeedSource(
                entries.toList(), ThreadFeedRun("run", ThreadFeedRunStatus.RUNNING, startedAt = 0),
                activeWorkStartedAt = 0,
            ),
            ThreadFeedDisclosure(),
        )

    @Test fun pendingMessageRetriesOnlyExhaustedAttachmentUploads() {
        val pending = OutboxMessageItem(
            "pending", "thread", "hello", status = OutboxStatus.FAILED,
            errorReason = "Attachment upload failed. Retry to send this message.",
        )
        val source = ThreadFeedSource(emptyList(), outbox = listOf(pending))
        val row = ThreadFeedPresenter.rows(source, ThreadFeedDisclosure())
            .filterIsInstance<ThreadFeedRow.PendingMessage>()
            .single()
        assertTrue(row.canRetry)
        assertTrue(row.canCancel)
        val other = source.copy(outbox = listOf(pending.copy(errorReason = "Other failure")))
        assertFalse(
            ThreadFeedPresenter.rows(other, ThreadFeedDisclosure())
                .filterIsInstance<ThreadFeedRow.PendingMessage>().single().canRetry,
        )
    }
}
