package si.goat.mobile

import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Looper
import android.view.View
import android.view.ViewGroup
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.ViewRootForTest
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getAllSemanticsNodes
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.state.ToggleableState
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.unit.dp
import java.io.File
import java.time.Duration
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.richcontent.markdown.INLINE_MATH_TAG
import si.goat.mobile.features.richcontent.markdown.InlineMarkdownColors
import si.goat.mobile.features.richcontent.markdown.LINK_TAG
import si.goat.mobile.features.richcontent.markdown.MarkdownAlertKind
import si.goat.mobile.features.richcontent.markdown.RichBlock
import si.goat.mobile.features.richcontent.markdown.RichMarkdownDocument
import si.goat.mobile.features.richcontent.markdown.RustMarkdownSpan
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownBlock
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownBlockNode
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownBridge
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownDocument
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownInlineRun
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownNodeKind
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownRunKind
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownTableCell
import si.goat.mobile.features.richcontent.markdown.RustRichMarkdownText
import si.goat.mobile.features.richcontent.markdown.TableColumnAlignment
import si.goat.mobile.features.richcontent.markdown.inlineMarkdown
import si.goat.mobile.features.richcontent.markdown.orderedMarkerProbes
import si.goat.mobile.features.richcontent.markdown.parseRichBlocks
import si.goat.mobile.features.richcontent.markdown.richBlocksToMarkdown
import si.goat.mobile.features.richcontent.markdown.splitInlineAtMedia
import si.goat.mobile.features.richcontent.markdown.tableCellText
import si.goat.mobile.features.richcontent.markdown.tableToCsv
import si.goat.mobile.features.richcontent.markdown.tableToMarkdown
import si.goat.mobile.features.richcontent.math.MathDrawOp
import si.goat.mobile.features.richcontent.math.MathLayoutBox
import si.goat.mobile.features.richcontent.math.MathParseResult
import si.goat.mobile.features.richcontent.math.MathTextMeasurer
import si.goat.mobile.features.richcontent.math.MeasuredMathText
import si.goat.mobile.features.richcontent.math.baselineAlignedBox
import si.goat.mobile.features.richcontent.math.isRenderableInlineMath
import si.goat.mobile.features.richcontent.math.layoutMath
import si.goat.mobile.features.richcontent.math.parseMathTex
import si.goat.mobile.features.richcontent.media.splitMarkdownParagraphMedia
import si.goat.mobile.features.richcontent.mermaid.MermaidLayout
import si.goat.mobile.features.richcontent.mermaid.MermaidLayoutEngine
import si.goat.mobile.features.richcontent.mermaid.MermaidParseResult
import si.goat.mobile.features.richcontent.mermaid.MermaidParser
import si.goat.mobile.features.richcontent.mermaid.MermaidRenderState
import si.goat.mobile.features.richcontent.mermaid.computeMermaidRenderState
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.LocalGoatNavigator

