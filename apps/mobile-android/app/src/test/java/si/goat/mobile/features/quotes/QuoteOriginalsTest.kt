package si.goat.mobile.features.quotes

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.ffi.QuotedMessage
import si.goat.mobile.designsystem.theme.GoatThemePaletteId
import si.goat.mobile.designsystem.theme.GoatThemePalettes

@OptIn(ExperimentalCoroutinesApi::class)
class QuoteOriginalsTest {
    private val quote = QuotedMessage("Found it.", "msg-1")

    @Test
    fun theOriginalStandsOutForAMoment() = runTest {
        val highlight = QuoteHighlight(reducesMotion = false)
        val originals = QuoteOriginals(this, highlight, { false }) { if (it == "msg-1") "row-1" else null }
        originals.open(quote); runCurrent()
        assertEquals("row-1", highlight.rowId)
        assertNull(originals.inSheet)
        advanceUntilIdle()
        assertNull(highlight.rowId)
    }

    @Test
    fun aSecondTapDoesNotEndEarly() = runTest {
        val highlight = QuoteHighlight(reducesMotion = false)
        val originals = QuoteOriginals(this, highlight, { false }) { "row-1" }
        originals.open(quote); advanceTimeBy(1_500)
        originals.open(quote); advanceTimeBy(1_500)
        assertEquals("row-1", highlight.rowId)
        advanceUntilIdle()
    }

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

    @Test
    fun theInkIsReadableOnTheBubble() {
        fun contrast(a: Color, b: Color): Double {
            val (light, dark) = listOf(a.luminance() + 0.05, b.luminance() + 0.05).sortedDescending()
            return light / dark
        }
        for (colors in GoatThemePaletteId.entries.flatMap { id -> listOf(false, true).map { GoatThemePalettes.tokensFor(id, darkTheme = it) } }) for (surface in listOf(colors.groupedCard, colors.card, colors.screen)) {
            assertTrue("${contrast(colors.foregroundMuted, surface)}", contrast(colors.foregroundMuted, surface) >= 4.5)
        }
    }
}
