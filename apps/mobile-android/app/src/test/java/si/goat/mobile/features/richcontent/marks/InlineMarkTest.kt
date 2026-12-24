package si.goat.mobile.features.richcontent.marks

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import java.util.Random
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.push.alertPreviewLine
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.designsystem.theme.GoatMarkTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.bots.botPlainLine
import si.goat.mobile.features.richcontent.markdown.InlineMarkdownColors
import si.goat.mobile.features.richcontent.markdown.LINK_TAG
import si.goat.mobile.features.richcontent.markdown.RichBlock
import si.goat.mobile.features.richcontent.markdown.RustMarkdownLink
import si.goat.mobile.features.richcontent.markdown.RustMarkdownLinkKind
import si.goat.mobile.features.richcontent.markdown.RustMarkdownSpan
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownBlock
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownBlockNode
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownBridge
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownDocument
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownInlineRun
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownMathRange
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownNodeKind
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownRunKind
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownText
import si.goat.mobile.features.richcontent.markdown.inlineMarkdown
import si.goat.mobile.features.richcontent.markdown.parseRichBlocks
import si.goat.mobile.features.richcontent.media.MarkdownParagraphSegment
import si.goat.mobile.features.settings.pages.safeThemeColor
import si.goat.mobile.features.threads.detail.ThreadMessageActionsResolver
import si.goat.mobile.features.threads.detail.ThreadRemoteReportsParser
import si.goat.mobile.features.threads.detail.ThreadSpokenText
import si.goat.mobile.features.threads.detail.buildInlineMarkdownAnnotatedString
import si.goat.mobile.features.threads.find.plainFindText
import si.goat.mobile.features.threads.list.childThreadPreview