/** Beta 23: nested lists, task boxes, quotes and alerts, first-parse inline text, math and Mermaid (RM-03 to RM-26). */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class Beta23MarkdownMathMermaidTest {

    private val measurer = MathTextMeasurer { text, size, _ ->
        MeasuredMathText(width = text.length.coerceAtLeast(1) * size * 0.56f, height = size * 1.24f, baseline = size * 0.92f)
    }

    @After
    fun tearDown() = RustRichMarkdownBridge.resetForTests()

    private fun render(source: String): MermaidRenderState = runBlocking {
        computeMermaidRenderState(source.trimIndent(), Dispatchers.Unconfined)
    }

    private fun mathTexts(tex: String): List<String> {
        val parsed = parseMathTex(tex)
        assertTrue("$tex -> $parsed", parsed is MathParseResult.Supported)
        return layoutMath((parsed as MathParseResult.Supported).root, 20f, measurer).ops
            .filterIsInstance<MathDrawOp.Text>().map { it.text }
    }

    // ---- RM-05 / RM-06: Mermaid ----

    @Test
    fun rm05_aLineOutsideTheNativeSubsetLetsPeleDrawTheWholeDiagram() {
        val sources = mapOf(
            "class members" to "classDiagram\n  class Animal {\n    +String name\n    +run()\n  }\n  Animal <|-- Dog",
            "class member line" to "classDiagram\n  Animal <|-- Dog\n  Animal : +int age",
            "ER attributes" to "erDiagram\n  USER ||--o{ ORDER : places\n  USER {\n    string name\n  }",
            "Korean states" to "stateDiagram-v2\n  [*] --> Idle\n  대기 --> 실행 : 시작",
            "participant with a space" to "sequenceDiagram\n  A->>B: hi\n  Web Server->>B: hello",
            "participant with a hyphen" to "sequenceDiagram\n  A->>B: hi\n  api-gw->>B: hello",
            "message numbering" to "sequenceDiagram\n  autonumber\n  A->>B: hi",
            "flowchart prose" to "flowchart TD\n  A --> B\n  이 줄은 노드가 아닙니다",
            "x axis title" to "xychart-beta\n  x-axis \"월\" [a, b]\n  bar [10, 20]",
            "series name" to "xychart-beta\n  bar \"매출\" [10, 20]",
            "a point that is no number" to "xychart-beta\n  bar [10, 많음]",
            "y axis range" to "xychart-beta\n  x-axis [a, b]\n  y-axis \"원\" 0 --> 50\n  bar [10, 20]",
        )
        for ((name, source) in sources) {
            val state = render(source)
            assertTrue("$name -> $state", state is MermaidRenderState.PeleWebView)
        }
    }

    @Test
    fun rm05_fullyUnderstoodDiagramsStayNative() {
        val sources = listOf(
            "classDiagram\n  class Animal\n  Animal <|-- Dog : inherits",
            "erDiagram\n  USER\n  USER ||--o{ ORDER : places",
            "stateDiagram-v2\n  direction LR\n  [*] --> Idle\n  Idle --> Done : 완료",
            "sequenceDiagram\n  participant A\n  activate A\n  A->>B: hi\n  deactivate A",
        )
        for (source in sources) assertTrue(source, render(source) is MermaidRenderState.Ready)
    }

    @Test
    fun rm06_participantAliasIsDrawnAndSizesTheBox() {
        fun layout(alias: String): MermaidLayout.SequenceLayout {
            val parsed = MermaidParser.parse(
                "sequenceDiagram\n  participant U as $alias\n  actor S as 서버\n  U->>S: 요청\n  Note over U: 메모",
            ) as MermaidParseResult.Ready
            assertEquals(listOf("U", "S"), parsed.diagram.participants)
            return MermaidLayoutEngine.layout(parsed.diagram) as MermaidLayout.SequenceLayout
        }
        val short = layout("사용자")
        assertTrue(short.toString(), short.participants[0].toString().contains("사용자"))
        assertTrue(short.participants[1].toString().contains("서버"))
        val long = layout("아주 긴 이름을 가진 최종 사용자")
        assertTrue(long.participants[0].topRect.width > short.participants[0].topRect.width)
    }

    // ---- RM-18 / RM-20 / RM-21: math subset ----

    @Test
    fun rm18_addedCommandsRender() {
        assertEquals(listOf("\uD835\uDC9C"), mathTexts("""\mathcal{A}"""))
        assertEquals(listOf("\u2112"), mathTexts("""\mathscr{L}"""))
        assertEquals(listOf("\uD835\uDD24"), mathTexts("""\mathfrak{g}"""))
        assertEquals(listOf("n", "k"), mathTexts("""\binom{n}{k}"""))
        assertTrue("x" in mathTexts("""\boxed{x = 1}"""))
        assertTrue("n" in mathTexts("""\underbrace{a + b}_{n}"""))
        assertTrue("!" in mathTexts("""a \overset{!}{=} b"""))
        assertTrue(mathTexts("""E = mc^2 \tag{1}""").joinToString("").contains("(1)"))
        assertTrue("b" in mathTexts("""\begin{gathered} a \\ b \end{gathered}"""))
    }

    @Test
    fun rm20_lettersOutsideTextRender() {
        assertEquals("속도=거리", mathTexts("속도 = 거리").joinToString(""))
        assertTrue("é" in mathTexts("é + 1"))
    }

    @Test
    fun rm21_unbracedArgumentsTakeOneCharacter() {
        val power = layoutMath((parseMathTex("x^12") as MathParseResult.Supported).root, 20f, measurer).ops
            .filterIsInstance<MathDrawOp.Text>()
        assertEquals(listOf("x", "1", "2"), power.map { it.text }.sortedByDescending { it == "x" })
        assertTrue(power.first { it.text == "1" }.fontSizePx < power.first { it.text == "2" }.fontSizePx)
        assertEquals(setOf("1", "2"), mathTexts("""\frac12""").toSet())
        assertEquals(listOf("12"), mathTexts("12"))
    }

    @Test
    fun rm20_koreanProseBetweenPricesStaysText() {
        for (prose in listOf("가격은 5\$입니다. 할인가는 3\$입니다.", "US\$와 HK\$ 환율", "5\$입니다. a = 3\$")) {
            val shown = inlineMarkdown(prose, inlineColors, mathEnabled = true)
            assertEquals(prose, shown.text)
            assertTrue(prose, shown.getStringAnnotations(INLINE_MATH_TAG, 0, shown.length).isEmpty())
        }
        for (tex in listOf("속도 = 거리 / 시간", "x_합", "\\text{두 단어} + 값")) assertTrue(tex, isRenderableInlineMath(tex))
    }

    // ---- RM-03 / RM-24: lists ----

    @Test
    fun rm03_nestedListsAreListsAndNoMarkerLeaksIntoText() {
        val blocks = parseRichBlocks("- 하나\n    - 둘\n        1. 셋\n            - 넷\n- 다섯")
        val shape = blocks.toString()
        assertEquals(shape, 1, blocks.size)
        assertEquals(shape, 4, Regex("ListBlock\\(").findAll(shape).count())
        assertFalse(shape, shape.contains("- 둘") || shape.contains("1. 셋") || shape.contains("- 넷"))
    }

    @Test
    fun rm24_anOrderedListCanStartAtZero() {
        assertEquals(0, (parseRichBlocks("0. zero\n1. one").single() as RichBlock.ListBlock).start)
    }

    @Test
    fun rm05_theAliasMapKeepsIdsForMessagesAndNotes() {
        val diagram = (MermaidParser.parse("sequenceDiagram\n  participant U as 사용자\n  U->>S: 요청") as MermaidParseResult.Ready).diagram
        assertEquals(mapOf("U" to "사용자"), diagram.participantLabels)
        val layout = MermaidLayoutEngine.layout(diagram) as MermaidLayout.SequenceLayout
        assertEquals(listOf("사용자", "S"), layout.participants.map { it.label })
        assertEquals("U", layout.messages.single().message.sender)
    }

    // ---- RM-04 / RM-18: display and inline style ----

    private fun mathLayout(tex: String, display: Boolean): MathLayoutBox =
        layoutMath((parseMathTex(tex, display) as MathParseResult.Supported).root, 20f, measurer)

    private fun MathLayoutBox.text(value: String) = ops.filterIsInstance<MathDrawOp.Text>().first { it.text == value }

    @Test
    fun rm04_inlineLimitsSitBesideTheOperatorAndDisplayLimitsStack() {
        for ((command, glyph) in listOf("sum" to "\u2211", "prod" to "\u220F", "lim" to "lim")) {
            val tex = "\\$command" + "_{i}^{n} x"
            val inline = mathLayout(tex, display = false)
            val op = inline.text(glyph)
            assertTrue(command, inline.text("i").x >= op.x + op.width && inline.text("n").x >= op.x + op.width)
            val display = mathLayout(tex, display = true)
            val big = display.text(glyph)
            assertTrue(command, display.text("n").y + display.text("n").height <= big.y)
            assertTrue(command, display.text("i").y >= big.y + big.height)
            assertTrue(command, inline.height < display.height)
        }
    }

    @Test
    fun rm04_limitsCommandsOverrideTheStyleAndIntegralsGrowInDisplay() {
        val forced = mathLayout("""\sum\limits_{i}^{n} x""", display = false)
        assertTrue(forced.text("i").y >= forced.text("\u2211").y + forced.text("\u2211").height)
        val beside = mathLayout("""\sum\nolimits_{i}^{n} x""", display = true)
        assertTrue(beside.text("i").x >= beside.text("\u2211").width)
        val stackedIntegral = mathLayout("""\int\limits_{0}^{1} x""", display = true)
        assertTrue(stackedIntegral.text("0").y >= stackedIntegral.text("\u222B").height)
        assertTrue(mathLayout("""\int x""", true).text("\u222B").fontSizePx > mathLayout("""\int x""", false).text("\u222B").fontSizePx)
        assertTrue(mathLayout("""\textstyle\sum_{i} x""", true).text("i").x > 0f)
    }

    @Test
    fun rm18_bracesBoxesAndBinomialsHaveTheirShape() {
        val under = mathLayout("""\underbrace{a + b}_{n}""", display = true)
        val brace = under.ops.filterIsInstance<MathDrawOp.HorizontalBrace>().single()
        assertTrue(brace.y >= under.text("a").y + under.text("a").height && under.text("n").y >= brace.y + brace.height)
        assertEquals(4, mathLayout("""\boxed{x}""", true).ops.filterIsInstance<MathDrawOp.Line>().size)
        val binom = mathLayout("""\binom{n}{k}""", true)
        assertEquals(2, binom.ops.filterIsInstance<MathDrawOp.Delimiter>().size)
        assertTrue("no fraction bar", binom.ops.none { it is MathDrawOp.Line })
        assertTrue(binom.text("k").y >= binom.text("n").y + binom.text("n").height)
        val tagged = mathLayout("""\begin{aligned} a &= b \tag{1} \\ c &= d \tag{2} \end{aligned}""", true)
        assertTrue(tagged.text("(1)").x > tagged.text("b").x && tagged.text("(2)").y > tagged.text("(1)").y)
        assertTrue(parseMathTex("""a \tag{1} \tag{2}""") is MathParseResult.Unsupported)
    }

    @Test
    fun rm20_aCommandEndsAtTheFirstNonAsciiLetter() {
        assertEquals(listOf("\u03B1", "값"), mathTexts("""\alpha값"""))
        assertEquals(listOf("a", "\u00D7", "b"), mathTexts("a × b"))
        assertTrue(parseMathTex("a 😀 b") is MathParseResult.Unsupported)
    }

    @Test
    fun rm04_theInlineBoxPutsTheFormulaBaselineOnTheTextBaseline() {
        for (tex in listOf("x", """\frac{a}{b}""", """x_{i_{j}}""", """\sqrt{\frac{a}{b}}""")) {
            val layout = mathLayout(tex, display = false)
            val box = baselineAlignedBox(layout, textCentre = 5f, pad = 2f)
            assertEquals(tex, box.height / 2f + 5f, box.top + layout.baseline, 0.01f)
            assertTrue(tex, box.top >= 1.99f && box.top + layout.height <= box.height - 1.99f)
        }
    }

    // ---- RM-03 / RM-07 / RM-09 / RM-17 through the Rust document ----

    private fun plain(text: String) = RustRichMarkdownText(
        text,
        listOf(RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, displayUtf16Start = 0, displayUtf16End = text.length)),
    )

    private class Nodes(private val source: String) {
        val all = mutableListOf<RustRichMarkdownBlockNode>()

        fun add(parent: Int?, kind: RustRichMarkdownNodeKind, slice: String = ""): Int {
            val at = if (slice.isEmpty()) 0 else source.indexOf(slice)
            require(at >= 0) { slice }
            val span = RustMarkdownSpan(utf16Start = at.toLong(), utf16End = (at + slice.length).toLong())
            all += RustRichMarkdownBlockNode(parent, if (parent == null) 0 else all[parent].depth + 1, span, kind)
            return all.lastIndex
        }
    }

    private fun rustBlocks(source: String, build: Nodes.() -> Unit): List<RichBlock> {
        val nodes = Nodes(source).apply(build).all
        val roots = nodes.indices.filter { nodes[it].parent == null }
        RustRichMarkdownBridge.setRuntimeParserOverrideForTests { _, _ ->
            RustRichMarkdownDocument(
                roots.mapIndexed { index, root ->
                    val end = roots.getOrElse(index + 1) { nodes.size }
                    val block = nodes.subList(root, end).map { node -> node.copy(parent = node.parent?.minus(root)) }
                    RustRichMarkdownBlock(index.toLong(), nodes[root].span, block)
                },
            )
        }
        return parseRichBlocks(source)
    }

    @Test
    fun rm03_rustListItemsKeepNestedListsCodeAndTables() {
        val source = "0. 첫째\n   - [x] 끝남\n     ```kt\n     val x = 1\n     ```\n   | A |\n   |---|\n   | 1 |"
        val list = rustBlocks(source) {
            val outer = add(null, RustRichMarkdownNodeKind.ListBlock(true, 0, true, "."), source)
            val first = add(outer, RustRichMarkdownNodeKind.ListItem())
            add(first, RustRichMarkdownNodeKind.Paragraph(plain("첫째")), "첫째")
            val inner = add(first, RustRichMarkdownNodeKind.ListBlock(false, 1, true, "-"))
            val task = add(inner, RustRichMarkdownNodeKind.ListItem(checked = true))
            add(task, RustRichMarkdownNodeKind.Paragraph(plain("끝남")), "[x] 끝남")
            add(task, RustRichMarkdownNodeKind.CodeBlock(true, true, "kt", "kt", "val x = 1"))
            add(
                first,
                RustRichMarkdownNodeKind.Table(
                    listOf(TableColumnAlignment.START),
                    listOf(RustRichMarkdownTableCell(plain("A"))),
                    listOf(listOf(RustRichMarkdownTableCell(plain("1")))),
                ),
            )
        }.single() as RichBlock.ListBlock
        assertEquals("RM-24", 0, list.start)
        val item = list.items.single()
        assertEquals(listOf("Paragraph", "ListBlock", "Table"), item.blocks.map { it::class.simpleName })
        val task = (item.blocks[1] as RichBlock.ListBlock).items.single()
        assertEquals("RM-07", true, task.checked)
        assertEquals("끝남", (task.blocks[0] as RichBlock.Paragraph).text)
        assertEquals("val x = 1", (task.blocks[1] as RichBlock.Fence).code)
    }

    @Test
    fun rm09_quotesHoldBlocksAndAlertsHaveAKind() {
        val source = "> [!WARNING]\n> 조심 **하세요**\n> 다음 줄\n> - 하나"
        val display = "조심 하세요다음 줄"
        val quote = rustBlocks(source) {
            val root = add(null, RustRichMarkdownNodeKind.BlockQuote("WARNING"), source)
            val text = RustRichMarkdownText(
                display,
                listOf(
                    RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, displayUtf16Start = 0, displayUtf16End = 3),
                    RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, 1, displayUtf16Start = 3, displayUtf16End = 6),
                    RustRichMarkdownInlineRun(RustRichMarkdownRunKind.SOFT_BREAK),
                    RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, displayUtf16Start = 6, displayUtf16End = 10),
                ),
            )
            add(root, RustRichMarkdownNodeKind.Paragraph(text), "조심 **하세요**\n> 다음 줄")
            val list = add(root, RustRichMarkdownNodeKind.ListBlock(false, 1, true, "-"))
            val item = add(list, RustRichMarkdownNodeKind.ListItem())
            add(item, RustRichMarkdownNodeKind.Paragraph(plain("하나")), "하나")
        }.single() as RichBlock.Quote
        assertEquals(MarkdownAlertKind.WARNING, quote.alert)
        assertEquals("조심 **하세요**\n다음 줄", (quote.children[0] as RichBlock.Paragraph).text)
        assertTrue(quote.children[1] is RichBlock.ListBlock)

        RustRichMarkdownBridge.resetForTests()
        val parsed = parseRichBlocks("> [!NOTE]\n> 본문\n> - a\n>   - b\n>\n> ```\n> code\n> ```").single() as RichBlock.Quote
        assertEquals(MarkdownAlertKind.NOTE, parsed.alert)
        assertEquals(listOf("Paragraph", "ListBlock", "Fence"), parsed.children.map { it::class.simpleName })
        assertNull((parseRichBlocks("> [!OTHER]\n> x").single() as RichBlock.Quote).alert)
    }

    private val inlineColors = InlineMarkdownColors(Color.Blue, Color.Black, Color.LightGray)

    private fun annotated(inline: RustRichMarkdownText) =
        RustRichMarkdownBridge.richTextToAnnotatedString(inline, inlineColors, false, { false }, { false }, true)

    private fun links(text: AnnotatedString) = text.getStringAnnotations(LINK_TAG, 0, text.length).map { it.item }

    @Test
    fun rm17_theFirstParseIsWhatGetsDrawn() {
        val paragraph = rustBlocks("\\*x\\* 별") {
            add(null, RustRichMarkdownNodeKind.Paragraph(plain("*x* 별")), "\\*x\\* 별")
        }.single() as RichBlock.Paragraph
        val shown = annotated(checkNotNull(paragraph.inline))
        assertEquals("*x* 별", shown.text)
        assertTrue("no emphasis from the escaped stars", shown.spanStyles.none { it.item.fontStyle != null })
        assertEquals("the source keeps its escapes", "\\*x\\* 별", paragraph.text)
    }

    @Test
    fun rm17_referenceLinksResolveAndTheirDefinitionsLeaveTheText() {
        // What the Rust parser returns for this source: the reference stays text and the definition is a paragraph.
        val source = "[문서][1] \\*x\\*\n\n[1]: https://goat.si/docs"
        val rust = rustBlocks(source) {
            add(null, RustRichMarkdownNodeKind.Paragraph(plain("[문서][1] *x*")), "[문서][1] \\*x\\*")
            add(null, RustRichMarkdownNodeKind.Paragraph(plain("[1]: https://goat.si/docs")), "[1]: https://goat.si/docs")
        }
        RustRichMarkdownBridge.resetForTests()
        for (blocks in listOf(rust, parseRichBlocks(source))) {
            val paragraph = blocks.single() as RichBlock.Paragraph
            assertEquals("[문서](https://goat.si/docs) \\*x\\*", paragraph.text)
            val shown = inlineMarkdown(paragraph.text, inlineColors)
            assertEquals("문서 *x*", shown.text)
            assertEquals(listOf("https://goat.si/docs"), links(shown))
        }
    }

    @Test
    fun rm17_referencesResolveInListsTablesAndFoldsAndLeaveOtherBracketsAlone() {
        val definitions = "\n\n[Goat Docs]: <https://goat.si/a(b)> \"제목\"\n[2]: https://goat.si/2"
        fun text(source: String) = richBlocksToMarkdown(parseRichBlocks(source + definitions).take(1))
        assertEquals("- [goat  docs](<https://goat.si/a(b)>)", text("- [goat  docs]"))
        assertEquals("[둘](https://goat.si/2) [2](https://goat.si/2)", text("[둘][2] [2][]"))
        assertEquals("| [a](https://goat.si/2) |\n| --- |\n| b |", text("| [a][2] |\n|---|\n| b |"))
        for (same in listOf("\\[2]", "`[2]`", "[2](https://other.si)", "[없음][3]", "a[0]", "[a](https://x.com/p[2])", "\$a[2]\$", "\\(a[2]\\)")) assertEquals(same, text(same))
        assertEquals("[참고]: 내용", richBlocksToMarkdown(parseRichBlocks("[참고]: 내용")))
        for (log in listOf("[ERROR]: java.lang.NullPointerException", "[INFO]: /var/log/goat")) {
            assertEquals("text nobody refers to stays", log, richBlocksToMarkdown(parseRichBlocks(log)))
        }
        assertEquals("[^1]: https://goat.si", richBlocksToMarkdown(parseRichBlocks("[^1]: https://goat.si")))
        val fold = parseRichBlocks("<details>\n<summary>s</summary>\n\n[x][2]\n\n</details>" + definitions).first() as RichBlock.Details
        assertEquals("[x](https://goat.si/2)", (fold.children.single() as RichBlock.Paragraph).text)
    }

    @Test(timeout = 20_000)
    fun rm17_resolvingIsLinear() {
        parseRichBlocks("[".repeat(100_000) + "\n\n[1]: https://goat.si")
        parseRichBlocks("[".repeat(100_000) + "]".repeat(100_000) + "\n\n[1]: https://goat.si")
        parseRichBlocks("[a](".repeat(20_000) + "\n\n[1]: https://goat.si")
        parseRichBlocks("\\([".repeat(50_000) + "\n\n[1]: https://goat.si")
        parseRichBlocks("[a][1] ".repeat(20_000) + "\n\n[1]: https://goat.si")
        parseRichBlocks("[" + "a".repeat(100_000) + "]: x")
    }

    @Test
    fun rm17_textAroundAnImageKeepsTheFirstParse() {
        val text = "\\*a\\* ![그림](https://goat.si/a.png) b"
        val inline = RustRichMarkdownText(
            "*a* 그림 b",
            listOf(
                RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, displayUtf16Start = 0, displayUtf16End = 4),
                RustRichMarkdownInlineRun(RustRichMarkdownRunKind.IMAGE, imageIndex = 0, displayUtf16Start = 4, displayUtf16End = 6),
                RustRichMarkdownInlineRun(RustRichMarkdownRunKind.TEXT, displayUtf16Start = 6, displayUtf16End = 8),
            ),
        )
        val segments = splitMarkdownParagraphMedia(text)
        val parts = checkNotNull(splitInlineAtMedia(inline, segments))
        assertEquals(listOf("*a* ", null, " b"), parts.map { it?.let(::annotated)?.text })
        assertNull("an extra segment", splitInlineAtMedia(inline, segments + segments.first()))
    }

    // ---- JVM parser: offsets, loose lists, code in items ----

    @Test
    fun jvmParserNestsBlocksAtTheirOwnSourceOffsets() {
        val source = "1. one\n\n   ```kt\n   a\n\n   b\n   ```\n2. two\n   more\n  lazy\nafter"
        val blocks = parseRichBlocks(source)
        val list = blocks[0] as RichBlock.ListBlock
        assertEquals(2, list.items.size)
        val fence = list.items[0].blocks[1] as RichBlock.Fence
        assertEquals("a\n\nb", fence.code)
        assertEquals(source.indexOf("```kt"), fence.sourceOffset)
        assertEquals("two\nmore\nlazy", (list.items[1].blocks.single() as RichBlock.Paragraph).text)
        assertEquals("after", (blocks[1] as RichBlock.Paragraph).text)
        assertEquals(listOf(true, false, null), (parseRichBlocks("- [x] a\n- [ ] b\n- c").single() as RichBlock.ListBlock).items.map { it.checked })
    }

    @Test(timeout = 20_000)
    fun jvmParserStaysBoundedOnDeepAndLongNesting() {
        parseRichBlocks("- ".repeat(5_000) + "x")
        parseRichBlocks("> ".repeat(5_000) + "x")
        parseRichBlocks((0 until 3_000).joinToString("\n") { " ".repeat(2 * (it % 40)) + "- x" })
        parseRichBlocks("- a" + "\n".repeat(50_000) + "b")
    }

    @Test
    fun itemsReadAsMarkdownForTheUserBubble() {
        val list = parseRichBlocks("- [ ] 하나\n  - 둘\n    1. 셋").single() as RichBlock.ListBlock
        assertEquals("[ ] 하나\n- 둘\n  1. 셋", list.items.single().toMarkdown())
    }

    // ---- RM-08 / RM-26 ----

    @Test
    fun rm08_markerProbesCoverTheLongestNumber() {
        assertEquals("000.", orderedMarkerProbes(9, 92).first())
        assertEquals("00.", orderedMarkerProbes(9, 91).first())
        assertEquals("0.", orderedMarkerProbes(0, 0).first())
    }

    @Test
    fun rm26_aTableCopiesAsMarkdownAndCsv() {
        val source = "| 이름 | 값 |\n|:-:|--:|\n| **a\\|b** | 1,000 |\n| \"q\" | x<br>y |\n| z |"
        val table = parseRichBlocks(source).single() as RichBlock.Table
        val markdown = tableToMarkdown(table)
        assertEquals("| 이름 | 값 |\n| :---: | ---: |\n| **a\\|b** | 1,000 |\n| \"q\" | x<br>y |\n| z |  |", markdown)
        val again = parseRichBlocks(markdown).single() as RichBlock.Table
        assertEquals(table.header, again.header)
        assertEquals(table.rows[0], again.rows[0])
        val csv = tableToCsv(table) { row, column, cell -> tableCellText(table, row, column, cell, inlineColors) }
        assertEquals("이름,값\r\na|b,\"1,000\"\r\n\"\"\"q\"\"\",\"x\ny\"\r\nz,", csv)
    }
}

