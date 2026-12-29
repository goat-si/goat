package si.goat.mobile.features.quotes

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.ffi.QuotedMessage

@OptIn(ExperimentalCoroutinesApi::class)
class QuoteOriginalsTest {
    private val quote = QuotedMessage("Found it.", "msg-1")

    @Test
    fun whatIsNotHereOpensInASheet() = runTest {
        var asked = 0
        val originals = QuoteOriginals(this, QuoteHighlight(false), { it.isFromElsewhere("thr", setOf("env", "node")) }) { asked++; null }
        originals.open(quote); runCurrent()
        assertEquals("Not loaded", quote, originals.inSheet)
        originals.closeSheet()
        val other = quote.copy(sourceThreadId = "thr-other")
        originals.open(other); runCurrent()
        assertEquals("Another thread", other, originals.inSheet)
        assertEquals("Nobody looks for it here", 1, asked)
        originals.open(QuotedMessage("one")); runCurrent()
        assertEquals("one", originals.inSheet?.excerpt)
    }

    @Test
    fun aQuoteFromThisThreadIsHere() {
        assertFalse(quote.copy(sourceThreadId = "thr", sourceMachineId = "node").isFromElsewhere("thr", setOf("env", "node")))
        assertTrue("Equal thread ids on two machines", quote.copy(sourceThreadId = "thr", sourceMachineId = "far").isFromElsewhere("thr", setOf("env", "node")))
    }
}
