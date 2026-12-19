package si.goat.mobile.features.richcontent.markdown

import androidx.compose.ui.graphics.Color
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.navigation.GoatFilesScope
import si.goat.mobile.navigation.GoatRoute

class MarkdownFileLinksTest {

    private val colors = InlineMarkdownColors(Color.Blue, Color.Black, Color.LightGray)

    @Test
    fun parsesRnFileLinksWithPathsAndLineNumbers() {
        val cases = listOf(
            Triple("file:///repo/src/app.ts#L10-L20", listOf("", "repo", "src", "app.ts"), 10),
            Triple("/repo/docs/plan.md", listOf("", "repo", "docs", "plan.md"), null),
            Triple("src/app.ts#L3", listOf("src", "app.ts"), 3),
            Triple("docs/guide.md:42", listOf("docs", "guide.md"), 42),
            Triple("./README.md", listOf("README.md"), null),
        )
        for ((href, expectedPath, expectedLine) in cases) {
            val route = resolveMarkdownFileLinkRoute(href, environmentId = "bot-home", threadId = "bot-chat")
            assertEquals(
                "Unexpected route for $href",
                GoatRoute.ThreadFile(
                    scope = GoatFilesScope(environmentId = "bot-home", threadId = "bot-chat"),
                    path = expectedPath,
                    line = expectedLine,
                ),
                route,
            )
        }
    }

    @Test
    fun rejectsUnsafeSchemesAndMissingConversationScope() {
        val rejected = listOf(
            "intent://example/#Intent;scheme=test;end",
            "javascript:alert(1)",
            "JavaScript:alert(document.cookie)",
            "data:text/html,<script>alert(1)</script>",
            "vbscript:msgbox(1)",
            "mailto:someone@example.com",
            "custom-app://open",
            "https://example.com/docs/a.md",
            "../outside.txt",
            "~/../secret.txt",
            "src/.../elided.ts",
            "#heading-anchor",
        )
        for (href in rejected) {
            assertNull("Expected null for $href", resolveMarkdownFileLinkRoute(href, "bot-home", "bot-chat"))
            if (!href.startsWith("https://")) {
                assertFalse("Expected unopenable for $href", isOpenableMarkdownHref(href, allowFileLinks = true))
            }
        }

        // No file link without both environmentId and threadId (RN goatBotMarkdownLinks.test.ts:52-55).
        assertNull(resolveMarkdownFileLinkRoute("/repo/src/app.ts", "bot-home", null))
        assertNull(resolveMarkdownFileLinkRoute("/repo/src/app.ts", "bot-home", ""))
        assertNull(resolveMarkdownFileLinkRoute("/repo/src/app.ts", null, "bot-chat"))
    }

    @Test
    fun inlineMarkdownGatesFileLinksOnAllowFileLinksFlag() {
        val source = "See [app](src/app.ts#L10) and [web](https://goat.si)."

        val withoutFiles = inlineMarkdown(source, colors, allowFileLinks = false)
        assertEquals(listOf("https://goat.si"), withoutFiles.getStringAnnotations(LINK_TAG, 0, withoutFiles.length).map { it.item })

        val withFiles = inlineMarkdown(source, colors, allowFileLinks = true)
        assertEquals(
            listOf("src/app.ts#L10", "https://goat.si"),
            withFiles.getStringAnnotations(LINK_TAG, 0, withFiles.length).map { it.item },
        )
    }
}
