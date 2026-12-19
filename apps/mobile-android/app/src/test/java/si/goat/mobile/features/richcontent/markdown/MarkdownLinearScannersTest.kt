package si.goat.mobile.features.richcontent.markdown

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import kotlin.random.Random

/**
 * The linear scanners against the regexes they replace (kept here as the reference), on random short input where the
 * old patterns are still cheap, and on 200,000-character adversarial lines where the work is counted through a
 * CharSequence wrapper: every read is a call, so no wall clock is involved.
 */
class MarkdownLinearScannersTest {
    private class Budget : RuntimeException()

    private class Counting(private val s: String, private val limit: Long) : CharSequence {
        var reads = 0L
        override val length: Int get() = s.length
        override fun get(index: Int): Char {
            if (++reads > limit) throw Budget()
            return s[index]
        }
        override fun subSequence(startIndex: Int, endIndex: Int): CharSequence = s.subSequence(startIndex, endIndex)
        override fun toString(): String = s
    }

    private val bt = "\u0060"
    private val oldFence = Regex("^ {0,3}(" + bt + "{3,}|~{3,})([^\\r\\n]*)$")
    private val oldFenceLine = Regex("^ {0,3}(" + bt + "{3,}|~{3,})(.*)$")
    private val oldHeading = Regex("^ {0,3}(#{1,6})(?:[ \\t]+(.*?))?[ \\t]*#*[ \\t]*$")
    private val oldBullet = Regex("^ {0,3}([-*+])[ \\t]+(.*)$")
    private val oldOrdered = Regex("^ {0,3}(\\d{1,9})[.)][ \\t]+(.*)$")
    private val oldDivider = Regex("^ {0,3}\\|?[ \\t]*:?-{1,}:?[ \\t]*(\\|[ \\t]*:?-{1,}:?[ \\t]*)*\\|?[ \\t]*$")
    private val oldTagOrComment = Regex("<!--[\\s\\S]*?-->|<\\/?[a-z](?:[^>\"']|\"[^\"]*\"|'[^']*')*>", RegexOption.IGNORE_CASE)
    private val oldAnyTag = Regex("<[^>]*>")
    private val oldImage = Regex("!\\[([^\\]]*)]\\(\\s*(<[^>]*>|[^)\\s]+)(?:\\s+\"([^\"]*)\")?\\s*\\)")
    private val oldSvgOpen = Regex("<svg\\b([^>]*)>", setOf(RegexOption.IGNORE_CASE, RegexOption.DOT_MATCHES_ALL))
    private val oldSvgAttr = Regex("\\b(width|height|viewBox)\\s*=\\s*(?:\"([^\"]*)\"|'([^']*)')", RegexOption.IGNORE_CASE)
    private val oldTrailing = Regex("[. ]+$")

    private fun randomText(random: Random, alphabet: String, maxLen: Int): String {
        val len = random.nextInt(maxLen + 1)
        return buildString { repeat(len) { append(alphabet[random.nextInt(alphabet.length)]) } }
    }

    @Test
    fun linePatternsMatchTheOldRegexesOnRandomLines() {
        val random = Random(20261219)
        val alphabet = " \t#" + bt + "~-*+|:.1a)x\r\n\u2028"
        repeat(40_000) {
            val line = randomText(random, alphabet, 14)
            assertEquals(line, oldFence.matchEntire(line)?.groupValues, MARKDOWN_FENCE_OPEN.matchEntire(line)?.groupValues)
            assertEquals(line, oldFence.matches(line), MARKDOWN_FENCE_OPEN.matches(line))
            assertEquals(line, oldFenceLine.matchEntire(line)?.groupValues, MARKDOWN_FENCE_LINE.matchEntire(line)?.groupValues)
            assertEquals(line, oldBullet.matchEntire(line)?.groupValues, MARKDOWN_BULLET.matchEntire(line)?.groupValues)
            assertEquals(line, oldOrdered.matchEntire(line)?.groupValues, MARKDOWN_ORDERED.matchEntire(line)?.groupValues)
            assertEquals(line, oldDivider.matches(line), MARKDOWN_TABLE_DIVIDER.matches(line))
            val old = oldHeading.matchEntire(line)
            val new = matchAtxHeading(line)
            assertEquals(line, old?.groupValues?.get(1)?.length, new?.level)
            assertEquals(line, old?.groupValues?.get(2), new?.text)
        }
    }

