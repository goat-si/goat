package si.goat.mobile.features.pullrequests

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.features.pullrequests.activity.MarkdownBlock
import si.goat.mobile.features.pullrequests.activity.parseMarkdownBlocks
import si.goat.mobile.features.pullrequests.detail.PullRequestMarkdownBlock
import si.goat.mobile.features.pullrequests.detail.PullRequestMarkdownLogic

class PullRequestMarkdownFenceTest {
    @Test
    fun commentTildeFenceKeepsMarkdownLiteralAndResumesProse() {
        val code = "  # title  \n\n- item\n~~~\n````\n~~~~ more\n    ~~~~\n\t~~~~"
        assertEquals(
            listOf(MarkdownBlock.Paragraph("before"), MarkdownBlock.CodeBlock(code), MarkdownBlock.Bullet("after")),
            parseMarkdownBlocks("before\n   ~~~~ a`b~\n$code\n  ~~~~~ \t\n- after"),
        )
    }

    @Test
    fun descriptionUsesFullMarkerAndKeepsTaskOffsetAfterCRLF() {
        val code = "  val n = 1  \r\n```\r\n~~~~\r\n```` info\r\n    ````\r\n- [ ] literal"
        val source = "summary\r\n   ````kotlin title=x\r\n$code\r\n `````\t\r\n- [ ] real"
        val offset = source.lastIndexOf("[ ]") + 1
        assertEquals(
            listOf(
                PullRequestMarkdownBlock.Paragraph("summary"),
                PullRequestMarkdownBlock.CodeBlock("kotlin", code),
                PullRequestMarkdownBlock.TaskItem("real", false, offset),
            ),
            PullRequestMarkdownLogic.parseBlocks(source),
        )
        assertEquals(
            source.replace("[ ] real", "[x] real"),
            PullRequestMarkdownLogic.setTaskChecked(source, offset, true),
        )
    }

    @Test
    fun invalidOpenersStayInCommentParagraph() {
        val source = "before\n    ```js\n\t~~~\n``\n``` a`b\nafter"
        assertEquals(listOf(MarkdownBlock.Paragraph(source)), parseMarkdownBlocks(source))
    }

    @Test(timeout = 5_000)
    fun invalidOpenersDoNotInterruptDescriptionParagraph() {
        val source = "before\n    ```js\n\t~~~\n``\n``` a`b\nafter"
        // Ordinary description paragraphs trim each line.
        assertEquals(
            listOf(PullRequestMarkdownBlock.Paragraph("before\n```js\n~~~\n``\n``` a`b\nafter")),
            PullRequestMarkdownLogic.parseBlocks(source),
        )
    }

    @Test
    fun openFencesPreserveBodyThroughEndOfSource() {
        val code = " \tfirst\r\n\r\n```\r\n# still code\r\n"
        val source = "~~~~ a`b~\r\n$code"
        assertEquals(listOf(MarkdownBlock.CodeBlock(code)), parseMarkdownBlocks(source))
        assertEquals(
            listOf(PullRequestMarkdownBlock.CodeBlock("a`b~", code)),
            PullRequestMarkdownLogic.parseBlocks(source),
        )
    }

    @Test
    fun fenceInfoWithPipeEndsTableAndEmptyFenceDoesNotSwallowNextBlock() {
        val source = "| a | b |\n| --- | --- |\n~~~text a|b\n~~~\n```~~~\nbody\n```"
        assertEquals(
            listOf(
                PullRequestMarkdownBlock.Table(listOf("a", "b"), emptyList()),
                PullRequestMarkdownBlock.CodeBlock("text", ""),
                PullRequestMarkdownBlock.CodeBlock("~~~", "body"),
            ),
            PullRequestMarkdownLogic.parseBlocks(source),
        )
    }

    @Test
    fun veryLongRunDoesNotLeavePartOfMarkerInLanguageOrCloseEarly() {
        val marker = "`".repeat(65_000)
        val source = "$marker\n```\n$marker"
        assertEquals(listOf(MarkdownBlock.CodeBlock("```")), parseMarkdownBlocks(source))
        assertEquals(
            listOf(PullRequestMarkdownBlock.CodeBlock(null, "```")),
            PullRequestMarkdownLogic.parseBlocks(source),
        )
    }
}
