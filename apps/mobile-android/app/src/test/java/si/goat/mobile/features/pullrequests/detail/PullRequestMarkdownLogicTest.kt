package si.goat.mobile.features.pullrequests.detail

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.prs.detail.PullRequestAttachmentKind
import si.goat.mobile.features.prs.detail.PullRequestInlineSpan
import si.goat.mobile.features.prs.detail.PullRequestMarkdownBlock
import si.goat.mobile.features.prs.detail.PullRequestMarkdownLogic

class PullRequestMarkdownLogicTest {
    @Test
    fun parsesBlocksAndTaskListMarkersWithExactOffsets() {
        val md = """
            ## Summary

            Fixes **crash** on `Android` and #6401.

            - [ ] First task
            - [x] Done task
            - Regular bullet

            ```kotlin
            val x = 1
            ```
        """.trimIndent()

        val blocks = PullRequestMarkdownLogic.parseBlocks(md)
        assertTrue(blocks[0] is PullRequestMarkdownBlock.Heading)
        assertEquals("Summary", (blocks[0] as PullRequestMarkdownBlock.Heading).text)

        val tasks = blocks.filterIsInstance<PullRequestMarkdownBlock.TaskItem>()
        assertEquals(2, tasks.size)
        assertFalse(tasks[0].checked)
        assertTrue(tasks[1].checked)

        val toggled = PullRequestMarkdownLogic.setTaskChecked(md, tasks[0].markerOffset, checked = true)
        assertTrue(toggled.contains("- [x] First task"))
        assertTrue(toggled.contains("- [x] Done task"))

        val untoggled = PullRequestMarkdownLogic.setTaskChecked(toggled, tasks[1].markerOffset, checked = false)
        assertTrue(untoggled.contains("- [ ] Done task"))
    }

    @Test
    fun extractsWebAttachmentsAndFiltersBotBadges() {
        val md = """
            ![Screenshot](https://example.com/screen.png)
            ![Badge](https://img.shields.io/badge/ci-passing-green)
            <video src="https://example.com/demo.mp4"></video>
            ![Local](relative/image.png)
        """.trimIndent()

        val attachments = PullRequestMarkdownLogic.extractAttachments(md)
        assertEquals(2, attachments.size)
        assertEquals("https://example.com/screen.png", attachments[0].uri)
        assertEquals(PullRequestAttachmentKind.IMAGE, attachments[0].kind)
        assertEquals("Screenshot", attachments[0].caption)
        assertEquals("https://example.com/demo.mp4", attachments[1].uri)
        assertEquals(PullRequestAttachmentKind.VIDEO, attachments[1].kind)
        assertEquals("Video", attachments[1].caption)
    }

    @Test
    fun parsesInlineFormattingAndAutolinks() {
        val spans = PullRequestMarkdownLogic.parseInline(
            text = "See **bold**, *italic*, ~~old~~, `code`, [docs](https://goat.si), and #6537.",
            provider = "github",
            changeRequestUrl = "https://github.com/goat-si/goat/pull/6537",
        )
        assertTrue(spans.any { it is PullRequestInlineSpan.Bold && it.text == "bold" })
        assertTrue(spans.any { it is PullRequestInlineSpan.Italic && it.text == "italic" })
        assertTrue(spans.any { it is PullRequestInlineSpan.Strike && it.text == "old" })
        assertTrue(spans.any { it is PullRequestInlineSpan.Code && it.text == "code" })
        assertTrue(spans.any { it is PullRequestInlineSpan.Link && it.label == "docs" && it.url == "https://goat.si" })
        assertTrue(
            spans.any {
                it is PullRequestInlineSpan.Link &&
                    it.label == "#6537" &&
                    it.url == "https://github.com/goat-si/goat/issues/6537"
            },
        )
    }
}