    @Test
    fun inlineScannersMatchTheOldRegexesOnRandomText() {
        val random = Random(42)
        val htmlAlphabet = "<>!-/aZ\"' =x\n"
        val imageAlphabet = "![]()<>\" a\tx"
        val svgAlphabet = "<svgSVGwidthheightviewBox=\"' 1x>_"
        repeat(30_000) {
            val html = randomText(random, htmlAlphabet, 16)
            val oldMatches = generateSequence(oldTagOrComment.find(html, 0)) { m -> if (m.range.last + 1 > html.length) null else oldTagOrComment.find(html, m.range.last + 1) }
                .map { it.range }.toList()
            val scanner = HtmlTagOrCommentScanner(html)
            val newMatches = generateSequence(scanner.find(0)) { r -> scanner.find(r.last + 1) }.toList()
            assertEquals(html, oldMatches, newMatches)
            assertEquals(html, oldAnyTag.replace(html, ""), stripHtmlTags(html))

            val image = randomText(random, imageAlphabet, 16)
            val oldImages = oldImage.findAll(image).map { listOf(it.range.toString()) + it.groupValues.drop(1) }.toList()
            val newImages = findMarkdownImageSpans(image).map { listOf(it.range.toString(), it.alt, it.url, it.title) }
            assertEquals(image, oldImages, newImages)

            val svg = randomText(random, svgAlphabet, 18)
            assertEquals(svg, oldSvgOpen.find(svg)?.groupValues?.get(1), findSvgOpenTagAttributes(svg))
            val oldAttrs = oldSvgAttr.findAll(svg).map { it.groupValues[1] to it.groupValues[2].ifEmpty { it.groupValues[3] } }.toList()
            assertEquals(svg, oldAttrs, findSvgSizeAttributes(svg).map { it.name to it.value })

            val name = randomText(random, ". a\r\n\u2028", 8)
            assertEquals(name, oldTrailing.replace(name, ""), removeTrailingDotsAndSpaces(name))
        }
    }

    private val n = 200_000

    // N17-204: a fence tag followed by U+00A0 is split there, as RN's splitLiveVisualBlocks does, so the card it
    // budgets also renders as a card.
    @Test
    fun fenceInfoSplitsOnJavaScriptWhitespace() {
        assertEquals("genui", fenceInfoLanguage("genui\u00A0title=x"))
        assertEquals("title=x", fenceInfoMeta("genui\u00A0title=x"))
        assertEquals("interactive-card", fenceInfoLanguage("\uFEFF INTERACTIVE-CARD\u2003wide "))
        assertEquals("wide", fenceInfoMeta("\uFEFF INTERACTIVE-CARD\u2003wide "))
        assertEquals("kotlin", fenceInfoLanguage("kotlin"))
        assertEquals("", fenceInfoMeta("kotlin"))
        assertEquals("", fenceInfoLanguage("   "))
    }

    private fun bounded(input: String, perChar: Long = 24, block: (CharSequence) -> Unit) {
        val counting = Counting(input, perChar * input.length + 1_000)
        try {
            block(counting)
        } catch (e: Budget) {
            throw AssertionError("more than " + perChar + " reads per character on an adversarial input of " + input.length)
        }
        assertTrue(counting.reads <= perChar * input.length + 1_000)
    }

    @Test
    fun adversarialLinesStayLinear() {
        val ticks = bt.repeat(n) + "\rx"
        bounded(ticks) { MARKDOWN_FENCE_OPEN.matches(it); MARKDOWN_FENCE_OPEN.find(it) }
        bounded(ticks) { MARKDOWN_FENCE_LINE.matches(it); MARKDOWN_FENCE_LINE.find(it) }
        bounded("~".repeat(n) + "\rx") { MARKDOWN_FENCE_OPEN.matches(it) }
        bounded("# " + " ".repeat(n) + "\rx") { matchAtxHeading(it) }
        bounded("# a" + " ".repeat(n) + "b") { matchAtxHeading(it) }
        bounded("#" + " #".repeat(n / 2) + "x") { matchAtxHeading(it) }
        bounded("- " + " ".repeat(n) + "\rx") { MARKDOWN_BULLET.matches(it) }
        bounded("1." + " ".repeat(n) + "\rx") { MARKDOWN_ORDERED.matches(it) }
        bounded("-" + " ".repeat(n) + "\rx") { MARKDOWN_TABLE_DIVIDER.matches(it) }
        bounded("|" + "-| ".repeat(n / 3) + "x") { MARKDOWN_TABLE_DIVIDER.matches(it) }
    }

    @Test
    fun adversarialInlineTextStaysLinear() {
        for (input in listOf("<".repeat(n), "<a".repeat(n / 2), "<!--".repeat(n / 4), "<a \"".repeat(n / 4), "<a '\"".repeat(n / 5))) {
            bounded(input) { text ->
                val scanner = HtmlTagOrCommentScanner(text)
                var r = scanner.find(0)
                while (r != null) r = scanner.find(r.last + 1)
            }
            bounded(input) { stripHtmlTags(it) }
        }
        for (input in listOf("![a](".repeat(n / 5), "![a](x".repeat(n / 6), "![".repeat(n / 2) + "a](" + " ".repeat(n), "![a](<".repeat(n / 6), "![a](x \"".repeat(n / 8))) {
            bounded(input, perChar = 40) { findMarkdownImageSpans(it) }
        }
        for (input in listOf("<svg ".repeat(n / 5), "<svgx".repeat(n / 5), "width=\"".repeat(n / 7), "width ='".repeat(n / 8) + "\"")) {
            bounded(input) { findSvgOpenTagAttributes(it) }
            bounded(input) { findSvgSizeAttributes(it) }
        }
    }
}
