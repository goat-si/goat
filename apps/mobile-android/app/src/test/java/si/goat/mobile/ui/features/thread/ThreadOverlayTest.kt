package si.goat.mobile.ui.features.thread

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.features.threads.detail.threadFeedBottomPadding

class ThreadOverlayTest {
    @Test fun previewChipsReserveTheFloatingControlCoverageOnlyWhenVisible() {
        assertEquals(12, threadFeedBottomPadding(false))
        assertEquals(66, threadFeedBottomPadding(true))
    }
}
