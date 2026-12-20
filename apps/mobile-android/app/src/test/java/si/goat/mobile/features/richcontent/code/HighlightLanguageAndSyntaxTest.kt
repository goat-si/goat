package si.goat.mobile.features.richcontent.code

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class HighlightLanguageAndSyntaxTest {
    @Test
    fun resolveHighlightLanguage_matchesCustomExtensionsAndPaths() {
        assertEquals("lua", resolveHighlightLanguage(path = "src/init.luau"))
        assertEquals("xml", resolveHighlightLanguage(path = "styles/page.xsl"))
        assertEquals("xml", resolveHighlightLanguage(path = "styles/page.xslt"))
        assertEquals("kotlin", resolveHighlightLanguage(path = "app/Main.kt"))
        assertEquals("dockerfile", resolveHighlightLanguage(path = "deploy/Dockerfile"))
        assertEquals("makefile", resolveHighlightLanguage(path = "Makefile"))
        assertEquals("cmake", resolveHighlightLanguage(path = "CMakeLists.txt"))
        assertEquals("ruby", resolveHighlightLanguage(path = "Gemfile"))
        assertEquals("rs", resolveHighlightLanguage(language = "RS"))
        assertEquals("rust", resolveHighlightLanguage(path = "src/lib.rs"))
        assertEquals("ts", resolveHighlightLanguage(language = "  ts  "))
        assertEquals("text", resolveHighlightLanguage(language = "plain"))
        assertEquals("text", resolveHighlightLanguage(language = "nonexistent_lang"))
        assertEquals("text", resolveHighlightLanguage(path = "README.unknownext"))
    }

    @Test
    fun nativeHighlightFences_allResolveToNonZeroLanguageIds() {
        for (fence in NATIVE_HIGHLIGHT_FENCES) {
            assertTrue(
                "Expected $fence to have a non-zero highlightLanguageId",
                highlightLanguageId(fence) != 0,
            )
            assertNotEquals("text", resolveHighlightLanguage(language = fence))
        }
    }

    @Test
    fun syntaxHighlighter_highlightsKotlinWithValidNonOverlappingSpans() {
        val code = """
            // Greeting helper
            fun greet(name: String): Int {
                val count = 42
                return if (name.isEmpty()) 0 else count
            }
        """.trimIndent()

        val tokens = SyntaxHighlighter.tokenize(code, "kotlin")
        assertTrue(tokens.any { it.kind == SyntaxTokenKind.COMMENT && code.substring(it.start, it.end).startsWith("//") })
        assertTrue(tokens.any { it.kind == SyntaxTokenKind.KEYWORD && code.substring(it.start, it.end) == "fun" })
        assertTrue(tokens.any { it.kind == SyntaxTokenKind.FUNCTION && code.substring(it.start, it.end) == "greet" })
        assertTrue(tokens.any { it.kind == SyntaxTokenKind.TYPE && code.substring(it.start, it.end) == "String" })
        assertTrue(tokens.any { it.kind == SyntaxTokenKind.NUMBER && code.substring(it.start, it.end) == "42" })
        assertValidTokens(code, tokens)

        val light = SyntaxHighlighter.highlight(code, "kotlin", isDark = false, enabled = true)
        val dark = SyntaxHighlighter.highlight(code, "kotlin", isDark = true, enabled = true)
        assertEquals(code, light.text)
        assertEquals(code, dark.text)
        assertTrue(light.spanStyles.isNotEmpty())
        assertTrue(dark.spanStyles.isNotEmpty())
        assertNotEquals(light.spanStyles.first().item.color, dark.spanStyles.first().item.color)
    }

    @Test
    fun syntaxHighlighter_coversJsonHtmlCssSqlBashDiffMarkdownPython() {
        val json = """{"name": "goat", "ok": true, "count": 3}"""
        val jsonTokens = SyntaxHighlighter.tokenize(json, "json")
        assertTrue(jsonTokens.any { it.kind == SyntaxTokenKind.PROPERTY })
        assertTrue(jsonTokens.any { it.kind == SyntaxTokenKind.STRING })
        assertTrue(jsonTokens.any { it.kind == SyntaxTokenKind.CONSTANT })
        assertTrue(jsonTokens.any { it.kind == SyntaxTokenKind.NUMBER })
        assertValidTokens(json, jsonTokens)

        val html = """<!-- note --><div class="box">Hello</div>"""
        val htmlTokens = SyntaxHighlighter.tokenize(html, "html")
        assertTrue(htmlTokens.any { it.kind == SyntaxTokenKind.COMMENT })
        assertTrue(htmlTokens.any { it.kind == SyntaxTokenKind.TAG })
        assertTrue(htmlTokens.any { it.kind == SyntaxTokenKind.ATTRIBUTE })
        assertTrue(htmlTokens.any { it.kind == SyntaxTokenKind.STRING })
        assertValidTokens(html, htmlTokens)

        val css = """/* card */ .card { color: #115ea6; padding: 12px; }"""
        val cssTokens = SyntaxHighlighter.tokenize(css, "css")
        assertTrue(cssTokens.any { it.kind == SyntaxTokenKind.COMMENT })
        assertTrue(cssTokens.any { it.kind == SyntaxTokenKind.PROPERTY })
        assertTrue(cssTokens.any { it.kind == SyntaxTokenKind.NUMBER })
        assertValidTokens(css, cssTokens)

        val sql = "-- query\nSELECT id, name FROM users WHERE active = 1;"
        val sqlTokens = SyntaxHighlighter.tokenize(sql, "sql")
        assertTrue(sqlTokens.any { it.kind == SyntaxTokenKind.COMMENT })
        assertTrue(sqlTokens.any { it.kind == SyntaxTokenKind.KEYWORD })
        assertTrue(sqlTokens.any { it.kind == SyntaxTokenKind.NUMBER })
        assertValidTokens(sql, sqlTokens)

        val bash = "# deploy\nexport PORT=8080\necho \"\$PORT\""
        val bashTokens = SyntaxHighlighter.tokenize(bash, "bash")
        assertTrue(bashTokens.any { it.kind == SyntaxTokenKind.COMMENT })
        assertTrue(bashTokens.any { it.kind == SyntaxTokenKind.KEYWORD })
        assertTrue(bashTokens.any { it.kind == SyntaxTokenKind.STRING })
        assertValidTokens(bash, bashTokens)

        val diff = """
            diff --git a/a.kt b/a.kt
            @@ -1,2 +1,2 @@
            -val old = 1
            +val next = 2
        """.trimIndent()
        val diffTokens = SyntaxHighlighter.tokenize(diff, "diff")
        assertTrue(diffTokens.any { it.kind == SyntaxTokenKind.DIFF_HUNK })
        assertTrue(diffTokens.any { it.kind == SyntaxTokenKind.DIFF_REMOVE })
        assertTrue(diffTokens.any { it.kind == SyntaxTokenKind.DIFF_ADD })
        assertValidTokens(diff, diffTokens)

        val py = "def add(a, b):\n    # sum\n    return a + b\n"
        val pyTokens = SyntaxHighlighter.tokenize(py, "python")
        assertTrue(pyTokens.any { it.kind == SyntaxTokenKind.KEYWORD })
        assertTrue(pyTokens.any { it.kind == SyntaxTokenKind.FUNCTION })
        assertTrue(pyTokens.any { it.kind == SyntaxTokenKind.COMMENT })
        assertValidTokens(py, pyTokens)

        val md = "# Heading\nUse `code` and **bold** text."
        val mdTokens = SyntaxHighlighter.tokenize(md, "markdown")
        assertTrue(mdTokens.any { it.kind == SyntaxTokenKind.KEYWORD })
        assertTrue(mdTokens.any { it.kind == SyntaxTokenKind.STRING })
        assertValidTokens(md, mdTokens)
    }

    @Test
    fun syntaxHighlighter_keepsPlainWhenUnknownDisabledOverCapOrMinifiedLine() {
        val code = "fun main() = println(1)"
        assertTrue(SyntaxHighlighter.highlight(code, null, isDark = false).spanStyles.isEmpty())
        assertTrue(SyntaxHighlighter.highlight(code, "unknown-xyz", isDark = false).spanStyles.isEmpty())
        assertTrue(SyntaxHighlighter.highlight(code, "text", isDark = true).spanStyles.isEmpty())
        assertTrue(SyntaxHighlighter.highlight(code, "kotlin", isDark = true, enabled = false).spanStyles.isEmpty())

        val overCap = "val x = 1\n".repeat(MAX_CHAT_HIGHLIGHT_CHARACTERS / 10 + 2)
        assertTrue(overCap.length > MAX_CHAT_HIGHLIGHT_CHARACTERS)
        assertTrue(SyntaxHighlighter.highlight(overCap, "kotlin", isDark = false).spanStyles.isEmpty())

        val longLine = "val a = " + "1 + ".repeat(300) + "0"
        val mixed = "val ok = 1\n$longLine\nval tail = 2"
        val tokens = SyntaxHighlighter.tokenize(mixed, "kotlin")
        val longLineStart = mixed.indexOf('\n') + 1
        val longLineEnd = mixed.lastIndexOf('\n')
        assertTrue(tokens.any { it.end <= longLineStart })
        assertTrue(tokens.any { it.start >= longLineEnd })
        assertTrue(tokens.none { it.start >= longLineStart && it.end <= longLineEnd })
    }

    @Test
    fun syntaxHighlighter_handlesEveryKnownLanguageIdWithoutError() {
        val sample = "function run(x) { return \"ok\" + 123; }"
        val distinctLanguages = HIGHLIGHTS_LANGUAGE_IDS.filterValues { it != 0 }.keys
        assertTrue(distinctLanguages.size > 100)
        for (lang in distinctLanguages) {
            val tokens = SyntaxHighlighter.tokenize(sample, lang)
            assertValidTokens(sample, tokens)
        }
    }

    @Test
    fun syntaxHighlighter_highlightLines_highlightsTypeScriptFixtureAndMultilineComments() {
        val tsFixture = "export const RETRY_WINDOW_MS = 2_000;\n"
        val lightLines = SyntaxHighlighter.highlightLines(tsFixture, "typescript", isDark = false)
        val darkLines = SyntaxHighlighter.highlightLines(tsFixture, "typescript", isDark = true)
        assertEquals(2, lightLines.size)
        assertEquals("export const RETRY_WINDOW_MS = 2_000;", lightLines[0].text)
        assertEquals("", lightLines[1].text)
        assertTrue("Line 1 must carry syntax spans for keywords, constant, and number", lightLines[0].spanStyles.size >= 4)
        assertNotEquals(lightLines[0].spanStyles.first().item.color, darkLines[0].spanStyles.first().item.color)

        val multiline = "/* header\r\n   continued */\r\nexport const OK = true;"
        val multiLines = SyntaxHighlighter.highlightLines(multiline, "ts", isDark = false)
        assertEquals(3, multiLines.size)
        assertEquals("/* header", multiLines[0].text)
        assertEquals("   continued */", multiLines[1].text)
        assertEquals("export const OK = true;", multiLines[2].text)
        assertEquals(1, multiLines[0].spanStyles.size)
        assertEquals(1, multiLines[1].spanStyles.size)
        assertEquals(SyntaxColorPalette.Light.comment, multiLines[1].spanStyles[0].item.color)
        assertTrue(multiLines[2].spanStyles.any { it.item.color == SyntaxColorPalette.Light.keyword })
    }

    private fun assertValidTokens(code: String, tokens: List<SyntaxToken>) {
        var prevEnd = 0
        for (token in tokens) {
            assertTrue("Token start ${token.start} < prevEnd $prevEnd", token.start >= prevEnd)
            assertTrue("Token start ${token.start} >= end ${token.end}", token.start < token.end)
            assertTrue("Token end ${token.end} > code.length ${code.length}", token.end <= code.length)
            prevEnd = token.end
        }
    }
}
