package si.goat.mobile.features.richcontent.math

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test

class MathParserAndLayoutTest {

    private val testMeasurer = MathTextMeasurer { text, fontSizePx, _ ->
        MeasuredMathText(
            width = text.length.coerceAtLeast(1) * fontSizePx * 0.56f,
            height = fontSizePx * 1.24f,
            baseline = fontSizePx * 0.92f,
        )
    }

    private fun parseSupported(tex: String): MathNode {
        val result = parseMathTex(tex)
        assertTrue("Expected Supported for '$tex', got $result", result is MathParseResult.Supported)
        return (result as MathParseResult.Supported).root
    }

    private fun assertUnsupported(tex: String) {
        val result = parseMathTex(tex)
        assertTrue("Expected Unsupported for '$tex', got $result", result is MathParseResult.Unsupported)
    }

    // --- Construct layout tests ---

    @Test
    fun fractionLayoutPlacesNumeratorAboveBarAndDenominatorBelowBar() {
        val ast = parseSupported("""\frac{a + b}{c}""")
        val box = layoutMath(ast, baseFontSizePx = 20f, measurer = testMeasurer)

        val bar = box.ops.filterIsInstance<MathDrawOp.Line>().single()
        val texts = box.ops.filterIsInstance<MathDrawOp.Text>()
        val numOp = texts.first { it.text == "a" }
        val denOp = texts.first { it.text == "c" }

        assertTrue("Numerator must sit above fraction bar", numOp.y + numOp.height < bar.startY)
        assertTrue("Denominator must sit below fraction bar", denOp.y > bar.startY)
        assertEquals(bar.startY, bar.endY, 0.001f)
        assertTrue("Bar width must cover numerator", bar.endX - bar.startX >= numOp.width)
        assertTrue("Denominator must be horizontally centered", denOp.x > 0f)
    }

    @Test
    fun subscriptAndSuperscriptLayoutScaleAndAvoidOverlap() {
        val ast = parseSupported("""x_i^2""")
        val box = layoutMath(ast, baseFontSizePx = 20f, measurer = testMeasurer)
        val texts = box.ops.filterIsInstance<MathDrawOp.Text>()

        val base = texts.first { it.text == "x" }
        val sub = texts.first { it.text == "i" }
        val sup = texts.first { it.text == "2" }

        assertEquals(MathTextStyle.ITALIC, base.style)
        assertTrue("Superscript must use smaller font", sup.fontSizePx < base.fontSizePx)
        assertTrue("Subscript must use smaller font", sub.fontSizePx < base.fontSizePx)
        assertTrue("Scripts sit to the right of base", sup.x >= base.x + base.width && sub.x >= base.x + base.width)
        assertTrue("Superscript must sit higher than base top/midline", sup.y < base.y)
        assertTrue("Subscript must extend lower than base baseline", sub.y + sub.height > base.baselineY)
        assertTrue("Superscript and subscript must not overlap", sup.y + sup.height <= sub.y)
    }

    @Test
    fun bigOperatorStacksLimitsAboveAndBelow() {
        val ast = parseSupported("""\sum_{i=1}^{n} x_i""")
        val box = layoutMath(ast, baseFontSizePx = 20f, measurer = testMeasurer)
        val texts = box.ops.filterIsInstance<MathDrawOp.Text>()

        val sigma = texts.first { it.text == "\u2211" }
        val upper = texts.first { it.text == "n" }
        val lower = texts.first { it.text == "i" }

        assertTrue("Upper limit must be above sum symbol", upper.y + upper.height <= sigma.y)
        assertTrue("Lower limit must be below sum symbol", lower.y >= sigma.y + sigma.height)
    }

