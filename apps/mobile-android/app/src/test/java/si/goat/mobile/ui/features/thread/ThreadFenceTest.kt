package si.goat.mobile.ui.features.thread

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.threads.detail.MarkdownBlock
import si.goat.mobile.features.threads.detail.parseMarkdownBlocks

/** RN 262794c8b540 fenceOpenerVectors.json V3, V5, V6, V8, V9 and liveVisualBlocks.ts:158-169. */
class ThreadFenceTest {
    @Test fun sameMarkRunAtLeastAsLongEndsTheFence() {
        val blocks = parseMarkdownBlocks("   ~~~~ genui\n~~~\n```\n~~~~~\ntail")
        assertEquals(MarkdownBlock.CodeBlock("genui", "~~~\n```"), blocks.first())
        assertEquals(MarkdownBlock.Paragraph("tail"), blocks.last())
        assertEquals(MarkdownBlock.CodeBlock("a`b~", "x"), parseMarkdownBlocks("~~~ a`b~\nx\n~~~").single())
        assertEquals(MarkdownBlock.CodeBlock("js", "x"), parseMarkdownBlocks("   ```js\nx\n````").single())
    }

    @Test fun invalidOpenersRemainProse() {
        for (line in listOf("``` a`b", "  ~~")) assertTrue(line, parseMarkdownBlocks(line).single() is MarkdownBlock.Paragraph)
        for (line in listOf("    ```js", "\t```js")) assertEquals(line, listOf(MarkdownBlock.CodeBlock(null, "```js")), parseMarkdownBlocks(line))
    }
}