/** `:mark[text]{rank tone}` in replies: the vectors shared with iOS, parsed Rust text, and what Copy takes. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class InlineMarkTest {
    private data class Marked(val text: String, val rank: Int, val tone: String)

    private val drawing = GoatMarkTheme(shape = GoatMarkTheme.Shape.PLATE, intensity = GoatMarkTheme.Intensity.HIGH)
    private val colors = InlineMarkdownColors(Color.Blue, Color.Black, Color.LightGray, markLook = { drawing.look(it, GoatTokens.LightColors) })
    private val vectors = JSONObject(checkNotNull(javaClass.getResourceAsStream("/inlineMarkVectors.json")).use { it.readBytes() }.decodeToString())

    @After fun tearDown() = RustRichMarkdownBridge.resetForTests()

    private fun JSONArray.objects() = (0 until length()).map(::getJSONObject)

    /** The marks of a text, neighbours of one mark joined. */
    private fun marks(text: AnnotatedString): List<Marked> {
        val marks = ArrayList<Pair<IntRange, Marked>>()
        for (range in text.getStringAnnotations(INLINE_MARK_TAG, 0, text.length).sortedBy { it.start }) {
            val mark = checkNotNull(inlineMarkOf(range.item))
            val next = Marked(text.text.substring(range.start, range.end), mark.rank, mark.tone.wireName)
            val last = marks.lastOrNull()
            if (last != null && last.first.last + 1 == range.start && last.second.copy(text = "") == next.copy(text = "")) {
                marks[marks.lastIndex] = (last.first.first until range.end) to next.copy(text = last.second.text + next.text)
            } else {
                marks += (range.start until range.end) to next
            }
        }
        return marks.map { it.second }
    }

    @Test fun sharedVectorsOnScreenAndOnCopy() {
        val all = vectors.getJSONArray("vectors").objects()
        assertTrue(all.size > 35)
        for (vector in all) {
            val name = vector.getString("name")
            val input = vector.getString("input")
            assertEquals(name, vector.getString("strip"), InlineMarkScanner.strip(input))
            if (vector.isNull("shown")) continue
            val shown = inlineMarkdown(input, colors, mathEnabled = true)
            assertEquals(name, vector.getString("shown"), shown.text)
            val expected = vector.getJSONArray("marks").objects().map { Marked(it.getString("text"), it.getInt("rank"), it.getString("tone")) }
            assertEquals(name, expected, marks(shown))
        }
        for (block in vectors.getJSONArray("blocks").objects()) {
            assertEquals(block.getString("name"), block.getString("strip"), InlineMarkScanner.strip(block.getString("input")))
        }
        for (tail in vectors.getJSONArray("holdback").objects()) {
            assertEquals(tail.getString("input"), tail.getString("shown"), InlineMarkScanner.live(tail.getString("input")))
        }
    }

    // region crates/goat2-host-kit/tests/fixtures/inline_marks_vectors.json, byte for byte

    private val hostVectors = JSONObject(checkNotNull(javaClass.getResourceAsStream("/hostInlineMarkVectors.json")).use { it.readBytes() }.decodeToString())

    @Test fun everyCaseOfTheHostReadsTheSame() {
        val cases = hostVectors.getJSONArray("cases").objects()
        assertTrue(cases.size >= 80)
        for (vector in cases) {
            val name = vector.getString("name")
            val input = vector.getString("input").let { if (vector.optBoolean("streaming")) InlineMarkScanner.live(it) else it }
            assertEquals(name, vector.getString("text"), InlineMarkScanner.strip(input))
            var length = 0
            val marks = ArrayList<List<Any>>()
            for (piece in InlineMarkScanner.sourcePieces(input).orEmpty()) {
                val end = length + piece.end - piece.start
                piece.mark?.let { mark ->
                    val last = marks.lastOrNull()?.takeIf { it[1] == length && it[2] == mark.rank && it[3] == mark.tone.wireName }
                    if (last != null) marks.removeAt(marks.lastIndex)
                    marks += listOf(last?.get(0) ?: length, end, mark.rank, mark.tone.wireName)
                }
                length = end
            }
            assertEquals(name, vector.getJSONArray("marks").objects().map { listOf(it.getInt("start"), it.getInt("end"), it.getInt("rank"), it.getString("tone")) }, marks)
        }
    }

    /**
     * The colors and lines of the host's table. Where a line could not be seen on this app's surfaces it differs on purpose, and a
     * see-through fill is mixed with the surface.
     */
    @Test fun everyPaletteOfTheHostLooksTheSame() {
        fun hex(color: Color?) = color?.let { "#%06x".format(it.toArgb() and 0xFFFFFF) }
        for (vector in hostVectors.getJSONArray("palette").objects()) {
            val dark = vector.getBoolean("dark")
            val variant = JSONObject().put(if (dark) "dark" else "light", JSONObject().put("marks", vector.opt("variantMarks")))
            val theme = GoatMarkTheme.decode(JSONObject().put("marks", vector.opt("marks")).put("variants", variant), dark, ::safeThemeColor)
            for (style in vector.getJSONArray("styles").objects()) {
                val what = vector.getString("name") + " " + style
                val mark = InlineMark(style.getInt("rank"), checkNotNull(InlineMark.Tone.fromName(style.getString("tone"))))
                val look = theme.look(mark, if (dark) GoatTokens.DarkColors else GoatTokens.LightColors)
                assertEquals(what, style.getBoolean("painted"), look != null)
                if (look == null) continue
                assertEquals(what, style.getString("shape"), look.shape.name.lowercase())
                assertEquals(what, style.getBoolean("bold"), look.isBold)
                if (look.shape == GoatMarkTheme.Shape.UNDERLINE) assertEquals(what, style.getInt("lineWidth"), look.lineWidthDp)
                if (style.isNull("foreground")) continue
                assertEquals(what, style.getString("background"), hex(look.color))
                assertEquals(what, style.getString("foreground"), hex(look.ink))
            }
        }
    }

    // endregion

    @Test fun noStartOfAReplyShowsSyntax() {
        val reply = "결과 :mark[배포 **완료** [로그](https://goat.si)]{rank=1 tone=good} 뒤 :mark[주의]{tone=warn}."
        for (end in reply.indices) {
            val text = inlineMarkdown(InlineMarkScanner.live(reply.take(end)), colors).text
            for (syntax in listOf(":mark", ":m", "{", "}", "rank", "tone")) assertFalse("${reply.take(end)} shows $text", syntax in text)
        }
    }

    @Test fun randomInputNeverCrashes() {
        val parts = listOf(":mark[", "]", "[", "{", "}", "{rank=1}", "{tone=good", "rank=", "\n", "\n\n", "\u0060", "\u0060\u0060\u0060", "\\", "é", "한", "👩‍👩‍👧", "a", " ", ":", "$", "(", ")", "\u0000", "\u0001", "![a](https://a.si/b.png)")
        val random = Random(7)
        repeat(4000) {
            val input = (0 until 12).joinToString("") { parts[random.nextInt(parts.size)] }
            InlineMarkScanner.strip(input)
            inlineMarkdown(input, colors, mathEnabled = true)
            paragraphParts(input, null)
            buildInlineMarkdownAnnotatedString(input, GoatTokens.LightColors)
        }
    }

    @Test fun longInputTakesLinearTime() {
        for (unit in listOf(":mark[", "]{rank=1", ":mark[a]{", "\u0060", ":mark[a [b]{rank=1} ", "\\:mark[a]", ":mark[a]{rank   ", ":mark[a\\]\\[", ":mark[a]\n> ")) {
            val text = unit.repeat(40_000)
            val start = System.nanoTime()
            InlineMarkScanner.strip(text)
            InlineMarkScanner.live(text)
            InlineMarkScanner.pieces(InlineMarkScanner.guardingEscapes(text))
            assertTrue(unit, System.nanoTime() - start < 8_000_000_000)
        }
    }

    // region Text parsed by the Rust core

    private fun rust(text: String, vararg runs: RustRichMarkdownInlineRun, links: List<RustMarkdownLink> = emptyList(), math: List<RustRichMarkdownMathRange> = emptyList()) =
        RustRichMarkdownBridge.richTextToAnnotatedString(
            RustRichMarkdownText(text, runs.toList(), links, math), colors, allowFileLinks = false,
            canOpenAppLink = { false }, canOpenThreadLink = { false }, mathEnabled = true,
        )

    private fun run(kind: RustRichMarkdownRunKind, start: Int, end: Int, link: Int? = null, math: Int? = null, style: Int = 0) =
        RustRichMarkdownInlineRun(kind, style, link, mathIndex = math, displayUtf16Start = start, displayUtf16End = end)

    @Test fun aBareLinkGivesBackTheEndOfItsMark() {
        val text = ":mark[see https://goat.si]{rank=1 tone=good} ok"
        val shown = rust(
            text, run(RustRichMarkdownRunKind.TEXT, 0, 10), run(RustRichMarkdownRunKind.TEXT, 10, 33, link = 0), run(RustRichMarkdownRunKind.TEXT, 33, text.length),
            links = listOf(RustMarkdownLink(RustMarkdownLinkKind.AUTOLINK, "https://goat.si]{rank=1")),
        )
        assertEquals("see https://goat.si ok", shown.text)
        assertEquals(listOf(Marked("see https://goat.si", 1, "good")), marks(shown))
        assertEquals(listOf("https://goat.si"), shown.getStringAnnotations(LINK_TAG, 0, shown.length).map { it.item })
    }

    @Test fun aLinkMadeOfAMarksBracketsIsMarked() {
        val text = "read :markdocs{tone=warn} now"
        val shown = rust(
            text, run(RustRichMarkdownRunKind.TEXT, 0, 10), run(RustRichMarkdownRunKind.TEXT, 10, 14, link = 0), run(RustRichMarkdownRunKind.TEXT, 14, text.length),
            links = listOf(RustMarkdownLink(RustMarkdownLinkKind.INLINE, "https://goat.si")),
        )
        assertEquals("read docs now", shown.text)
        assertEquals(listOf(Marked("docs", 2, "warn")), marks(shown))
        assertEquals(1, shown.getStringAnnotations(LINK_TAG, 5, 9).size)
    }

    @Test fun aFormulaMadeOfTwoMarksIsText() {
        val tex = "]{rank=1}, :mark[CA"
        val text = ":mark[US$tex]{rank=1}"
        val shown = rust(
            text, run(RustRichMarkdownRunKind.TEXT, 0, 8), run(RustRichMarkdownRunKind.INLINE_MATH, 8, 8 + tex.length, math = 0),
            run(RustRichMarkdownRunKind.TEXT, 8 + tex.length, text.length), math = listOf(RustRichMarkdownMathRange(false, tex)),
        )
        assertEquals("US$, CA$", shown.text)
    }

    @Test fun codeAndBlockedLinksKeepTheirText() {
        val shown = rust(
            ":mark[a :mark[x] b]{rank=1}", run(RustRichMarkdownRunKind.TEXT, 0, 8), run(RustRichMarkdownRunKind.CODE, 8, 16), run(RustRichMarkdownRunKind.TEXT, 16, 27),
        )
        assertEquals("a :mark[x] b", shown.text)
        val code = shown.spanStyles.single { it.item.fontFamily == FontFamily.Monospace }
        assertTrue("code keeps its own ink", shown.spanStyles.none { it.item.color == Color.White && it.start < code.end && it.end > code.start })
    }

    /** The parser gets a stand-in for the backslash. What it calls code gets the backslash back, all other text loses the stand-in. */
    @Test fun theStandInForABackslashNeverStays() {
        val standIn = "\u0001:mark"
        val source = "\\:mark[x]"
        val paragraph = RustRichMarkdownText(
            "a $standIn[b] $standIn[c]",
            listOf(run(RustRichMarkdownRunKind.TEXT, 0, 2), run(RustRichMarkdownRunKind.CODE, 2, 11), run(RustRichMarkdownRunKind.TEXT, 11, 21)),
        )
        val kinds = listOf(RustRichMarkdownNodeKind.CodeBlock(true, true, "md", "md", "> x\n$standIn[x]"), RustRichMarkdownNodeKind.Paragraph(paragraph))
        var received = ""
        RustRichMarkdownBridge.setRuntimeParserOverrideForTests { text, _ ->
            received = text
            RustRichMarkdownDocument(kinds.mapIndexed { id, kind -> RustRichMarkdownBlock(id.toLong(), RustMarkdownSpan(), listOf(RustRichMarkdownBlockNode(null, 0, RustMarkdownSpan(), kind))) })
        }
        val parsed = checkNotNull(RustRichMarkdownBridge.parseRichMarkdownOrNull(source)).blocks.map { it.nodes.single().kind }
        assertEquals("$standIn[x]", received)
        assertEquals("> x\n\\:mark[x]", (parsed[0] as RustRichMarkdownNodeKind.CodeBlock).code)
        val text = (parsed[1] as RustRichMarkdownNodeKind.Paragraph).text
        val shown = RustRichMarkdownBridge.richTextToAnnotatedString(text, colors, false, { false }, { false }, mathEnabled = true)
        assertEquals("a \\:mark[b] :mark[c]", shown.text)
        assertEquals(":markdocs", inlineMarkOfNothing("\u0001:markdocs"))
    }

    private fun inlineMarkOfNothing(text: String) = AnnotatedString(text).withInlineMarks(colors.markLook).text

    // endregion

    @Test fun marksOnlyShowInAThemeThatDrawsThem() {
        val plain = inlineMarkdown("a :mark[b]{rank=1}", colors.copy(markLook = { GoatMarkTheme.None.look(it, GoatTokens.LightColors) }))
        assertEquals("a b", plain.text)
        assertTrue(plain.spanStyles.isEmpty())
        val drawn = inlineMarkdown("a :mark[b]{rank=1}", colors)
        assertEquals(setOf(FontWeight.SemiBold), drawn.spanStyles.mapNotNull { it.item.fontWeight }.toSet())
        assertTrue(drawn.spanStyles.any { it.item.color == Color.White })
        assertNull(drawn.spanStyles.firstNotNullOfOrNull { style -> style.item.background.takeIf { it != Color.Unspecified } })
    }

    /** A mark goes on behind an image, which is drawn between its words. */
    @Test fun aMarkAroundAnImageIsMarkedOnBothSides() {
        val source = ":mark[Result ![chart](https://a.si/c.png) is up]{rank=1} ok"
        val parts = paragraphParts(source, null)
        assertEquals(listOf(true, false, true), parts.map { it.segment is MarkdownParagraphSegment.Text })
        val texts = parts.mapNotNull { (it.segment as? MarkdownParagraphSegment.Text)?.text }.map { inlineMarkdown(it, colors) }
        assertEquals(listOf("Result", "is up ok"), texts.map { it.text })
        assertEquals(listOf(Marked("Result", 1, "neutral"), Marked("is up", 1, "neutral")), texts.flatMap(::marks))
        val only = paragraphParts(":mark[![chart](https://a.si/c.png)]{rank=1}", null)
        assertTrue(only.single().segment is MarkdownParagraphSegment.Image)
        assertEquals(3, paragraphParts("a ![b](https://a.si/c.png) c", null).size)
        val deep = ":mark[".repeat(20) + "a ![b](https://a.si/c.png) c" + "]{rank=1}".repeat(20)
        assertEquals(listOf("a", "c"), paragraphParts(deep, null).mapNotNull { (it.segment as? MarkdownParagraphSegment.Text)?.text?.trim() })
    }

    @Test fun aParsedMarkAroundAnImageIsMarkedOnBothSides() {
        val source = ":mark[Result ![chart](https://a.si/c.png) is up]{rank=1} ok"
        val text = ":mark[Result chart is up]{rank=1} ok"
        val inline = RustRichMarkdownText(
            text,
            listOf(
                run(RustRichMarkdownRunKind.TEXT, 0, 13),
                RustRichMarkdownInlineRun(RustRichMarkdownRunKind.IMAGE, imageIndex = 0, displayUtf16Start = 13, displayUtf16End = 18),
                run(RustRichMarkdownRunKind.TEXT, 18, text.length),
            ),
            links = listOf(RustMarkdownLink(RustMarkdownLinkKind.IMAGE, "https://a.si/c.png")),
        )
        val texts = paragraphParts(source, inline).mapNotNull { it.inline }
            .map { RustRichMarkdownBridge.richTextToAnnotatedString(it, colors, false, { false }, { false }, mathEnabled = true) }
        assertEquals(listOf("Result ", " is up ok"), texts.map { it.text })
        assertEquals(listOf(Marked("Result ", 1, "neutral"), Marked(" is up", 1, "neutral")), texts.flatMap(::marks))
    }

    /** What the scan of the parsed text shows for the cases of the host: never syntax that the host takes away. */
    @Test fun noCaseOfTheHostShowsSyntaxOnScreen() {
        for (vector in hostVectors.getJSONArray("cases").objects()) {
            val input = vector.getString("input").let { if (vector.optBoolean("streaming")) InlineMarkScanner.live(it) else it }
            val shown = parseRichBlocks(input).filterIsInstance<RichBlock.Paragraph>().joinToString("\n") { inlineMarkdown(it.text, colors).text }
            for (syntax in listOf(":mark[", "]{rank", "]{tone")) {
                if (syntax !in vector.getString("text")) assertFalse(vector.getString("name") + " shows " + shown, syntax in shown)
            }
            assertFalse(vector.getString("name"), '\u0001' in shown)
        }
    }

    @Test fun aReferenceLinkDoesNotTakeTheBracketsOfAMark() {
        val paragraph = parseRichBlocks(":mark[docs]{rank=1} and [docs]\n\n[docs]: https://goat.si").first() as RichBlock.Paragraph
        assertEquals("docs and docs", inlineMarkdown(paragraph.text, colors).text)
    }

    @Test fun codeKeepsAnEscapedOpenerAsTyped() {
        val source = "\\:mark[a] \u0060\\:mark[b]\u0060"
        assertEquals(":mark[a] \\:mark[b]", inlineMarkdown(source, colors).text)
        assertEquals(source.length, InlineMarkScanner.guardingEscapes(source).length)
    }

    /** Making a link tappable cuts the mark around it. It is drawn and spoken as one. */
    @Test fun aMarkCutAtALinkIsOneAgain() {
        val source = AnnotatedString.Builder().apply {
            append("see this now")
            addStringAnnotation(INLINE_MARK_TAG, "1:good", 0, 4)
            addStringAnnotation(INLINE_MARK_TAG, "1:good", 4, 8)
            addStringAnnotation(INLINE_MARK_TAG, "1:warn", 8, 12)
        }.toAnnotatedString()
        assertEquals(listOf(0 to 8, 8 to 12), source.inlineMarks().map { it.start to it.end })
    }

    @Test fun reasoningAndPlansReadCleanToo() {
        val text = buildInlineMarkdownAnnotatedString("**:mark[Done]{rank=1}** \u0060:mark[x]\u0060", GoatTokens.LightColors)
        assertEquals("Done :mark[x]", text.text)
    }

    @Test fun previewsSpeechAndCopyReadCleanText() {
        val source = ":mark[careful]{rank=1} now"
        assertEquals("careful now", alertPreviewLine(source))
        assertEquals("careful now", ThreadRemoteReportsParser.previewText(source))
        assertEquals("careful now", ThreadSpokenText.of(source, "code"))
        assertEquals("careful now", ThreadMessageActionsResolver.plainTextForCopy(source))
        assertEquals("ship it now and", InlineMarkScanner.strip("ship it]{rank=1 tone=good} now :mark[and", excerpt = true))
        assertEquals("ship it…", InlineMarkScanner.strip("ship :mark[it]{ra…", excerpt = true))
        assertEquals("ship it…", InlineMarkScanner.strip("ship :mark[it…", excerpt = true))
        for ((excerpt, shown) in listOf(
            "plain…" to "plain…", "Results:…" to "Results:…", "ship it]{ra…" to "ship it…", "see [a]…" to "see [a]…", "go :ma…" to "go …",
            "it\u0060s :mark[done]{rank=1} and all works…" to "it\u0060s done and all works…",
        )) assertEquals(shown, InlineMarkScanner.strip(excerpt, excerpt = true))
        assertEquals("careful now", botPlainLine(source))
        assertEquals("careful now", plainFindText(source))
        assertEquals("careful now", childThreadPreview(source))
        assertEquals("careful now", LiveGoatCoreClientFeedParser.plainLine(source))
    }
}
