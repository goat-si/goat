package si.goat.mobile.features.richcontent.mermaid

/**
 * Quote- and bracket-aware statement, arrow, and node-token scanner for [MermaidFlowchartParser].
 * Runs in bounded O(N) time per statement even on adversarial inputs.
 */
internal object MermaidFlowchartTokenizer {
    private data class ShapeDelimiter(
        val open: String,
        val close: String,
        val shape: MermaidNodeShape,
    )

    private val SHAPE_DELIMITERS: List<ShapeDelimiter> = listOf(
        ShapeDelimiter("([", "])", MermaidNodeShape.STADIUM),
        ShapeDelimiter("(((", ")))", MermaidNodeShape.CIRCLE),
        ShapeDelimiter("((", "))", MermaidNodeShape.CIRCLE),
        ShapeDelimiter("[(", ")]", MermaidNodeShape.CYLINDER),
        ShapeDelimiter("{{", "}}", MermaidNodeShape.HEXAGON),
        ShapeDelimiter("[[", "]]", MermaidNodeShape.RECTANGLE),
        ShapeDelimiter("[", "]", MermaidNodeShape.RECTANGLE),
        ShapeDelimiter("(", ")", MermaidNodeShape.ROUNDED),
        ShapeDelimiter("{", "}", MermaidNodeShape.DIAMOND),
    )

    data class ScannedArrowOp(
        val isDashed: Boolean,
        val isThick: Boolean,
        val hasArrowhead: Boolean,
        val label: String?,
    )

    data class ParsedNodeToken(
        val node: MermaidNode,
        val isExplicitDeclaration: Boolean,
    )

    private data class DirectArrowMatch(
        val length: Int,
        val isDashed: Boolean,
        val isThick: Boolean,
        val hasArrowhead: Boolean,
    )

    private data class InlineArrowMatch(
        val endIndex: Int,
        val isDashed: Boolean,
        val isThick: Boolean,
        val hasArrowhead: Boolean,
        val label: String,
    )

    /**
     * Returns `true` if the character at [idx] opens a string quote. Double quotes always open a
     * quote; single quotes only open a quote at a delimiter/whitespace boundary so unquoted
     * English contractions like `User's` or `don't` do not break balancing or scanning.
     */
    fun isOpeningQuote(text: String, idx: Int): Boolean {
        val ch = text[idx]
        if (ch == '"') return true
        if (ch != '\'') return false
        if (idx == 0) return true
        val prev = text[idx - 1]
        return prev.isWhitespace() || prev == '[' || prev == '(' || prev == '{' ||
            prev == '|' || prev == ';' || prev == ',' || prev == ':'
    }

    fun splitTopLevelStatements(raw: String, separator: Char): List<String> {
        val parts = mutableListOf<String>()
        val current = StringBuilder()
        var quote: Char? = null
        var depth = 0
        var idx = 0
        while (idx < raw.length) {
            val ch = raw[idx]
            if (quote != null) {
                current.append(ch)
                if (ch == '\\' && idx + 1 < raw.length) {
                    idx++
                    current.append(raw[idx])
                } else if (ch == quote) {
                    quote = null
                }
                idx++
                continue
            }
            if (isOpeningQuote(raw, idx)) {
                quote = ch
                current.append(ch)
                idx++
                continue
            }
            if (ch == '[' || ch == '(' || ch == '{') depth++
            else if (ch == ']' || ch == ')' || ch == '}') depth = maxOf(0, depth - 1)

            if (ch == separator && depth == 0) {
                parts.add(current.toString().trim())
                current.clear()
            } else {
                current.append(ch)
            }
            idx++
        }
        parts.add(current.toString().trim())
        return parts
    }

    fun stripInlineComment(line: String): String {
        var quote: Char? = null
        var idx = 0
        while (idx < line.length) {
            val ch = line[idx]
            if (quote != null) {
                if (ch == '\\' && idx + 1 < line.length) {
                    idx += 2
                    continue
                }
                if (ch == quote) quote = null
                idx++
                continue
            }
            if (isOpeningQuote(line, idx)) {
                quote = ch
                idx++
                continue
            }
            if (ch == '%' && idx + 1 < line.length && line[idx + 1] == '%') {
                return line.substring(0, idx).trim()
            }
            idx++
        }
        return line.trim()
    }