    @Test
    fun squareRootAndNthRootLayoutRadicalHookOverbarAndIndex() {
        val sqrtBox = layoutMath(parseSupported("""\sqrt{x + 1}"""), 20f, testMeasurer)
        val radical = sqrtBox.ops.filterIsInstance<MathDrawOp.Radical>().single()
        val xOp = sqrtBox.ops.filterIsInstance<MathDrawOp.Text>().first { it.text == "x" }

        assertTrue("Body sits to the right of radical hook", xOp.x >= radical.x + radical.hookWidth)
        assertTrue("Radical vinculum sits above body", radical.y < xOp.y)
        assertTrue("Overbar covers body width", radical.bodyWidth >= xOp.width)

        val cubeBox = layoutMath(parseSupported("""\sqrt[3]{y}"""), 20f, testMeasurer)
        val cubeRad = cubeBox.ops.filterIsInstance<MathDrawOp.Radical>().single()
        val indexOp = cubeBox.ops.filterIsInstance<MathDrawOp.Text>().first { it.text == "3" }
        val yOp = cubeBox.ops.filterIsInstance<MathDrawOp.Text>().first { it.text == "y" }

        assertTrue("Root index uses smaller font", indexOp.fontSizePx < yOp.fontSizePx)
        assertTrue("Root index sits left of radicand", indexOp.x + indexOp.width <= yOp.x)
        assertTrue("Root index sits above bottom of radical", indexOp.y + indexOp.height < cubeRad.y + cubeRad.bodyHeight)
    }

    @Test
    fun greekLettersOperatorsRelationsAndTextFontStylesRenderCorrectly() {
        val rnExample =
            """\lambda_{\text{board}} = \frac{12 + 5 + 5}{3} \approx \mathbf{7.3\text{턴 / 10분}} \quad (\text{PR 담당 라우팅 + 팬아웃 시 } \frac{12 + 1 + 1}{3} \approx \mathbf{4.7\text{턴 / 10분}})"""
        val ast = parseSupported(rnExample)
        val box = layoutMath(ast, 18f, testMeasurer)
        val texts = box.ops.filterIsInstance<MathDrawOp.Text>()

        val lambda = texts.first { it.text == "\u03BB" }
        assertEquals(MathTextStyle.ITALIC, lambda.style)
        val board = texts.first { it.text == "board" }
        assertEquals(MathTextStyle.UPRIGHT, board.style)
        val approx = texts.first { it.text == "\u2248" }
        assertEquals(MathTextStyle.UPRIGHT, approx.style)
        val boldNum = texts.first { it.text == "7.3" }
        assertEquals(MathTextStyle.BOLD_UPRIGHT, boldNum.style)
        val boldKorean = texts.first { it.text == "턴 / 10분" }
        assertEquals(MathTextStyle.BOLD_UPRIGHT, boldKorean.style)
        assertEquals(2, box.ops.filterIsInstance<MathDrawOp.Line>().size)
    }

    @Test
    fun uppercaseGreekRelationsArrowsBlackboardBoldAndAccentsParseAndLayout() {
        val ast = parseSupported("""\forall x \in \mathbb{R}, \Delta \leq \Omega \implies \hat{x} + \overline{a + b} \neq \infty""")
        val box = layoutMath(ast, 18f, testMeasurer)
        val textValues = box.ops.filterIsInstance<MathDrawOp.Text>().map { it.text }

        assertTrue("\u2200" in textValues) // forall
        assertTrue("\u2208" in textValues) // in
        assertTrue("\u211D" in textValues) // R blackboard bold
        assertTrue("\u0394" in textValues) // Delta
        assertTrue("\u2264" in textValues) // leq
        assertTrue("\u03A9" in textValues) // Omega
        assertTrue("\u21D2" in textValues) // implies
        assertTrue("\u2260" in textValues) // neq
        assertTrue("\u221E" in textValues) // infty
        assertTrue("Overline draws a horizontal Line", box.ops.filterIsInstance<MathDrawOp.Line>().isNotEmpty())
    }

