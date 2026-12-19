package si.goat.mobile.features.richcontent.markdown

import androidx.compose.ui.graphics.Color
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.richcontent.math.InlineMathSpan
import si.goat.mobile.features.richcontent.math.matchInlineMath

/**
 * Audit N9-104: inline `$...$` formulas render as math when math rendering is on, as RN's md4c `latexMath` does
 * (EnrichedMarkdownText.tsx:314-317). Prices, unbalanced dollars, escaped dollars, code spans and TeX outside the
 * native subset stay text, and with the setting off every dollar stays text.
 */
class InlineMathTest {
    private val colors = InlineMarkdownColors(Color.Blue, Color.Black, Color.LightGray)

    private fun formulas(markdown: String, math: Boolean = true): List<String> {
        val text = inlineMarkdown(markdown, colors, mathEnabled = math)
        return text.getStringAnnotations(INLINE_MATH_TAG, 0, text.length).map { it.item }
    }

    @Test
    fun spansFollowTheMd4cRules() {
        assertEquals(InlineMathSpan("x^2", 5), matchInlineMath("\$x^2\$", 0))
        assertEquals(InlineMathSpan("a+b", 7), matchInlineMath("\$\$a+b\$\$", 0))
        assertNull("opener before a space", matchInlineMath("\$ x\$", 0))
        assertNull("closer after a space", matchInlineMath("\$x \$", 0))
        assertNull("no closer", matchInlineMath("\$x", 0))
        assertNull("not across lines", matchInlineMath("\$x\ny\$", 0))
        assertNull("empty", matchInlineMath("\$\$", 0))
    }

    @Test
    fun formulasBecomePlaceholdersWithTheirTex() {
        assertEquals(listOf("x^2", "\\frac{1}{2}"), formulas("Area \$x^2\$ and half \$\\frac{1}{2}\$."))
        val text = inlineMarkdown("Area \$x^2\$ here", colors, mathEnabled = true)
        assertEquals("Area x^2 here", text.text)
    }

    @Test
    fun dollarsThatAreNotFormulasStayText() {
        assertTrue(formulas("It costs \$5 and \$10 today").isEmpty())
        assertEquals("It costs \$5 and \$10 today", inlineMarkdown("It costs \$5 and \$10 today", colors, mathEnabled = true).text)
        assertTrue("escaped", formulas("\\\$x\$").isEmpty())
        assertEquals("\$x\$", inlineMarkdown("\\\$x\$", colors, mathEnabled = true).text)
        assertTrue("code span", formulas("`\$x\$`").isEmpty())
        assertTrue("outside the subset", formulas("\$\\unknowncommand{x}\$").isEmpty())
    }

    @Test
    fun withMathOffEveryDollarStaysText() {
        assertTrue(formulas("Area \$x^2\$", math = false).isEmpty())
        assertEquals("Area \$x^2\$", inlineMarkdown("Area \$x^2\$", colors, mathEnabled = false).text)
        assertFalse(formulas("Area \$x^2\$", math = true).isEmpty())
    }

    @Test(timeout = 10_000)
    fun aLongRunOfUnclosedDollarsIsLinear() {
        // Each dollar is scanned once up to the next one, so 100,000 of them stay well inside the timeout.
        assertTrue(formulas("\$a ".repeat(100_000)).isEmpty())
    }
}