    fun hasBalancedDelimiters(line: String): Boolean {
        var quote: Char? = null
        val stack = ArrayDeque<Char>()
        var i = 0
        while (i < line.length) {
            val ch = line[i]
            if (quote != null) {
                if (ch == '\\' && i + 1 < line.length) {
                    i += 2
                    continue
                }
                if (ch == quote) quote = null
                i++
                continue
            }
            if (isOpeningQuote(line, i)) {
                quote = ch
                i++
                continue
            }
            when (ch) {
                '[', '(', '{' -> stack.addLast(ch)
                ']' -> if (stack.removeLastOrNull() != '[') return false
                ')' -> if (stack.removeLastOrNull() != '(') return false
                '}' -> if (stack.removeLastOrNull() != '{') return false
            }
            i++
        }
        return quote == null && stack.isEmpty()
    }

    fun findTopLevelChar(text: String, target: Char): Int {
        var quote: Char? = null
        var idx = 0
        while (idx < text.length) {
            val ch = text[idx]
            if (quote != null) {
                if (ch == '\\' && idx + 1 < text.length) {
                    idx += 2
                    continue
                }
                if (ch == quote) quote = null
                idx++
                continue
            }
            if (isOpeningQuote(text, idx)) {
                quote = ch
                idx++
                continue
            }
            if (ch == target) return idx
            idx++
        }
        return -1
    }