    @Test
    fun stretchyDelimitersAndMatricesLayoutRowsColumnsAndBrackets() {
        val delimBox = layoutMath(parseSupported("""\left( \frac{a}{b} \right)"""), 20f, testMeasurer)
        val delims = delimBox.ops.filterIsInstance<MathDrawOp.Delimiter>()
        assertEquals(2, delims.size)
        assertEquals(MathDelimiter.LPAREN, delims[0].delimiter)
        assertEquals(MathDelimiter.RPAREN, delims[1].delimiter)
        val bar = delimBox.ops.filterIsInstance<MathDrawOp.Line>().single()
        assertTrue("Left paren sits left of fraction bar", delims[0].x + delims[0].width <= bar.startX)
        assertTrue("Right paren sits right of fraction bar", delims[1].x >= bar.endX)

        val matBox = layoutMath(
            parseSupported("""\begin{pmatrix} 1 & 2 \\ 3 & 4 \end{pmatrix}"""),
            20f,
            testMeasurer,
        )
        val matDelims = matBox.ops.filterIsInstance<MathDrawOp.Delimiter>()
        assertEquals(listOf(MathDelimiter.LPAREN, MathDelimiter.RPAREN), matDelims.map { it.delimiter })
        val cells = matBox.ops.filterIsInstance<MathDrawOp.Text>().associateBy { it.text }
        val c1 = cells.getValue("1")
        val c2 = cells.getValue("2")
        val c3 = cells.getValue("3")
        val c4 = cells.getValue("4")
        assertTrue("Col 1 left of Col 2", c1.x < c2.x && c3.x < c4.x)
        assertTrue("Row 1 above Row 2", c1.y < c3.y && c2.y < c4.y)
        assertTrue("Brackets enclose matrix horizontally", matDelims[0].x < c1.x && matDelims[1].x > c2.x)
    }

    @Test
    fun casesEnvironmentUsesLeftBraceAndNoRightDelimiter() {
        val ast = parseSupported("""f(x) = \begin{cases} 1 & x \geq 0 \\ 0 & x < 0 \end{cases}""")
        val box = layoutMath(ast, 18f, testMeasurer)
        val delims = box.ops.filterIsInstance<MathDrawOp.Delimiter>()
        assertEquals(1, delims.size)
        assertEquals(MathDelimiter.LBRACE, delims.single().delimiter)
    }

    // --- Hostile input caps & fallback tests ---

    @Test
    fun rejectsHostileLengthDepthNodeCountAndMatrixCaps() {
        assertUnsupported("")
        assertUnsupported("   \n\t  ")
        assertUnsupported("x".repeat(MathLimits.MAX_TEX_LENGTH + 1))

        val tooDeepBraces = "{".repeat(MathLimits.MAX_NESTING_DEPTH + 2) + "x" + "}".repeat(MathLimits.MAX_NESTING_DEPTH + 2)
        assertUnsupported(tooDeepBraces)

        val tooDeepFracs = "\\frac{1}{".repeat(MathLimits.MAX_NESTING_DEPTH + 1) + "2" + "}".repeat(MathLimits.MAX_NESTING_DEPTH + 1)
        assertUnsupported(tooDeepFracs)

        val tooManyNodes = "x + ".repeat(MathLimits.MAX_AST_NODES) + "1"
        assertUnsupported(tooManyNodes)

        val tooManyRows = "\\begin{matrix}" + (1..(MathLimits.MAX_MATRIX_ROWS + 2)).joinToString(" \\\\ ") + "\\end{matrix}"
        assertUnsupported(tooManyRows)
    }

    @Test
    fun rejectsUnknownCommandsUnsupportedEnvironmentsAndSyntaxErrors() {
        assertUnsupported("""\newcommand{\foo}{1}""")
        assertUnsupported("""\href{https://evil.example}{click}""")
        assertUnsupported("""\unknowncommand{x}""")
        assertUnsupported("""\begin{tikzpicture}\draw (0,0) -- (1,1);\end{tikzpicture}""")
        assertUnsupported("""\frac{1}""")
        assertUnsupported("""{a + b""")
        assertUnsupported("""a + b}""")
        assertUnsupported("""\left( a + b""")
        assertUnsupported("""x^2^3""")
        assertUnsupported("""x_1_2""")
        assertUnsupported("""\begin{pmatrix} 1 & 2 \end{bmatrix}""")
    }

    @Test
    fun acceptsBoundaryLengthAndNestingWithinCaps() {
        val okDepth = "{".repeat(MathLimits.MAX_NESTING_DEPTH - 1) + "x" + "}".repeat(MathLimits.MAX_NESTING_DEPTH - 1)
        assertNotNull(parseSupported(okDepth))
    }
}
