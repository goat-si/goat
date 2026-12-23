package si.goat.mobile.features.richcontent.markdown

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class RichMarkdownBlocksTest {

    @Test
    fun fencesKeepInfoClosedFlagAndOffset() {
        val markdown = "Intro\n\n```live-html title=Report wide\n<p>hi</p>\n```\nAfter"
        val blocks = parseRichBlocks(markdown)
        val fence = blocks.filterIsInstance<RichBlock.Fence>().single()
        assertEquals("live-html", fence.language)
        assertEquals("title=Report wide", fence.meta)
        assertEquals("<p>hi</p>", fence.code)
        assertTrue(fence.closed)
        assertEquals(markdown.indexOf("```"), fence.sourceOffset)
        assertEquals(listOf("Intro", "After"), blocks.filterIsInstance<RichBlock.Paragraph>().map { it.text })
    }

    @Test
    fun anUnclosedFenceRunsToTheEndAndStaysOpen() {
        val fence = parseRichBlocks("```mermaid\nflowchart LR\n  A --> B").single() as RichBlock.Fence
        assertFalse(fence.closed)
        assertEquals("flowchart LR\n  A --> B", fence.code)
    }

    @Test
    fun aClosingFenceNeedsTheSameCharacterAndAtLeastTheOpeningLength() {
        val blocks = parseRichBlocks("````json\n{\"a\":1}\n```\n````")
        val fence = blocks.single() as RichBlock.Fence
        assertEquals("{\"a\":1}\n```", fence.code)
        assertTrue(fence.closed)
        assertTrue(isClosingFence("   ~~~  ", '~', 3))
        assertFalse(isClosingFence("```js", '`', 3))
    }

    @Test
    fun backtickFenceInfoWithABacktickIsNotAFence() {
        val blocks = parseRichBlocks("```a`b\ntext")
        assertTrue(blocks.none { it is RichBlock.Fence })
    }

    @Test
    fun headingsListsQuotesRulesAndTables() {
        val blocks = parseRichBlocks(
            "# Title\n\n- one\n- two\n  more\n\n3. c\n4. d\n\n> quoted\n> line\n\n---\n\n| A | B |\n|---|:-:|\n| 1 | 2 |",
        )
        assertEquals(RichBlock.Heading(1, "Title", 0), blocks[0])
        val bullets = blocks[1] as RichBlock.ListBlock
        assertFalse(bullets.ordered)
        assertEquals(listOf("one", "two\nmore"), bullets.items.map { it.toMarkdown() })
        val ordered = blocks[2] as RichBlock.ListBlock
        assertTrue(ordered.ordered)
        assertEquals(3, ordered.start)
        assertEquals("quoted\nline", (blocks[3] as RichBlock.Quote).text)
        assertTrue(blocks[4] is RichBlock.Rule)
        val table = blocks[5] as RichBlock.Table
        assertEquals(listOf("A", "B"), table.header)
        assertEquals(listOf(listOf("1", "2")), table.rows)
    }

    @Test
    fun tableCellsHonourEscapedPipes() {
        assertEquals(listOf("a|b", "c"), tableCells("| a\\|b | c |"))
    }
}

class RichMarkdownInlineTest {
    private val colors = InlineMarkdownColors(Color.Blue, Color.Black, Color.LightGray)

    @Test
    fun strongEmphasisCodeAndLinks() {
        val text = inlineMarkdown("Use **bold**, *em*, `code` and [docs](https://goat.si/docs).", colors)
        assertEquals("Use bold, em, code and docs.", text.text)
        val strong = text.spanStyles.first { it.item.fontWeight == FontWeight.SemiBold }
        assertEquals("bold", text.text.substring(strong.start, strong.end))
        val link = text.getStringAnnotations(LINK_TAG, 0, text.length).single()
        assertEquals("https://goat.si/docs", link.item)
        assertEquals("docs", text.text.substring(link.start, link.end))
    }

    @Test
    fun bareAndAngleLinksBecomeLinks() {
        val text = inlineMarkdown("See https://goat.si/a. Or <https://goat.si/b>", colors)
        val links = text.getStringAnnotations(LINK_TAG, 0, text.length).map { it.item }
        assertEquals(listOf("https://goat.si/a", "https://goat.si/b"), links)
        assertEquals("See https://goat.si/a. Or https://goat.si/b", text.text)
    }

    @Test
    fun escapesAndIntrawordUnderscoresStayLiteral() {
        assertEquals("a*b* snake_case_name", inlineMarkdown("a\\*b\\* snake_case_name", colors).text)
    }

    @Test
    fun linksTheAppCannotOpenRenderAsPlainText() {
        // RN opens file links through openGoatBotFileLink, which is not ported: they must not look like links.
        val text = inlineMarkdown(
            "Open [the log](/Users/me/build.log), [notes](file:///tmp/n.md), [thread](goat2://threads/env-1/thread-9) and [web](https://goat.si).",
            colors,
            // The thread screen is registered in this case; MarkdownAppLinkTest covers unregistered routes.
            canOpenAppLink = { true },
        )
        assertEquals("Open the log, notes, thread and web.", text.text)
        assertEquals(listOf("goat2://threads/env-1/thread-9", "https://goat.si"), text.getStringAnnotations(LINK_TAG, 0, text.length).map { it.item })
        val linkColoured = text.spanStyles.filter { it.item.color == Color.Blue }.map { text.text.substring(it.start, it.end) }
        assertEquals(listOf("thread", "web"), linkColoured)
    }

    @Test
    fun inlineImagesAreFoundInOrderWithTitles() {
        val images = findInlineImages("Look ![chart](img/a.png \"Weekly\") and ![](<b c.svg>)")
        assertEquals(2, images.size)
        assertEquals("img/a.png", images[0].source)
        assertEquals("chart", images[0].alt)
        assertEquals("Weekly", images[0].title)
        assertEquals("b c.svg", images[1].source)
    }
}
