package si.goat.mobile.features.richcontent.markdown

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Review 8 round 2: a fence the feed's parser saw close is final even while the message still streams
 * (RN liveVisualBlocks.ts:229-235, isFinal = closed || !streaming), so a closed GenUI card turns interactive
 * before the reply ends. Lane A3 passes the closure it parsed.
 */
class RichFeedFenceClosureTest {
    @Test
    fun aClosedFenceInAStreamingMessageIsClosed() {
        val fence = richFeedFenceBlock(info = "genui", code = "{}", streaming = true, closed = true, sourceOffset = 4, budgetedGenUi = true)
        assertTrue(fence.closed)
        assertTrue(fence.budgetedGenUi)
    }

    @Test
    fun anOpenFenceInAStreamingMessageIsOpenAndASettledMessageClosesIt() {
        assertFalse(richFeedFenceBlock(info = "genui", code = "{", streaming = true, closed = false, sourceOffset = 0, budgetedGenUi = true).closed)
        assertTrue(richFeedFenceBlock(info = "genui", code = "{", streaming = false, closed = false, sourceOffset = 0, budgetedGenUi = true).closed)
    }
}
