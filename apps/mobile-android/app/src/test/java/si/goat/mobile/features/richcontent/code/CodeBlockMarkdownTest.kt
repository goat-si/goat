package si.goat.mobile.features.richcontent.code

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class CodeBlockMarkdownTest {
    @Test
    fun fencedCodeMarkdown_writesPlainLongerAndUnlabeledFences() {
        assertEquals(
            "```kotlin\nfun main() {}\n```",
            fencedCodeMarkdown("fun main() {}", "kotlin"),
        )
        assertEquals(
            "````md\n```\nx\n```\n````",
            fencedCodeMarkdown("```\nx\n```", "md"),
        )
        assertEquals(
            "```\nx\n```",
            fencedCodeMarkdown("x", ""),
        )
    }

    @Test
    fun codeFenceRenderer_prioritizesMermaidThenMathThenNativeThenHighlight() {
        assertEquals(CodeFenceRenderer.Mermaid, codeFenceRenderer("mermaid", mathRenderingEnabled = true))
        assertEquals(CodeFenceRenderer.Mermaid, codeFenceRenderer("mermaid", mathRenderingEnabled = false))
        assertEquals(CodeFenceRenderer.Math, codeFenceRenderer("math", mathRenderingEnabled = true))
        assertEquals(CodeFenceRenderer.Native, codeFenceRenderer("math", mathRenderingEnabled = false))
        assertEquals(CodeFenceRenderer.Highlight("kotlin"), codeFenceRenderer("kotlin", mathRenderingEnabled = true))
        assertEquals(CodeFenceRenderer.Highlight("kotlin"), codeFenceRenderer("KOTLIN", mathRenderingEnabled = true))
        assertEquals(CodeFenceRenderer.Highlight("diff"), codeFenceRenderer("diff", mathRenderingEnabled = true))
        assertEquals(CodeFenceRenderer.Native, codeFenceRenderer("ts", mathRenderingEnabled = true))
        assertEquals(CodeFenceRenderer.Native, codeFenceRenderer("python", mathRenderingEnabled = true))
        assertEquals(CodeFenceRenderer.Native, codeFenceRenderer("", mathRenderingEnabled = true))
        assertEquals(CodeFenceRenderer.Native, codeFenceRenderer("text", mathRenderingEnabled = true))
        assertEquals(CodeFenceRenderer.Native, codeFenceRenderer("unknownlang", mathRenderingEnabled = true))
    }

    @Test
    fun openFenceCode_tracksUnclosedAndClosedFences() {
        val code = "fun main() {\n  println(1)"
        val streaming = "Here:\n\n~~~kotlin\n$code"
        assertEquals(code, openFenceCode(streaming))
        assertNull(openFenceCode("$streaming\n~~~\n"))
    }

    @Test
    fun openFenceCode_requiresMatchingMarkerCharAndMinimumLengthAndEmptyTail() {
        val unclosedBacktick = "````kotlin\n```\nval x = 1"
        assertEquals("```\nval x = 1", openFenceCode(unclosedBacktick))

        val closingWithTrailingText = "```kotlin\nval x = 1\n```notclosing"
        assertEquals("val x = 1\n```notclosing", openFenceCode(closingWithTrailingText))

        val mismatchedTilde = "```kotlin\nval x = 1\n~~~"
        assertEquals("val x = 1\n~~~", openFenceCode(mismatchedTilde))

        val closedLonger = "```kotlin\nval x = 1\n````"
        assertNull(openFenceCode(closedLonger))
    }

    @Test
    fun fenceHighlightable_waitsForOpenFenceAndRespectsCharacterCap() {
        val fence = "~~~"
        val code = "fun main() {\n  println(1)"
        val streaming = "Here:\n\n${fence}kotlin\n$code"
        assertFalse(fenceHighlightable(code, openFenceCode(streaming)))
        assertTrue(fenceHighlightable(code, openFenceCode("$streaming\n$fence\n")))

        val small = "val x = 1\n".repeat(10)
        val atCap = "a".repeat(MAX_CHAT_HIGHLIGHT_CHARACTERS)
        val overCap = "a".repeat(MAX_CHAT_HIGHLIGHT_CHARACTERS + 1)
        assertTrue(fenceHighlightable(small, openFenceCode("${fence}kotlin\n$small$fence")))
        assertTrue(fenceHighlightable(atCap, null))
        assertFalse(fenceHighlightable(overCap, null))
    }

    @Test
    fun streamingFenceCode_highlightsUnclosedFenceOnceMessageFinishes() {
        val code = "fun main() {\n  println(1)"
        val markdown = "Here:\n\n~~~kotlin\n$code"
        assertFalse(fenceHighlightable(code, streamingFenceCode(markdown, streaming = true)))
        assertTrue(fenceHighlightable(code, streamingFenceCode(markdown, streaming = false)))
    }

    @Test
    fun displayLanguageName_matchesNativeTableAndCapitalizesFallback() {
        assertEquals("", displayLanguageName(null))
        assertEquals("", displayLanguageName(""))
        assertEquals("", displayLanguageName("   "))
        assertEquals("C++", displayLanguageName("cpp"))
        assertEquals("C++", displayLanguageName("CC"))
        assertEquals("C#", displayLanguageName("cs"))
        assertEquals("GraphQL", displayLanguageName("graphql"))
        assertEquals("Objective-C", displayLanguageName("objc"))
        assertEquals("TypeScript", displayLanguageName("ts"))
        assertEquals("TSX", displayLanguageName("tsx"))
        assertEquals("JavaScript", displayLanguageName("js"))
        assertEquals("Python", displayLanguageName("py"))
        assertEquals("Rust", displayLanguageName("rs"))
        assertEquals("Shell", displayLanguageName("sh"))
        assertEquals("YAML", displayLanguageName("yml"))
        assertEquals("SQL", displayLanguageName("sql"))
        assertEquals("TOML", displayLanguageName("toml"))
        assertEquals("XML", displayLanguageName("xml"))
        assertEquals("Kotlin", displayLanguageName("kotlin"))
        assertEquals("Kotlin", displayLanguageName("KOTLIN"))
        assertEquals("Diff", displayLanguageName("diff"))
    }
}
