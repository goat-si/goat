package si.goat.mobile.features.richcontent.math

import kotlin.math.max

/** Glyph metrics returned by Compose [androidx.compose.ui.text.TextMeasurer] or a test double. */
data class MeasuredMathText(
    val width: Float,
    val height: Float,
    val baseline: Float,
)

/** Abstraction over Compose text measurement so layout geometry is testable on the JVM. */
fun interface MathTextMeasurer {
    fun measure(text: String, fontSizePx: Float, style: MathTextStyle): MeasuredMathText
}

/** Draw primitives produced by [layoutMath] and painted onto a Compose Canvas. */
sealed interface MathDrawOp {
    data class Text(
        val text: String,
        val x: Float,
        val y: Float,
        val baselineY: Float,
        val fontSizePx: Float,
        val style: MathTextStyle,
        val width: Float,
        val height: Float,
    ) : MathDrawOp

    data class Line(
        val startX: Float,
        val startY: Float,
        val endX: Float,
        val endY: Float,
        val strokeWidth: Float,
    ) : MathDrawOp

    data class Radical(
        val x: Float,
        val y: Float,
        val hookWidth: Float,
        val bodyWidth: Float,
        val bodyHeight: Float,
        val strokeWidth: Float,
    ) : MathDrawOp

    /** The curly brace of `\overbrace` ([over], pointing up) or `\underbrace`. */
    data class HorizontalBrace(
        val x: Float,
        val y: Float,
        val width: Float,
        val height: Float,
        val strokeWidth: Float,
        val over: Boolean,
    ) : MathDrawOp

    data class Delimiter(
        val delimiter: MathDelimiter,
        val x: Float,
        val y: Float,
        val width: Float,
        val height: Float,
        val strokeWidth: Float,
    ) : MathDrawOp

    fun offset(dx: Float, dy: Float): MathDrawOp = when (this) {
        is Text -> copy(x = x + dx, y = y + dy, baselineY = baselineY + dy)
        is Line -> copy(startX = startX + dx, startY = startY + dy, endX = endX + dx, endY = endY + dy)
        is Radical -> copy(x = x + dx, y = y + dy)
        is HorizontalBrace -> copy(x = x + dx, y = y + dy)
        is Delimiter -> copy(x = x + dx, y = y + dy)
    }
}

/** Positioned layout box for a math expression: [baseline] is measured downward from top (y = 0). */
data class MathLayoutBox(
    val width: Float,
    val height: Float,
    val baseline: Float,
    val ops: List<MathDrawOp>,
)

/**
 * Pure-Kotlin TeX-style box layout engine over Compose text metrics.
 * Lays out fractions, sub/superscripts, big-operator limits, roots with optional index,
 * accents, stretchy delimiters, and matrices without Android framework dependencies.
 */
fun layoutMath(
    node: MathNode,
    baseFontSizePx: Float,
    measurer: MathTextMeasurer,
): MathLayoutBox {
    val engine = MathLayoutEngine(baseFontSizePx.coerceAtLeast(8f), measurer)
    return engine.layout(node, baseFontSizePx.coerceAtLeast(8f), nestedDepth = 0)
}