/** The same document drawn with real fonts: marker column, baselines, checkboxes, tall and wide inline formulas. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [34], qualifiers = "w411dp-h891dp-xxhdpi")
class Beta23MarkdownRenderTest {

    private data class Drawn(val text: String, val bounds: Rect, val layout: TextLayoutResult) {
        val baseline: Float get() = bounds.top + layout.firstBaseline
    }

    private class Screen(val texts: List<Drawn>, val nodes: List<SemanticsNode>, val checkboxes: List<Pair<ToggleableState, Rect>>) {
        fun text(value: String) = texts.firstOrNull { it.text == value } ?: error("$value not in ${texts.map { it.text }}")
    }

    private fun draw(markdown: String, name: String? = null, dark: Boolean = false): Screen {
        val controller = Robolectric.buildActivity(ComponentActivity::class.java).setup()
        val activity = controller.get()
        val navigator = GoatNavigator(GoatNavigationState(), GoatDestinationRegistry(), onUnregisteredRoute = {})
        try {
            activity.setContent {
                GoatNativeTheme(darkTheme = dark) {
                    CompositionLocalProvider(LocalGoatNavigator provides navigator) {
                        Box(Modifier.fillMaxSize().background(GoatTheme.colors.screen).padding(16.dp)) {
                            RichMarkdownDocument(markdown)
                        }
                    }
                }
            }
            repeat(4) { shadowOf(Looper.getMainLooper()).idleFor(Duration.ofMillis(300)) }
            val root = activity.window.decorView
            val owners = mutableListOf<ViewRootForTest>()
            fun walk(view: View) {
                if (view is ViewRootForTest) owners += view
                if (view is ViewGroup) for (i in 0 until view.childCount) walk(view.getChildAt(i))
            }
            walk(root)
            val nodes = owners.flatMap { it.semanticsOwner.getAllSemanticsNodes(mergingEnabled = false) }
            val texts = nodes.mapNotNull { node ->
                val text = node.config.getOrNull(SemanticsProperties.Text)?.singleOrNull() ?: return@mapNotNull null
                val results = mutableListOf<TextLayoutResult>()
                node.config.getOrNull(SemanticsActions.GetTextLayoutResult)?.action?.invoke(results)
                results.singleOrNull()?.let { Drawn(text.text, node.boundsInRoot, it) }
            }
            System.getenv("AND_B23_RENDER_DIR")?.takeIf { name != null }?.let { dir ->
                val bitmap = Bitmap.createBitmap(root.width, root.height, Bitmap.Config.ARGB_8888)
                root.draw(Canvas(bitmap))
                File(dir).mkdirs()
                File(dir, "b23-$name-${if (dark) "dark" else "light"}.png").outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
            }
            val checkboxes = nodes.mapNotNull { node ->
                node.config.getOrNull(SemanticsProperties.ToggleableState)?.let { it to node.boundsInRoot }
            }
            return Screen(texts, nodes, checkboxes)
        } finally {
            controller.pause().stop().destroy()
            shadowOf(Looper.getMainLooper()).idle()
        }
    }

    @Test
    fun rm08_everyNumberSharesOneTextColumnAndItsTextsBaseline() {
        val items = (9..101).joinToString("\n") { "$it. 항목$it" }
        val screen = draw(items)
        val left = screen.text("항목9").bounds.left
        for (number in listOf(9, 10, 20)) {
            val text = screen.text("항목$number")
            val marker = screen.text("$number.")
            assertEquals("$number", left, text.bounds.left, 0.5f)
            assertEquals("$number", text.baseline, marker.baseline, 1f)
            assertEquals("one line", 1, marker.layout.lineCount)
            assertFalse(marker.layout.hasVisualOverflow)
        }
    }

    @Test
    fun rm03_rm07_nestedListsIndentAndTasksAreCheckboxes() {
        val markdown = "- 바깥\n  1. 안쪽\n     - 더 안쪽\n- [x] 끝난 일\n- [ ] 남은 일\n\n  ```kt\n  val x = 1\n  ```"
        val screen = draw(markdown)
        assertTrue(screen.text("안쪽").bounds.left > screen.text("바깥").bounds.left)
        assertTrue(screen.text("더 안쪽").bounds.left > screen.text("안쪽").bounds.left)
        assertTrue(screen.texts.none { "[x]" in it.text || "[ ]" in it.text || it.text.startsWith("- ") })
        val boxes = screen.checkboxes
        assertEquals(listOf(ToggleableState.On, ToggleableState.Off), boxes.map { it.first })
        val done = screen.text("끝난 일")
        val letters = (done.layout.getLineTop(0) + done.layout.getLineBottom(0)) / 2f + done.bounds.top
        assertEquals("the box is centred on its text", letters, boxes[0].second.center.y, 9f)
    }

    @Test
    fun rm04_aLineGrowsForATallFormulaAndNothingOverlaps() {
        val filler = "앞 문장은 plain words that wrap over the line. ".repeat(3)
        val screen = draw(filler + "값은 $\\frac{\\frac{a}{b}}{\\frac{c}{d}}$ 이고 " + filler)
        val text = screen.texts.single()
        val layout = text.layout
        val rect = checkNotNull(layout.placeholderRects.single())
        val line = (0 until layout.lineCount).first { rect.center.y in layout.getLineTop(it)..layout.getLineBottom(it) }
        assertTrue("$rect", rect.top >= layout.getLineTop(line) - 1f && rect.bottom <= layout.getLineBottom(line) + 1f)
        val heights = (0 until layout.lineCount).map { layout.getLineBottom(it) - layout.getLineTop(it) }
        assertTrue("$heights", heights[line] > heights[0] * 1.3f)
        val usual = draw(filler).texts.single().layout
        assertEquals("other lines keep their height", usual.getLineBottom(1) - usual.getLineTop(1), heights[1], heights[1] * 0.12f)
    }

    @Test
    fun rm04_aFormulaWiderThanTheTextMovesToAScrollingLine() {
        val wide = (1..30).joinToString(" + ") { "x_{$it}" }
        val screen = draw("앞 $$wide$ 뒤")
        assertEquals(listOf("앞", "뒤"), screen.texts.map { it.text })
        assertTrue(screen.nodes.any { it.config.getOrNull(SemanticsProperties.HorizontalScrollAxisRange) != null })
        assertEquals(1, draw("앞 \$x^2\$ 뒤").texts.size)
    }

    @Test
    fun rm09_anAlertShowsItsTitleAndAQuoteItsList() {
        val screen = draw("> [!WARNING]\n> 조심하세요\n> - 하나\n>   - 둘")
        screen.text("Warning")
        assertTrue(screen.texts.none { "[!" in it.text })
        assertTrue(screen.text("둘").bounds.left > screen.text("하나").bounds.left)
        assertTrue(screen.text("하나").bounds.left > screen.text("조심하세요").bounds.left)
    }

    @Test
    fun rm17_aReferenceLinkIsDrawnAsItsText() {
        assertEquals(listOf("문서"), draw("[문서][1]\n\n[1]: https://goat.si/docs").texts.map { it.text })
    }

    @Test
    fun rm26_aTableHasACopyButton() {
        val labels = draw("| a | b |\n|---|---|\n| 1 | 2 |").nodes.flatMap { it.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() }
        assertTrue("$labels", "Copy" in labels)
    }

    @Test
    fun rendersForReview() {
        val lists = "8. 여덟\n9. 아홉 번째 항목은 줄이 바뀔 만큼 길어서 두 번째 줄도 같은 자리에서 시작해야 합니다\n10. 열\n    - 안쪽 bullet\n      - [x] 끝난 일\n      - [ ] 남은 일\n    - 코드\n\n      ```kt\n      val x = 1\n      ```\n\n> 인용문\n> - 하나\n>   - 둘\n\n> [!WARNING]\n> 되돌릴 수 없는 작업입니다.\n\n| 이름 | 값 |\n|---|--:|\n| a | 1 |\n| b | 22 |"
        val math = "인라인 $\\sum_{i=1}^{n} x_i$ 과 $\\frac{a+b}{c}$ 그리고 \$x^2 + y_1\$ 은 문장 안에 있고 다음 줄과 겹치지 않아야 합니다. Plain words follow the formula and wrap here.\n\n$$\\int_0^1 f(x)\\,dx = \\underbrace{a + b}_{\\text{합}} + \\binom{n}{k} \\tag{1}$$\n\n$$\\boxed{\\mathcal{L} = \\sum_{i=1}^{n} \\mathfrak{g}_i} \\overset{!}{=} 속도^2$$\n\n넓은 식 $" +
            (1..24).joinToString(" + ") { "x_{$it}" } + "$ 은 따로 스크롤됩니다."
        for (dark in listOf(false, true)) {
            draw(lists, "lists", dark)
            draw(math, "math", dark)
        }
    }
}
