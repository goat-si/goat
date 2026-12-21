package si.goat.mobile.features.richcontent.mermaid

import kotlin.math.ceil
import kotlin.math.hypot
import kotlin.math.max

/**
 * CJK / Korean-aware text measurement, wrapping, and label normalization shared across
 * Mermaid parsing, layout, and Canvas rendering.
 */
internal object MermaidTextMeasure {
    const val NODE_FONT_SIZE: Float = 13f
    const val NODE_LINE_HEIGHT: Float = 17.5f
    const val EDGE_LABEL_FONT_SIZE: Float = 12f
    const val EDGE_LABEL_LINE_HEIGHT: Float = 15.5f
    const val SUBGRAPH_TITLE_FONT_SIZE: Float = 12.5f
    const val SUBGRAPH_TITLE_LINE_HEIGHT: Float = 17f

    private val BR_TAG_REGEX = Regex("""<\s*br\s*/?\s*>""", RegexOption.IGNORE_CASE)

    /**
     * Normalizes Mermaid labels:
     * - Strips matching outer double or single quotes (only when the quote spans the full string).
     * - Unescapes `\"` and `\'`.
     * - Normalizes `<br/>`, `<br />`, `<br>` (case-insensitive) to `\n`.
     * - Trims extraneous whitespace on each line while preserving intentional newlines.
     */
    fun normalizeLabel(raw: String): String {
        val unquoted = stripMatchingOuterQuotes(raw.trim())
        val withNewlines = BR_TAG_REGEX.replace(unquoted, "\n")
        return withNewlines
            .split('\n')
            .joinToString("\n") { it.trim() }
            .trim()
    }

    fun stripMatchingOuterQuotes(raw: String): String {
        val trimmed = raw.trim()
        if (trimmed.length < 2) return trimmed
        val first = trimmed.first()
        if ((first == '"' || first == '\'') && trimmed.last() == first) {
            var i = 1
            while (i < trimmed.length - 1) {
                val ch = trimmed[i]
                if (ch == '\\' && i + 1 < trimmed.length - 1) {
                    i += 2
                    continue
                }
                if (ch == first) return trimmed
                i++
            }
            return trimmed
                .substring(1, trimmed.length - 1)
                .replace("\\\"", "\"")
                .replace("\\'", "'")
                .trim()
        }
        return trimmed
    }

    /**
     * Deterministic glyph-width estimate handling Hangul/CJK wide code points (~0.98em),
     * dashes/arrows (~0.85em), uppercase (~0.72em), and narrow Latin/punctuation (~0.38em)
     * so Korean labels never clip inside boxes, diamonds, or subgraph headers.
     */
    fun estimateTextWidth(text: String, fontSize: Float = NODE_FONT_SIZE): Float {
        var width = 0f
        var idx = 0
        while (idx < text.length) {
            val cp = Character.codePointAt(text, idx)
            idx += Character.charCount(cp)
            width += when {
                Character.isWhitespace(cp) -> fontSize * 0.34f
                isWideCodePoint(cp) -> fontSize * 0.98f
                cp == 0x2013 || cp == 0x2014 || cp in 0x2190..0x21FF -> fontSize * 0.85f
                cp == 'i'.code || cp == 'l'.code || cp == 'I'.code || cp == 't'.code ||
                    cp == 'f'.code || cp == 'r'.code || cp == 'j'.code || cp == '.'.code ||
                    cp == ','.code || cp == ':'.code || cp == ';'.code || cp == '!'.code ||
                    cp == '|'.code || cp == '\''.code -> fontSize * 0.38f
                cp in 'A'.code..'Z'.code || cp == '@'.code || cp == '%'.code -> fontSize * 0.72f
                else -> fontSize * 0.60f
            }
        }
        return width * 1.06f
    }

