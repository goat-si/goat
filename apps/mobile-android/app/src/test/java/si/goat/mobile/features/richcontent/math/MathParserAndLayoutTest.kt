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