    fun scanTopLevelArrows(line: String): Pair<List<String>, List<ScannedArrowOp>> {
        val segments = mutableListOf<String>()
        val ops = mutableListOf<ScannedArrowOp>()
        val current = StringBuilder()
        var quote: Char? = null
        var bracketDepth = 0
        var idx = 0
        val count = line.length
        var exhaustedSolidInline = false
        var exhaustedDottedInline = false
        var exhaustedThickInline = false

        fun isEndpointBoundary(afterIdx: Int): Boolean =
            afterIdx + 1 >= count || line[afterIdx + 1].isWhitespace() || line[afterIdx + 1] == '|'

        fun matchInlineClosing(kind: Int, pos: Int): Pair<Int, Boolean>? = when (kind) {
            0 -> { // solid: --...>, --...o, --...x, ---...
                if (pos + 3 <= count && line[pos] == '-' && line[pos + 1] == '-') {
                    var end = pos + 2
                    while (end < count && line[end] == '-') end++
                    when {
                        end < count && line[end] == '>' -> (end - pos + 1) to true
                        end < count && (line[end] == 'o' || line[end] == 'x') && isEndpointBoundary(end) ->
                            (end - pos + 1) to true
                        end - pos >= 3 && isEndpointBoundary(end - 1) -> (end - pos) to false
                        else -> null
                    }
                } else {
                    null
                }
            }
            1 -> { // dotted: .->, .-o, .-x, .-
                if (pos + 2 <= count && line[pos] == '.' && line[pos + 1] == '-') {
                    when {
                        pos + 3 <= count && line[pos + 2] == '>' -> 3 to true
                        pos + 3 <= count && (line[pos + 2] == 'o' || line[pos + 2] == 'x') && isEndpointBoundary(pos + 2) ->
                            3 to true
                        isEndpointBoundary(pos + 1) -> 2 to false
                        else -> null
                    }
                } else {
                    null
                }
            }
            else -> { // thick: ==...>, ===...
                if (pos + 3 <= count && line[pos] == '=' && line[pos + 1] == '=') {
                    var end = pos + 2
                    while (end < count && line[end] == '=') end++
                    when {
                        end < count && line[end] == '>' -> (end - pos + 1) to true
                        end - pos >= 3 && isEndpointBoundary(end - 1) -> (end - pos) to false
                        else -> null
                    }
                } else {
                    null
                }
            }
        }

        fun matchInlineLabelArrow(pos: Int): InlineArrowMatch? {
            if (pos > 0) {
                val prev = line[pos - 1]
                if (!prev.isWhitespace() && prev != ']' && prev != ')' && prev != '}' && prev != '"' && prev != '\'') {
                    return null
                }
            }
            if (pos + 2 >= count) return null
            val next = line[pos + 2]
            if (!next.isWhitespace() && next != '"' && next != '\'') return null

            val kind: Int = when {
                line.startsWith("--", pos) -> {
                    if (exhaustedSolidInline) return null
                    0
                }
                line.startsWith("-.", pos) -> {
                    if (exhaustedDottedInline) return null
                    1
                }
                line.startsWith("==", pos) -> {
                    if (exhaustedThickInline) return null
                    2
                }
                else -> return null
            }

            var scan = pos + 2
            while (scan < count && line[scan].isWhitespace()) scan++
            val labelStart = scan
            var innerQuote: Char? = null
            while (scan < count) {
                val c = line[scan]
                if (innerQuote != null) {
                    if (c == '\\' && scan + 1 < count) {
                        scan += 2
                        continue
                    }
                    if (c == innerQuote) innerQuote = null
                    scan++
                    continue
                }
                if (isOpeningQuote(line, scan)) {
                    innerQuote = c
                    scan++
                    continue
                }
                if (scan > labelStart) {
                    val prevChar = line[scan - 1]
                    if (prevChar.isWhitespace() || prevChar == '"' || prevChar == '\'') {
                        val closed = matchInlineClosing(kind, scan)
                        if (closed != null) {
                            val rawLabel = line.substring(labelStart, scan).trim()
                            if (rawLabel.isEmpty()) return null
                            return InlineArrowMatch(
                                endIndex = scan + closed.first,
                                isDashed = kind == 1,
                                isThick = kind == 2,
                                hasArrowhead = closed.second,
                                label = MermaidTextMeasure.normalizeLabel(rawLabel),
                            )
                        }
                    }
                }
                scan++
            }
            when (kind) {
                0 -> exhaustedSolidInline = true
                1 -> exhaustedDottedInline = true
                2 -> exhaustedThickInline = true
            }
            return null
        }

        fun matchOperator(pos: Int): DirectArrowMatch? {
            if (pos + 5 <= count && line.startsWith("<-.->", pos)) {
                return DirectArrowMatch(5, isDashed = true, isThick = false, hasArrowhead = true)
            }
            if (pos + 3 <= count && line.startsWith("-.", pos)) {
                var end = pos + 2
                while (end < count && line[end] == '.') end++
                if (end < count && line[end] == '-') {
                    end++
                    if (end < count && line[end] == '>') {
                        return DirectArrowMatch(end - pos + 1, isDashed = true, isThick = false, hasArrowhead = true)
                    }
                    if (end < count && (line[end] == 'o' || line[end] == 'x') && isEndpointBoundary(end)) {
                        return DirectArrowMatch(end - pos + 1, isDashed = true, isThick = false, hasArrowhead = true)
                    }
                    return DirectArrowMatch(end - pos, isDashed = true, isThick = false, hasArrowhead = false)
                }
            }
            if (pos + 4 <= count && line.startsWith("<==>", pos)) {
                return DirectArrowMatch(4, isDashed = false, isThick = true, hasArrowhead = true)
            }
            if (pos + 3 <= count && line.startsWith("==", pos)) {
                var end = pos + 2
                while (end < count && line[end] == '=') end++
                if (end < count && line[end] == '>') {
                    return DirectArrowMatch(end - pos + 1, isDashed = false, isThick = true, hasArrowhead = true)
                }
                if (end - pos >= 3) {
                    return DirectArrowMatch(end - pos, isDashed = false, isThick = true, hasArrowhead = false)
                }
            }
            if (pos + 4 <= count && line.startsWith("<-->", pos)) {
                return DirectArrowMatch(4, isDashed = false, isThick = false, hasArrowhead = true)
            }
            if (pos + 3 <= count && line.startsWith("--", pos)) {
                var end = pos + 2
                while (end < count && line[end] == '-') end++
                if (end < count && line[end] == '>') {
                    return DirectArrowMatch(end - pos + 1, isDashed = false, isThick = false, hasArrowhead = true)
                }
                if (end < count && (line[end] == 'o' || line[end] == 'x') && isEndpointBoundary(end)) {
                    return DirectArrowMatch(end - pos + 1, isDashed = false, isThick = false, hasArrowhead = true)
                }
                if (end - pos >= 3) {
                    return DirectArrowMatch(end - pos, isDashed = false, isThick = false, hasArrowhead = false)
                }
            }
            return null
        }

        while (idx < count) {
            val ch = line[idx]
            if (quote != null) {
                current.append(ch)
                if (ch == '\\' && idx + 1 < count) {
                    idx++
                    current.append(line[idx])
                } else if (ch == quote) {
                    quote = null
                }
                idx++
                continue
            }
            if (isOpeningQuote(line, idx)) {
                quote = ch
                current.append(ch)
                idx++
                continue
            }
            if (ch == '[' || ch == '(' || ch == '{') {
                bracketDepth++
                current.append(ch)
                idx++
                continue
            }
            if (ch == ']' || ch == ')' || ch == '}') {
                bracketDepth = maxOf(0, bracketDepth - 1)
                current.append(ch)
                idx++
                continue
            }
            if (bracketDepth == 0) {
                val inlineMatched = matchInlineLabelArrow(idx)
                if (inlineMatched != null) {
                    segments.add(current.toString().trim())
                    current.clear()
                    idx = inlineMatched.endIndex
                    ops.add(
                        ScannedArrowOp(
                            isDashed = inlineMatched.isDashed,
                            isThick = inlineMatched.isThick,
                            hasArrowhead = inlineMatched.hasArrowhead,
                            label = inlineMatched.label.takeIf { it.isNotEmpty() },
                        ),
                    )
                    continue
                }
                val matched = matchOperator(idx)
                if (matched != null) {
                    segments.add(current.toString().trim())
                    current.clear()
                    idx += matched.length
                    while (idx < count && line[idx].isWhitespace()) idx++
                    var edgeLabel: String? = null
                    if (idx < count && line[idx] == '|') {
                        idx++
                        val lbl = StringBuilder()
                        var pipeQuote: Char? = null
                        while (idx < count) {
                            val pc = line[idx]
                            if (pipeQuote != null) {
                                lbl.append(pc)
                                if (pc == '\\' && idx + 1 < count) {
                                    idx++
                                    lbl.append(line[idx])
                                } else if (pc == pipeQuote) {
                                    pipeQuote = null
                                }
                                idx++
                                continue
                            }
                            if (pc == '|') break
                            if (isOpeningQuote(line, idx)) pipeQuote = pc
                            lbl.append(pc)
                            idx++
                        }
                        if (idx < count && line[idx] == '|') idx++
                        val cleaned = MermaidTextMeasure.normalizeLabel(lbl.toString())
                        if (cleaned.isNotEmpty()) edgeLabel = cleaned
                    }
                    ops.add(
                        ScannedArrowOp(
                            isDashed = matched.isDashed,
                            isThick = matched.isThick,
                            hasArrowhead = matched.hasArrowhead,
                            label = edgeLabel,
                        ),
                    )
                    continue
                }
            }
            current.append(ch)
            idx++
        }
        segments.add(current.toString().trim())
        return segments to ops
    }