private class MathLayoutEngine(
    private val rootFontSize: Float,
    private val measurer: MathTextMeasurer,
) {
    private val minFontSize: Float = (rootFontSize * 0.56f).coerceAtLeast(8f)

    private fun axisOffset(fontSize: Float): Float = fontSize * 0.28f

    private fun ruleThickness(fontSize: Float): Float = (fontSize * 0.065f).coerceAtLeast(1.1f)

    fun layout(node: MathNode, fontSize: Float, nestedDepth: Int): MathLayoutBox = when (node) {
        is MathNode.Run -> layoutRun(node, fontSize)
        is MathNode.Space -> MathLayoutBox(
            width = max(0f, node.emWidth * fontSize),
            height = fontSize * 1.15f,
            baseline = fontSize * 0.85f,
            ops = emptyList(),
        )
        is MathNode.Row -> layoutRow(node.items, fontSize, nestedDepth)
        is MathNode.Fraction -> layoutFraction(node, fontSize, nestedDepth)
        is MathNode.Root -> layoutRoot(node, fontSize, nestedDepth)
        is MathNode.Script -> layoutScript(node, fontSize, nestedDepth)
        is MathNode.Delimited -> layoutDelimited(node, fontSize, nestedDepth)
        is MathNode.Accent -> layoutAccent(node, fontSize, nestedDepth)
        is MathNode.Boxed -> layoutBoxed(node, fontSize, nestedDepth)
        is MathNode.Brace -> layoutBrace(node, fontSize, nestedDepth)
        is MathNode.Matrix -> layoutMatrix(node, fontSize, nestedDepth)
    }

    private fun layoutRun(node: MathNode.Run, fontSize: Float): MathLayoutBox {
        val scaledSize = fontSize * node.glyphScale
        val measured = measurer.measure(node.text, scaledSize, node.style)
        val op = MathDrawOp.Text(
            text = node.text,
            x = 0f,
            y = 0f,
            baselineY = measured.baseline,
            fontSizePx = scaledSize,
            style = node.style,
            width = measured.width,
            height = measured.height,
        )
        return MathLayoutBox(
            width = measured.width,
            height = measured.height,
            // An enlarged operator is centred on the axis the fraction bars sit on, instead of growing upwards only.
            baseline = if (node.glyphScale > 1f) measured.height * 0.5f + axisOffset(fontSize) else measured.baseline,
            ops = listOf(op),
        )
    }

    private fun layoutRow(items: List<MathNode>, fontSize: Float, nestedDepth: Int): MathLayoutBox {
        if (items.isEmpty()) {
            return MathLayoutBox(0f, fontSize, fontSize * 0.8f, emptyList())
        }
        val boxes = items.map { layout(it, fontSize, nestedDepth) }
        val maxAscent = boxes.maxOf { it.baseline }
        val maxDescent = boxes.maxOf { it.height - it.baseline }
        val totalHeight = maxAscent + maxDescent
        val ops = mutableListOf<MathDrawOp>()
        var cursorX = 0f
        val opGap = fontSize * 0.22f
        val commaGap = fontSize * 0.14f
        val afterOperatorGap = fontSize * 0.17f

        for (i in items.indices) {
            val item = items[i]
            val box = boxes[i]
            val isOp = isOperator(item)
            val prevIsOp = i > 0 && isOperator(items[i - 1])
            val prevIsOpen = i > 0 && items[i - 1] is MathNode.Run && (items[i - 1] as MathNode.Run).text in setOf("(", "[")
            val isBinaryOp = isOp && i > 0 && !prevIsOp && !prevIsOpen
            if (isBinaryOp) {
                cursorX += opGap
            }
            val dy = maxAscent - box.baseline
            for (op in box.ops) {
                ops += op.offset(cursorX, dy)
            }
            cursorX += box.width
            if (isBinaryOp && i < items.lastIndex) {
                cursorX += opGap
            } else if (item is MathNode.Run && (item.text == "," || item.text == ";") && i < items.lastIndex) {
                cursorX += commaGap
            } else if (isLargeOperator(item) && i < items.lastIndex) {
                cursorX += afterOperatorGap
            }
        }
        return MathLayoutBox(
            width = cursorX,
            height = totalHeight,
            baseline = maxAscent,
            ops = ops,
        )
    }

    /** An operator, also under a mark (`\overset{!}{=}`), is spaced on both sides. */
    private fun isOperator(node: MathNode): Boolean = when (node) {
        is MathNode.Run -> node.isOperator
        is MathNode.Script -> node.stackLimits && isOperator(node.base)
        else -> false
    }

    /** A sum, limit or integral, with or without its limits. A thin space keeps them off the operand. */
    private fun isLargeOperator(node: MathNode): Boolean = when (node) {
        is MathNode.Run -> node.isBigOperator || node.text in MathSymbols.INTEGRAL_GLYPHS
        is MathNode.Script -> isLargeOperator(node.base)
        else -> false
    }

    private fun layoutBoxed(node: MathNode.Boxed, fontSize: Float, nestedDepth: Int): MathLayoutBox {
        val body = layout(node.body, fontSize, nestedDepth + 1)
        val stroke = ruleThickness(fontSize)
        val pad = fontSize * 0.26f + stroke
        val width = body.width + pad * 2f
        val height = body.height + pad * 2f
        val near = stroke * 0.5f
        val ops = body.ops.mapTo(mutableListOf()) { it.offset(pad, pad) }
        ops += MathDrawOp.Line(near, near, width - near, near, stroke)
        ops += MathDrawOp.Line(near, height - near, width - near, height - near, stroke)
        ops += MathDrawOp.Line(near, near, near, height - near, stroke)
        ops += MathDrawOp.Line(width - near, near, width - near, height - near, stroke)
        return MathLayoutBox(width = width, height = height, baseline = pad + body.baseline, ops = ops)
    }

    private fun layoutBrace(node: MathNode.Brace, fontSize: Float, nestedDepth: Int): MathLayoutBox {
        val body = layout(node.body, fontSize, nestedDepth + 1)
        val braceHeight = fontSize * 0.32f
        val gap = fontSize * 0.06f
        val bodyY = if (node.over) braceHeight + gap else 0f
        val ops = body.ops.mapTo(mutableListOf()) { it.offset(0f, bodyY) }
        ops += MathDrawOp.HorizontalBrace(
            x = 0f,
            y = if (node.over) 0f else body.height + gap,
            width = body.width,
            height = braceHeight,
            strokeWidth = ruleThickness(fontSize),
            over = node.over,
        )
        return MathLayoutBox(
            width = body.width,
            height = body.height + gap + braceHeight,
            baseline = bodyY + body.baseline,
            ops = ops,
        )
    }

    private fun layoutFraction(node: MathNode.Fraction, fontSize: Float, nestedDepth: Int): MathLayoutBox {
        val childSize = max(minFontSize, fontSize * if (nestedDepth == 0) 0.86f else 0.76f)
        val numBox = layout(node.numerator, childSize, nestedDepth + 1)
        val denBox = layout(node.denominator, childSize, nestedDepth + 1)
        val stroke = ruleThickness(fontSize)
        val hPad = fontSize * 0.14f
        val vGap = fontSize * 0.14f
        val innerWidth = max(numBox.width, denBox.width)
        val totalWidth = innerWidth + hPad * 2f

        val barY = numBox.height + vGap + stroke * 0.5f
        val denY = barY + stroke * 0.5f + vGap
        val totalHeight = denY + denBox.height
        val baseline = barY + axisOffset(fontSize)

        val numX = (totalWidth - numBox.width) * 0.5f
        val denX = (totalWidth - denBox.width) * 0.5f
        val ops = mutableListOf<MathDrawOp>()
        numBox.ops.forEach { ops += it.offset(numX, 0f) }
        if (node.rule) {
            ops += MathDrawOp.Line(
                startX = hPad * 0.35f,
                startY = barY,
                endX = totalWidth - hPad * 0.35f,
                endY = barY,
                strokeWidth = stroke,
            )
        }
        denBox.ops.forEach { ops += it.offset(denX, denY) }

        return MathLayoutBox(
            width = totalWidth,
            height = totalHeight,
            baseline = baseline,
            ops = ops,
        )
    }

    private fun layoutRoot(node: MathNode.Root, fontSize: Float, nestedDepth: Int): MathLayoutBox {
        val bodyBox = layout(node.body, fontSize, nestedDepth + 1)
        val stroke = ruleThickness(fontSize)
        val hookWidth = fontSize * 0.56f
        val topClearance = fontSize * 0.18f + stroke
        val rightPad = fontSize * 0.10f

        val indexBox = node.index?.let { idx ->
            val idxSize = max(minFontSize, fontSize * 0.58f)
            layout(idx, idxSize, nestedDepth + 1)
        }
        val indexExtraLeft = if (indexBox != null) max(0f, indexBox.width - hookWidth * 0.45f) else 0f
        val radicalX = indexExtraLeft
        val bodyX = radicalX + hookWidth + fontSize * 0.06f

        val bodyTopOffset = if (indexBox != null) {
            max(topClearance, indexBox.height - bodyBox.height * 0.40f)
        } else {
            topClearance
        }
        val radicalTop = bodyTopOffset - topClearance
        val radicalHeight = bodyBox.height + topClearance
        val totalWidth = bodyX + bodyBox.width + rightPad
        val totalHeight = bodyTopOffset + bodyBox.height
        val baseline = bodyTopOffset + bodyBox.baseline

        val ops = mutableListOf<MathDrawOp>()
        if (indexBox != null) {
            val idxX = max(0f, radicalX + hookWidth * 0.45f - indexBox.width)
            val idxY = max(0f, radicalTop + radicalHeight * 0.52f - indexBox.height)
            indexBox.ops.forEach { ops += it.offset(idxX, idxY) }
        }
        ops += MathDrawOp.Radical(
            x = radicalX,
            y = radicalTop,
            hookWidth = hookWidth,
            bodyWidth = bodyBox.width + fontSize * 0.06f + rightPad * 0.5f,
            bodyHeight = radicalHeight,
            strokeWidth = stroke,
        )
        bodyBox.ops.forEach { ops += it.offset(bodyX, bodyTopOffset) }

        return MathLayoutBox(
            width = totalWidth,
            height = totalHeight,
            baseline = baseline,
            ops = ops,
        )
    }

    private fun layoutScript(node: MathNode.Script, fontSize: Float, nestedDepth: Int): MathLayoutBox {
        val baseBox = layout(node.base, fontSize, nestedDepth)
        val scriptSize = max(minFontSize, fontSize * 0.70f)
        val subBox = node.subscript?.let { layout(it, scriptSize, nestedDepth + 1) }
        val supBox = node.superscript?.let { layout(it, scriptSize, nestedDepth + 1) }

        if (node.stackLimits) {
            return layoutStackedLimits(baseBox, subBox, supBox, fontSize)
        }

        val scriptX = baseBox.width + fontSize * 0.05f
        val supTopUnshifted = supBox?.let { baseBox.baseline - fontSize * 0.42f - it.baseline } ?: 0f
        val subTopUnshifted = subBox?.let { baseBox.baseline + fontSize * 0.24f - (it.baseline - it.height * 0.35f) } ?: 0f

        // Beside a tall base (a display integral, a bracketed fraction) the scripts sit at its corners.
        val tallBase = baseBox.height > fontSize * 1.6f
        var adjustedSupTop = if (tallBase) minOf(supTopUnshifted, 0f) else supTopUnshifted
        var adjustedSubTop = if (tallBase && subBox != null) max(subTopUnshifted, baseBox.height - subBox.height) else subTopUnshifted
        if (supBox != null && subBox != null) {
            val minGap = fontSize * 0.08f
            val overlap = (adjustedSupTop + supBox.height + minGap) - adjustedSubTop
            if (overlap > 0f) {
                adjustedSupTop -= overlap * 0.5f
                adjustedSubTop += overlap * 0.5f
            }
        }

        val minY = minOf(0f, if (supBox != null) adjustedSupTop else 0f, if (subBox != null) adjustedSubTop else 0f)
        val shiftY = -minY
        val maxY = maxOf(
            shiftY + baseBox.height,
            if (supBox != null) shiftY + adjustedSupTop + supBox.height else 0f,
            if (subBox != null) shiftY + adjustedSubTop + subBox.height else 0f,
        )

        val scriptWidth = max(subBox?.width ?: 0f, supBox?.width ?: 0f)
        val totalWidth = scriptX + scriptWidth
        val ops = mutableListOf<MathDrawOp>()
        baseBox.ops.forEach { ops += it.offset(0f, shiftY) }
        supBox?.ops?.forEach { ops += it.offset(scriptX, shiftY + adjustedSupTop) }
        subBox?.ops?.forEach { ops += it.offset(scriptX, shiftY + adjustedSubTop) }

        return MathLayoutBox(
            width = totalWidth,
            height = maxY,
            baseline = shiftY + baseBox.baseline,
            ops = ops,
        )
    }

    private fun layoutStackedLimits(
        baseBox: MathLayoutBox,
        subBox: MathLayoutBox?,
        supBox: MathLayoutBox?,
        fontSize: Float,
    ): MathLayoutBox {
        val gap = fontSize * 0.08f
        val totalWidth = maxOf(baseBox.width, subBox?.width ?: 0f, supBox?.width ?: 0f)
        val ops = mutableListOf<MathDrawOp>()
        var cursorY = 0f

        if (supBox != null) {
            val x = (totalWidth - supBox.width) * 0.5f
            supBox.ops.forEach { ops += it.offset(x, cursorY) }
            cursorY += supBox.height + gap
        }
        val baseY = cursorY
        val baseX = (totalWidth - baseBox.width) * 0.5f
        baseBox.ops.forEach { ops += it.offset(baseX, baseY) }
        cursorY += baseBox.height
        if (subBox != null) {
            cursorY += gap
            val x = (totalWidth - subBox.width) * 0.5f
            subBox.ops.forEach { ops += it.offset(x, cursorY) }
            cursorY += subBox.height
        }
        return MathLayoutBox(
            width = totalWidth,
            height = cursorY,
            baseline = baseY + baseBox.baseline,
            ops = ops,
        )
    }

    private fun layoutDelimited(node: MathNode.Delimited, fontSize: Float, nestedDepth: Int): MathLayoutBox {
        val bodyBox = layout(node.body, fontSize, nestedDepth + 1)
        return wrapWithDelimiters(bodyBox, node.left, node.right, fontSize)
    }

    private fun wrapWithDelimiters(
        bodyBox: MathLayoutBox,
        left: MathDelimiter,
        right: MathDelimiter,
        fontSize: Float,
    ): MathLayoutBox {
        val stroke = ruleThickness(fontSize)
        val leftWidth = delimiterWidth(left, fontSize)
        val rightWidth = delimiterWidth(right, fontSize)
        val pad = fontSize * 0.08f
        val vPad = fontSize * 0.08f
        val delimHeight = max(bodyBox.height + vPad * 2f, fontSize * 1.15f)
        val bodyY = (delimHeight - bodyBox.height) * 0.5f
        val ops = mutableListOf<MathDrawOp>()
        var cursorX = 0f

        if (left != MathDelimiter.NONE) {
            ops += MathDrawOp.Delimiter(left, cursorX, 0f, leftWidth, delimHeight, stroke)
            cursorX += leftWidth + pad
        }
        bodyBox.ops.forEach { ops += it.offset(cursorX, bodyY) }
        cursorX += bodyBox.width
        if (right != MathDelimiter.NONE) {
            cursorX += pad
            ops += MathDrawOp.Delimiter(right, cursorX, 0f, rightWidth, delimHeight, stroke)
            cursorX += rightWidth
        }

        return MathLayoutBox(
            width = cursorX,
            height = delimHeight,
            baseline = bodyY + bodyBox.baseline,
            ops = ops,
        )
    }

    private fun delimiterWidth(delimiter: MathDelimiter, fontSize: Float): Float = when (delimiter) {
        MathDelimiter.NONE -> 0f
        MathDelimiter.PIPE -> fontSize * 0.24f
        MathDelimiter.DOUBLE_PIPE -> fontSize * 0.40f
        MathDelimiter.LBRACE, MathDelimiter.RBRACE -> fontSize * 0.42f
        else -> fontSize * 0.36f
    }

    private fun layoutAccent(node: MathNode.Accent, fontSize: Float, nestedDepth: Int): MathLayoutBox {
        val bodyBox = layout(node.body, fontSize, nestedDepth + 1)
        val stroke = ruleThickness(fontSize)
        val ops = mutableListOf<MathDrawOp>()

        if (node.kind == MathAccentKind.OVERLINE) {
            val gap = fontSize * 0.12f
            val bodyY = stroke + gap
            ops += MathDrawOp.Line(0f, stroke * 0.5f, bodyBox.width, stroke * 0.5f, stroke)
            bodyBox.ops.forEach { ops += it.offset(0f, bodyY) }
            return MathLayoutBox(
                width = bodyBox.width,
                height = bodyY + bodyBox.height,
                baseline = bodyY + bodyBox.baseline,
                ops = ops,
            )
        }

        val glyph = node.kind.glyph ?: "\u00AF"
        val accentSize = max(minFontSize, fontSize * 0.78f)
        val measured = measurer.measure(glyph, accentSize, MathTextStyle.UPRIGHT)
        val accentShift = measured.height * 0.42f
        val totalWidth = max(bodyBox.width, measured.width)
        val bodyX = (totalWidth - bodyBox.width) * 0.5f
        val accentX = (totalWidth - measured.width) * 0.5f
        ops += MathDrawOp.Text(
            text = glyph,
            x = accentX,
            y = 0f,
            baselineY = measured.baseline,
            fontSizePx = accentSize,
            style = MathTextStyle.UPRIGHT,
            width = measured.width,
            height = measured.height,
        )
        bodyBox.ops.forEach { ops += it.offset(bodyX, accentShift) }
        return MathLayoutBox(
            width = totalWidth,
            height = accentShift + bodyBox.height,
            baseline = accentShift + bodyBox.baseline,
            ops = ops,
        )
    }

    private fun layoutMatrix(node: MathNode.Matrix, fontSize: Float, nestedDepth: Int): MathLayoutBox {
        val cellSize = max(minFontSize, fontSize * if (nestedDepth == 0) 0.94f else 0.84f)
        val numCols = node.rows.maxOfOrNull { it.size } ?: 0
        if (numCols == 0) return MathLayoutBox(0f, fontSize, fontSize * 0.8f, emptyList())

        val laidOut = node.rows.map { row ->
            (0 until numCols).map { col ->
                val cell = row.getOrNull(col)
                if (cell != null) layout(cell, cellSize, nestedDepth + 1)
                else MathLayoutBox(0f, cellSize, cellSize * 0.8f, emptyList())
            }
        }
        val colWidths = FloatArray(numCols) { col ->
            laidOut.maxOf { it[col].width }
        }
        val rowAscents = FloatArray(laidOut.size) { row ->
            laidOut[row].maxOf { it.baseline }
        }
        val rowDescents = FloatArray(laidOut.size) { row ->
            laidOut[row].maxOf { it.height - it.baseline }
        }

        val colGap = fontSize * 0.75f
        val rowGap = fontSize * 0.34f
        val innerWidth = colWidths.sum() + colGap * max(0, numCols - 1)
        val ops = mutableListOf<MathDrawOp>()
        var cursorY = 0f

        for (r in laidOut.indices) {
            val ascent = rowAscents[r]
            val rowHeight = ascent + rowDescents[r]
            var cursorX = 0f
            for (c in 0 until numCols) {
                val cell = laidOut[r][c]
                val cellX = if (node.kind.leftAlignColumns) {
                    cursorX
                } else {
                    cursorX + (colWidths[c] - cell.width) * 0.5f
                }
                val cellY = cursorY + (ascent - cell.baseline)
                cell.ops.forEach { ops += it.offset(cellX, cellY) }
                cursorX += colWidths[c] + colGap
            }
            cursorY += rowHeight + if (r < laidOut.lastIndex) rowGap else 0f
        }

        val totalHeight = cursorY
        val matrixBaseline = totalHeight * 0.5f + axisOffset(fontSize)
        val innerBox = MathLayoutBox(
            width = innerWidth,
            height = totalHeight,
            baseline = matrixBaseline,
            ops = ops,
        )
        return wrapWithDelimiters(innerBox, node.kind.left, node.kind.right, fontSize)
    }
}
