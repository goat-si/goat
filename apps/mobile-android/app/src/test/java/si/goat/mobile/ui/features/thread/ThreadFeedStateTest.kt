package si.goat.mobile.ui.features.thread

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.threads.ThreadFeedRun
import si.goat.mobile.features.threads.ThreadFeedRunStatus
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.ThreadFeedActivity
import si.goat.mobile.features.threads.ThreadFeedItem
import si.goat.mobile.features.threads.ThreadFeedItemKind
import si.goat.mobile.features.threads.ThreadFeedLifecycle
import si.goat.mobile.features.threads.ThreadFeedMessage
import si.goat.mobile.features.threads.ThreadFeedSource
import si.goat.mobile.features.threads.ThreadFeedSourceEntry
import si.goat.mobile.features.threads.ThreadMessageKind
import org.junit.Assert.assertEquals
import si.goat.mobile.features.threads.detail.ThreadFeedDisclosure
import si.goat.mobile.features.threads.detail.ThreadFeedPresenter
import si.goat.mobile.features.threads.detail.ThreadFeedRow
import si.goat.mobile.features.threads.detail.ThreadFeedState

class ThreadFeedStateTest {
    @Test fun foldsStartClosedAndPreviousRunClosesWhenLatestChanges() {
        val state = ThreadFeedState()
        assertFalse(state.isRunFoldExpanded("first"))
        state.observeLatestRun(ThreadFeedRun("first", ThreadFeedRunStatus.RUNNING))
        state.toggleRunFold("first")
        assertTrue(state.isRunFoldExpanded("first"))
        state.observeLatestRun(ThreadFeedRun("next", ThreadFeedRunStatus.RUNNING))
        assertFalse(state.isRunFoldExpanded("first"))
    }

    @Test fun interruptedRunningTurnOpensItsFold() {
        val state = ThreadFeedState()
        state.observeLatestRun(ThreadFeedRun("r", ThreadFeedRunStatus.RUNNING))
        state.observeLatestRun(ThreadFeedRun("r", ThreadFeedRunStatus.INTERRUPTED, completedAt = 1))
        assertTrue(state.isRunFoldExpanded("r"))
    }

    @Test fun loneRowCarriesOpenStateToItsGroup() {
        val state = ThreadFeedState()
        state.toggleWorkRow("row", "group")
        assertTrue(state.isWorkRowExpanded("row"))
        assertTrue(state.isWorkGroupExpanded("group"))
        state.toggleWorkRow("row", "group")
        assertFalse(state.isWorkRowExpanded("row"))
        assertFalse(state.isWorkGroupExpanded("group"))
    }

    @Test fun presenterKeepsKeysWhenFoldOpensAndCachesIdenticalSnapshots() {
        val activity = ThreadFeedActivity("a", 100, "r", kind = ThreadFeedItemKind.COMMAND_EXECUTION, lifecycle = ThreadFeedLifecycle.COMPLETED, label = "Ran command")
        val message = ThreadFeedMessage(ThreadFeedItem("reply", ThreadMessageKind.ASSISTANT, "Bot", "Done", "now"), "r", createdAt = 200)
        val source = ThreadFeedSource(listOf(ThreadFeedSourceEntry.Activity(activity), ThreadFeedSourceEntry.Message(message)), ThreadFeedRun("r", ThreadFeedRunStatus.COMPLETED, startedAt = 0, completedAt = 200))
        val state = ThreadFeedState()
        val collapsed = state.rows(source)
        val count = state.presentationCount
        assertEquals(collapsed, state.rows(source))
        assertEquals(count, state.presentationCount)
        state.toggleRunFold("r")
        val expanded = state.rows(source)
        assertTrue(collapsed.any { row -> expanded.any { it.key == row.key } })
        assertTrue(expanded.size > collapsed.size)
    }

    @Test fun runlessSettledReplyShowsFooterAndStreamingReplyDoesNot() {
        val prompt = ThreadFeedMessage(ThreadFeedItem("prompt", ThreadMessageKind.USER, "You", "Hi", "now"), null, createdAt = 1)
        val reply = ThreadFeedMessage(ThreadFeedItem("reply", ThreadMessageKind.ASSISTANT, "Bot", "Hi", "now"), null, createdAt = 2)
        fun rows(reply: ThreadFeedMessage) = ThreadFeedPresenter.rows(ThreadFeedSource(listOf(ThreadFeedSourceEntry.Message(prompt), ThreadFeedSourceEntry.Message(reply))), ThreadFeedDisclosure())
        assertTrue((rows(reply).last() as ThreadFeedRow.Message).showsAssistantMeta)
        assertFalse((rows(reply.copy(item = reply.item.copy(isStreaming = true))).last() as ThreadFeedRow.Message).showsAssistantMeta)
    }

    @Test fun streamingDeltasDoNotRerunPresenter() {
        val client = PreviewGoatCoreClient()
        val threadId = "thread-m3b"
        val state = ThreadFeedState()
        val source = client.observeThread(threadId).value!!.feed!!
        val first = state.rows(source)
        repeat(20) { index ->
            client.emitStreamingDelta(threadId, "delta $index")
            assertEquals(first, state.rows(client.observeThread(threadId).value!!.feed!!))
        }
        assertEquals("delta 19", client.observeStreamingDelta(threadId).value)
        assertEquals(1, state.presentationCount)
    }
}