    fun parseNodeToken(raw: String): ParsedNodeToken {
        var trimmed = raw.trim().trim(';')
        trimmed = stripTrailingClassAnnotation(trimmed)

        val openIdx = trimmed.indexOfFirst { it == '[' || it == '(' || it == '{' }
        if (openIdx > 0) {
            val id = trimmed.substring(0, openIdx).trim()
            val suffix = trimmed.substring(openIdx)
            if (id.isNotEmpty()) {
                for (delim in SHAPE_DELIMITERS) {
                    if (matchesOuterDelimiter(suffix, delim.open, delim.close)) {
                        val rawLabel = suffix.substring(delim.open.length, suffix.length - delim.close.length)
                        val label = MermaidTextMeasure.normalizeLabel(rawLabel)
                        return ParsedNodeToken(
                            node = MermaidNode(
                                id = id,
                                label = label.ifEmpty { id },
                                shape = delim.shape,
                            ),
                            isExplicitDeclaration = true,
                        )
                    }
                }
            }
        }

        val cleanId = trimmed.trim('"', '\'', ' ')
        return ParsedNodeToken(
            node = MermaidNode(id = cleanId, label = cleanId, shape = MermaidNodeShape.RECTANGLE),
            isExplicitDeclaration = false,
        )
    }

    fun matchesOuterDelimiter(suffix: String, open: String, close: String): Boolean {
        if (!suffix.startsWith(open) || !suffix.endsWith(close) || suffix.length < open.length + close.length) {
            return false
        }
        val closeStart = suffix.length - close.length
        var depth = 0
        var quote: Char? = null
        var idx = 0
        while (idx < suffix.length) {
            val ch = suffix[idx]
            if (quote != null) {
                if (ch == '\\' && idx + 1 < suffix.length) {
                    idx += 2
                    continue
                }
                if (ch == quote) quote = null
                idx++
                continue
            }
            if (isOpeningQuote(suffix, idx)) {
                quote = ch
                idx++
                continue
            }
            when (ch) {
                '[', '(', '{' -> depth++
                ']', ')', '}' -> {
                    depth--
                    if (depth == 0 && idx < suffix.length - 1) return false
                    if (depth < open.length && idx < closeStart) return false
                }
            }
            idx++
        }
        return quote == null && depth == 0
    }

    private fun stripTrailingClassAnnotation(token: String): String {
        val markerIdx = token.lastIndexOf(":::")
        if (markerIdx <= 0) return token
        var quote: Char? = null
        var depth = 0
        var idx = 0
        while (idx < markerIdx) {
            val ch = token[idx]
            if (quote != null) {
                if (ch == '\\' && idx + 1 < markerIdx) {
                    idx += 2
                    continue
                }
                if (ch == quote) quote = null
                idx++
                continue
            }
            if (isOpeningQuote(token, idx)) {
                quote = ch
                idx++
                continue
            }
            when (ch) {
                '[', '(', '{' -> depth++
                ']', ')', '}' -> depth = maxOf(0, depth - 1)
            }
            idx++
        }
        if (quote != null || depth != 0) return token
        return token.substring(0, markerIdx).trim()
    }
}
