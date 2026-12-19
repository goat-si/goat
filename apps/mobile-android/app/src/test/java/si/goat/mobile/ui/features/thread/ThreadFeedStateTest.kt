package si.goat.mobile.ui.features.thread

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.ThreadFeedRun
import si.goat.mobile.core.ThreadFeedRunStatus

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
}