    fun wrapLabel(label: String, fontSize: Float, maxLineWidth: Float): List<String> {
        val explicitLines = label.split('\n')
        val result = mutableListOf<String>()
        for (rawLine in explicitLines) {
            val trimmed = rawLine.trim()
            if (trimmed.isEmpty()) continue
            if (estimateTextWidth(trimmed, fontSize) <= maxLineWidth) {
                result.add(trimmed)
                continue
            }
            val words = trimmed.split(Regex("\\s+")).filter { it.isNotEmpty() }
            if (words.size > 1) {
                var current = ""
                for (word in words) {
                    val candidate = if (current.isEmpty()) word else "$current $word"
                    if (current.isNotEmpty() && estimateTextWidth(candidate, fontSize) > maxLineWidth) {
                        result.add(current)
                        if (estimateTextWidth(word, fontSize) > maxLineWidth) {
                            val chunks = breakLongWord(word, fontSize, maxLineWidth)
                            result.addAll(chunks.dropLast(1))
                            current = chunks.lastOrNull().orEmpty()
                        } else {
                            current = word
                        }
                    } else if (current.isEmpty() && estimateTextWidth(word, fontSize) > maxLineWidth) {
                        val chunks = breakLongWord(word, fontSize, maxLineWidth)
                        result.addAll(chunks.dropLast(1))
                        current = chunks.lastOrNull().orEmpty()
                    } else {
                        current = candidate
                    }
                }
                if (current.isNotEmpty()) result.add(current)
            } else {
                result.addAll(breakLongWord(trimmed, fontSize, maxLineWidth))
            }
        }
        return result.ifEmpty { listOf(label) }
    }

    data class MeasuredNode(
        val width: Float,
        val height: Float,
        val wrappedLines: List<String>,
    )

    fun measureNode(node: MermaidNode): MeasuredNode {
        val maxSingleLine = when (node.shape) {
            MermaidNodeShape.DIAMOND -> 112f
            MermaidNodeShape.CIRCLE -> 84f
            MermaidNodeShape.HEXAGON -> 168f
            MermaidNodeShape.RECTANGLE,
            MermaidNodeShape.ROUNDED,
            MermaidNodeShape.STADIUM,
            MermaidNodeShape.CYLINDER,
            -> 210f
        }

        val lines = wrapLabel(node.label, NODE_FONT_SIZE, maxSingleLine)
        val textW = lines.maxOfOrNull { estimateTextWidth(it, NODE_FONT_SIZE) } ?: 36f
        val textH = lines.size * NODE_LINE_HEIGHT

        return when (node.shape) {
            MermaidNodeShape.DIAMOND -> {
                val h = max(68f, textH + 42f)
                val chordFraction = max(0.45f, 1f - (textH + 10f) / h)
                val w = ((textW + 24f) / chordFraction).coerceIn(112f, 272f)
                MeasuredNode(ceil(w), ceil(h), lines)
            }
            MermaidNodeShape.CIRCLE -> {
                val diameter = (hypot(textW, textH) + 24f).coerceIn(56f, 124f)
                MeasuredNode(ceil(diameter), ceil(diameter), lines)
            }
            MermaidNodeShape.CYLINDER -> {
                val w = (textW + 34f).coerceIn(92f, 260f)
                val h = max(50f, textH + 32f)
                MeasuredNode(ceil(w), ceil(h), lines)
            }
            MermaidNodeShape.HEXAGON -> {
                val w = (textW + 52f).coerceIn(104f, 264f)
                val h = max(44f, textH + 22f)
                MeasuredNode(ceil(w), ceil(h), lines)
            }
            MermaidNodeShape.STADIUM -> {
                val w = (textW + 38f).coerceIn(92f, 260f)
                val h = max(42f, textH + 20f)
                MeasuredNode(ceil(w), ceil(h), lines)
            }
            MermaidNodeShape.RECTANGLE,
            MermaidNodeShape.ROUNDED,
            -> {
                val w = (textW + 32f).coerceIn(88f, 260f)
                val h = max(42f, textH + 20f)
                MeasuredNode(ceil(w), ceil(h), lines)
            }
        }
    }

    private fun breakLongWord(word: String, fontSize: Float, maxLineWidth: Float): List<String> {
        val parts = mutableListOf<String>()
        val current = StringBuilder()
        var idx = 0
        while (idx < word.length) {
            val cp = Character.codePointAt(word, idx)
            val charCount = Character.charCount(cp)
            val piece = word.substring(idx, idx + charCount)
            val candidate = current.toString() + piece
            if (current.isNotEmpty() && estimateTextWidth(candidate, fontSize) > maxLineWidth) {
                parts.add(current.toString())
                current.clear()
                current.append(piece)
            } else {
                current.append(piece)
            }
            idx += charCount
        }
        if (current.isNotEmpty()) parts.add(current.toString())
        return parts.ifEmpty { listOf(word) }
    }

    private fun isWideCodePoint(cp: Int): Boolean =
        cp in 0x1100..0x11FF ||
            cp in 0x2E80..0x9FFF ||
            cp in 0xAC00..0xD7AF ||
            cp in 0xF900..0xFAFF ||
            cp in 0xFE30..0xFE6F ||
            cp in 0xFF00..0xFF60 ||
            cp in 0x1F300..0x1FAFF ||
            cp in 0x20000..0x2FA1F
}
