package si.goat.mobile.features.richcontent.markdown

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** Display math blocks are found in one pass; unclosed openers never rescan the document (review round 5). */
class DisplayMathScanTest {
    @Test(timeout = 10_000)
    fun manyUnclosedOpenersParseAsTextWithoutRescanning() {
        val markdown = List(120_000) { "$$ x$it" }.joinToString("\n")
        val blocks = parseRichBlocks(markdown)
        assertTrue(blocks.none { it is RichBlock.MathDisplay })
        assertEquals(120_000, blocks.filterIsInstance<RichBlock.Paragraph>().sumOf { it.text.lines().size })
    }

    @Test
    fun aClosedBlockStillParsesAfterUnclosedLookingLines() {
        val blocks = parseRichBlocks("$$\n\\frac{a}{b}\n$$\n\ntext")
        val math = blocks.filterIsInstance<RichBlock.MathDisplay>().single()
        assertEquals("\\frac{a}{b}", math.tex)
    }
}
