package si.goat.mobile.features.richcontent.math

/**
 * Parses a bounded LaTeX math subset into a [MathNode] AST with strict length, nesting depth,
 * AST node count, and matrix cell caps. Any construct outside the supported subset or exceeding
 * hostile-input bounds returns [MathParseResult.Unsupported] so the caller falls back cleanly to
 * the code block RN shows when math rendering is off.
 */
fun parseMathTex(raw: String): MathParseResult {
    if (raw.length > MathLimits.MAX_TEX_LENGTH) {
        return MathParseResult.Unsupported("Math exceeds maximum length (${MathLimits.MAX_TEX_LENGTH})")
    }
    val trimmed = raw.trim()
    if (trimmed.isEmpty()) {
        return MathParseResult.Unsupported("Empty math expression")
    }
    val parser = MathTexParser(trimmed)
    return try {
        val node = parser.parseDocument()
        MathParseResult.Supported(node)
    } catch (e: UnsupportedMathException) {
        MathParseResult.Unsupported(e.message ?: "Unsupported LaTeX construct")
    }
}

private class UnsupportedMathException(message: String) : RuntimeException(message)

private class MathTexParser(private val src: String) {
    private var pos: Int = 0
    private var depth: Int = 0
    private var nodeCount: Int = 0

    private fun countNode(): Unit {
        nodeCount++
        if (nodeCount > MathLimits.MAX_AST_NODES) {
            throw UnsupportedMathException("Math exceeds AST node limit (${MathLimits.MAX_AST_NODES})")
        }
    }

    private inline fun <T> withDepth(block: () -> T): T {
        depth++
        if (depth > MathLimits.MAX_NESTING_DEPTH) {
            throw UnsupportedMathException("Math exceeds nesting depth limit (${MathLimits.MAX_NESTING_DEPTH})")
        }
        return try {
            block()
        } finally {
            depth--
        }
    }

    fun parseDocument(): MathNode {
        val lines = mutableListOf<List<MathNode>>()
        val currentRow = mutableListOf<MathNode>()
        var sawLineBreak = false
        while (true) {
            skipWhitespaceAndComments()
            if (pos >= src.length) break
            if (src.startsWith("\\\\", pos)) {
                pos += 2
                consumeOptionalBracketSpacing()
                lines += listOf(collapseRow(currentRow.toList()))
                currentRow.clear()
                sawLineBreak = true
                continue
            }
            if (src[pos] == '}') {
                throw UnsupportedMathException("Unmatched closing brace")
            }
            if (src[pos] == '&') {
                throw UnsupportedMathException("Column separator '&' outside matrix or aligned environment")
            }
            currentRow += parseAtomWithScripts(styleOverride = null)
        }
        if (!sawLineBreak) {
            if (currentRow.isEmpty()) throw UnsupportedMathException("Empty math expression")
            return collapseRow(currentRow)
        }
        if (currentRow.isNotEmpty()) {
            lines += listOf(collapseRow(currentRow))
        }
        if (lines.size > MathLimits.MAX_MATRIX_ROWS) {
            throw UnsupportedMathException("Math exceeds maximum line count (${MathLimits.MAX_MATRIX_ROWS})")
        }
        countNode()
        return MathNode.Matrix(MathMatrixKind.ALIGNED, lines)
    }

    private fun parseSequence(
        stopAtRight: Boolean = false,
        stopAtBrace: Boolean = false,
        stopAtCellEnd: Boolean = false,
        styleOverride: MathTextStyle? = null,
    ): MathNode {
        val items = mutableListOf<MathNode>()
        while (true) {
            skipWhitespaceAndComments()
            if (pos >= src.length) {
                if (stopAtBrace) throw UnsupportedMathException("Unclosed '{'")
                if (stopAtRight) throw UnsupportedMathException("Unclosed '\\left'")
                break
            }
            val c = src[pos]
            if (stopAtBrace && c == '}') {
                pos++
                break
            }
            if (!stopAtBrace && c == '}') {
                throw UnsupportedMathException("Unexpected '}'")
            }
            if (stopAtCellEnd && (c == '&' || src.startsWith("\\\\", pos) || src.startsWith("\\end", pos))) {
                break
            }
            if (stopAtRight && isControlWordAt(pos, "right")) {
                break
            }
            items += parseAtomWithScripts(styleOverride)
        }
        return collapseRow(items)
    }

    private fun parseAtomWithScripts(styleOverride: MathTextStyle?): MathNode {
        val base = parseAtom(styleOverride)
        var sub: MathNode? = null
        var sup: MathNode? = null
        while (true) {
            skipWhitespaceAndComments()
            if (pos >= src.length) break
            when (src[pos]) {
                '_' -> {
                    if (sub != null) throw UnsupportedMathException("Double subscript")
                    pos++
                    sub = withDepth { parseScriptArgument(styleOverride) }
                }
                '^' -> {
                    if (sup != null) throw UnsupportedMathException("Double superscript")
                    pos++
                    sup = withDepth { parseScriptArgument(styleOverride) }
                }
                '\'' -> {
                    var count = 0
                    while (pos < src.length && src[pos] == '\'') {
                        count++
                        pos++
                    }
                    val primes = "\u2032".repeat(count)
                    countNode()
                    val primeNode = MathNode.Run(primes, MathTextStyle.UPRIGHT)
                    sup = if (sup == null) primeNode else {
                        countNode()
                        MathNode.Row(listOf(sup, primeNode))
                    }
                }
                else -> break
            }
        }
        if (sub == null && sup == null) return base
        val stackLimits = base is MathNode.Run && base.isBigOperator
        countNode()
        return MathNode.Script(base = base, subscript = sub, superscript = sup, stackLimits = stackLimits)
    }

    private fun parseScriptArgument(styleOverride: MathTextStyle?): MathNode {
        skipWhitespaceAndComments()
        if (pos >= src.length) throw UnsupportedMathException("Missing script argument")
        return if (src[pos] == '{') {
            pos++
            parseSequence(stopAtBrace = true, styleOverride = styleOverride)
        } else {
            parseAtom(styleOverride)
        }
    }

    private fun parseRequiredGroup(styleOverride: MathTextStyle?): MathNode {
        skipWhitespaceAndComments()
        if (pos >= src.length) throw UnsupportedMathException("Missing required argument")
        return withDepth {
            if (src[pos] == '{') {
                pos++
                parseSequence(stopAtBrace = true, styleOverride = styleOverride)
            } else {
                parseAtom(styleOverride)
            }
        }
    }

    private fun parseAtom(styleOverride: MathTextStyle?): MathNode {
        skipWhitespaceAndComments()
        if (pos >= src.length) throw UnsupportedMathException("Unexpected end of math expression")
        val c = src[pos]
        if (c == '{') {
            pos++
            return withDepth { parseSequence(stopAtBrace = true, styleOverride = styleOverride) }
        }
        if (c == '\\') {
            return parseCommand(styleOverride)
        }
        if (c == '_' || c == '^') {
            throw UnsupportedMathException("Script '$c' without base")
        }
        return parsePlainToken(styleOverride)
    }

    private fun parsePlainToken(styleOverride: MathTextStyle?): MathNode {
        val c = src[pos]
        pos++
        countNode()
        return when {
            c in '0'..'9' -> {
                val sb = StringBuilder().append(c)
                while (pos < src.length && (src[pos] in '0'..'9' || (src[pos] == '.' && pos + 1 < src.length && src[pos + 1] in '0'..'9'))) {
                    sb.append(src[pos])
                    pos++
                }
                val style = when (styleOverride) {
                    MathTextStyle.BOLD_UPRIGHT, MathTextStyle.BOLD_ITALIC -> MathTextStyle.BOLD_UPRIGHT
                    MathTextStyle.SANS -> MathTextStyle.SANS
                    MathTextStyle.MONO -> MathTextStyle.MONO
                    else -> MathTextStyle.UPRIGHT
                }
                MathNode.Run(sb.toString(), style)
            }
            c in 'a'..'z' || c in 'A'..'Z' -> {
                val style = styleOverride ?: MathTextStyle.ITALIC
                MathNode.Run(c.toString(), style)
            }
            c == '-' -> MathNode.Run("\u2212", uprightOrBold(styleOverride), isOperator = true)
            c == '+' || c == '=' || c == '<' || c == '>' ->
                MathNode.Run(c.toString(), uprightOrBold(styleOverride), isOperator = true)
            c == '*' -> MathNode.Run("\u2217", uprightOrBold(styleOverride), isOperator = true)
            c == '/' || c == '|' || c == '(' || c == ')' || c == '[' || c == ']' ||
                c == ',' || c == ';' || c == ':' || c == '.' || c == '!' || c == '?' ->
                MathNode.Run(c.toString(), uprightOrBold(styleOverride))
            else -> throw UnsupportedMathException("Unsupported character '$c'")
        }
    }

    private fun parseCommand(styleOverride: MathTextStyle?): MathNode {
        pos++ // consume '\'
        if (pos >= src.length) throw UnsupportedMathException("Trailing backslash")
        val next = src[pos]
        // Single non-letter control symbol
        if (!next.isLetter()) {
            pos++
            countNode()
            return when (next) {
                ',' -> MathNode.Space(0.17f)
                ':' -> MathNode.Space(0.22f)
                ';' -> MathNode.Space(0.28f)
                '!' -> MathNode.Space(-0.12f)
                ' ' -> MathNode.Space(0.28f)
                '{', '}', '%', '$', '_', '&', '#' -> MathNode.Run(next.toString(), uprightOrBold(styleOverride))
                '|' -> MathNode.Run("\u2016", uprightOrBold(styleOverride))
                else -> throw UnsupportedMathException("Unsupported control symbol '\\$next'")
            }
        }
        val nameStart = pos
        while (pos < src.length && src[pos].isLetter()) pos++
        // Allow trailing '*' on environment commands like \begin{align*} handled inside readBraceLiteral
        val name = src.substring(nameStart, pos)
        return handleControlWord(name, styleOverride)
    }

    private fun handleControlWord(name: String, styleOverride: MathTextStyle?): MathNode {
        when (name) {
            "frac", "dfrac", "tfrac" -> {
                val num = parseRequiredGroup(styleOverride)
                val den = parseRequiredGroup(styleOverride)
                countNode()
                return MathNode.Fraction(num, den)
            }
            "sqrt" -> {
                skipWhitespaceAndComments()
                var index: MathNode? = null
                if (pos < src.length && src[pos] == '[') {
                    pos++
                    index = withDepth { parseBracketGroup(styleOverride) }
                }
                val body = parseRequiredGroup(styleOverride)
                countNode()
                return MathNode.Root(body = body, index = index)
            }
            "text", "textrm" -> {
                val text = readTextBraceGroup()
                countNode()
                val style = when (styleOverride) {
                    MathTextStyle.BOLD_UPRIGHT, MathTextStyle.BOLD_ITALIC -> MathTextStyle.BOLD_UPRIGHT
                    MathTextStyle.ITALIC -> MathTextStyle.ITALIC
                    MathTextStyle.SANS -> MathTextStyle.SANS
                    MathTextStyle.MONO -> MathTextStyle.MONO
                    else -> MathTextStyle.UPRIGHT
                }
                return MathNode.Run(text, style)
            }
            "textbf" -> {
                val text = readTextBraceGroup()
                countNode()
                return MathNode.Run(text, MathTextStyle.BOLD_UPRIGHT)
            }
            "textit" -> {
                val text = readTextBraceGroup()
                countNode()
                return MathNode.Run(text, MathTextStyle.ITALIC)
            }
            "mathbb" -> {
                val literal = readTextBraceGroup()
                val mapped = buildString {
                    for (ch in literal) append(MathSymbols.BLACKBOARD_BOLD[ch] ?: ch.toString())
                }
                countNode()
                return MathNode.Run(mapped, MathTextStyle.UPRIGHT)
            }
            "left" -> {
                val leftDelim = parseDelimiter()
                val body = withDepth { parseSequence(stopAtRight = true, styleOverride = styleOverride) }
                if (!isControlWordAt(pos, "right")) {
                    throw UnsupportedMathException("Missing '\\right' for '\\left'")
                }
                pos += "\\right".length
                val rightDelim = parseDelimiter()
                countNode()
                return MathNode.Delimited(leftDelim, rightDelim, body)
            }
            "right" -> throw UnsupportedMathException("Unmatched '\\right'")
            "begin" -> return parseEnvironment(styleOverride)
            "end" -> throw UnsupportedMathException("Unmatched '\\end'")
            "displaystyle", "textstyle", "scriptstyle", "limits", "nolimits" -> {
                countNode()
                return MathNode.Space(0f)
            }
        }

        MathSymbols.FONT_STYLE_COMMANDS[name]?.let { return parseRequiredGroup(it) }
        MathSymbols.ACCENT_COMMANDS[name]?.let { accent ->
            val body = parseRequiredGroup(styleOverride)
            countNode()
            return MathNode.Accent(accent, body)
        }

        MathSymbols.SPACING_COMMANDS[name]?.let { em ->
            countNode()
            return MathNode.Space(em)
        }
        MathSymbols.LOWERCASE_GREEK[name]?.let { glyph ->
            countNode()
            val style = when (styleOverride) {
                MathTextStyle.BOLD_UPRIGHT, MathTextStyle.BOLD_ITALIC -> MathTextStyle.BOLD_ITALIC
                MathTextStyle.UPRIGHT -> MathTextStyle.UPRIGHT
                else -> MathTextStyle.ITALIC
            }
            return MathNode.Run(glyph, style)
        }
        MathSymbols.UPPERCASE_GREEK[name]?.let { glyph ->
            countNode()
            return MathNode.Run(glyph, uprightOrBold(styleOverride))
        }
        MathSymbols.OPERATORS_AND_RELATIONS[name]?.let { glyph ->
            countNode()
            return MathNode.Run(glyph, uprightOrBold(styleOverride), isOperator = true)
        }
        MathSymbols.BIG_OPERATORS[name]?.let { glyph ->
            countNode()
            return MathNode.Run(glyph, uprightOrBold(styleOverride), isBigOperator = true)
        }
        MathSymbols.INTEGRAL_OPERATORS[name]?.let { glyph ->
            countNode()
            return MathNode.Run(glyph, uprightOrBold(styleOverride))
        }
        if (name in MathSymbols.NAMED_FUNCTIONS) {
            countNode()
            return MathNode.Run(name, uprightOrBold(styleOverride))
        }
        MathSymbols.MISC_SYMBOLS[name]?.let { glyph ->
            countNode()
            return MathNode.Run(glyph, uprightOrBold(styleOverride))
        }
        throw UnsupportedMathException("Unsupported LaTeX command '\\$name'")
    }

    private fun parseBracketGroup(styleOverride: MathTextStyle?): MathNode {
        val items = mutableListOf<MathNode>()
        while (true) {
            skipWhitespaceAndComments()
            if (pos >= src.length) throw UnsupportedMathException("Unclosed '[' in \\sqrt")
            if (src[pos] == ']') {
                pos++
                break
            }
            items += parseAtomWithScripts(styleOverride)
        }
        if (items.isEmpty()) throw UnsupportedMathException("Empty root index")
        return collapseRow(items)
    }

    private fun readTextBraceGroup(): String {
        skipWhitespaceAndComments()
        if (pos >= src.length || src[pos] != '{') {
            throw UnsupportedMathException("Expected '{' for text argument")
        }
        pos++ // consume '{'
        val sb = StringBuilder()
        var braceDepth = 1
        while (pos < src.length && braceDepth > 0) {
            val c = src[pos]
            when {
                c == '\\' -> {
                    pos++
                    if (pos >= src.length) throw UnsupportedMathException("Trailing backslash in \\text")
                    val esc = src[pos]
                    if (esc in "{}\$%&_# ") {
                        sb.append(esc)
                        pos++
                    } else {
                        throw UnsupportedMathException("Unsupported escape '\\$esc' in \\text")
                    }
                }
                c == '{' -> {
                    braceDepth++
                    if (braceDepth > MathLimits.MAX_NESTING_DEPTH) {
                        throw UnsupportedMathException("Text brace nesting exceeds limit")
                    }
                    sb.append(c)
                    pos++
                }
                c == '}' -> {
                    braceDepth--
                    if (braceDepth > 0) sb.append(c)
                    pos++
                }
                else -> {
                    sb.append(c)
                    pos++
                }
            }
        }
        if (braceDepth != 0) throw UnsupportedMathException("Unclosed '{' in \\text")
        return sb.toString()
    }

    private fun parseDelimiter(): MathDelimiter {
        skipWhitespaceAndComments()
        if (pos >= src.length) throw UnsupportedMathException("Missing delimiter")
        return when (src[pos]) {
            '.' -> { pos++; MathDelimiter.NONE }
            '(' -> { pos++; MathDelimiter.LPAREN }
            ')' -> { pos++; MathDelimiter.RPAREN }
            '[' -> { pos++; MathDelimiter.LBRACKET }
            ']' -> { pos++; MathDelimiter.RBRACKET }
            '|' -> { pos++; MathDelimiter.PIPE }
            '\\' -> {
                pos++
                if (pos >= src.length) throw UnsupportedMathException("Trailing backslash in delimiter")
                when (src[pos]) {
                    '{' -> { pos++; MathDelimiter.LBRACE }
                    '}' -> { pos++; MathDelimiter.RBRACE }
                    '|' -> { pos++; MathDelimiter.DOUBLE_PIPE }
                    else -> {
                        val start = pos
                        while (pos < src.length && src[pos].isLetter()) pos++
                        MathSymbols.DELIMITER_COMMANDS[src.substring(start, pos)]
                            ?: throw UnsupportedMathException("Unsupported delimiter")
                    }
                }
            }
            else -> throw UnsupportedMathException("Unsupported delimiter '${src[pos]}'")
        }
    }

    private fun parseEnvironment(styleOverride: MathTextStyle?): MathNode {
        val envName = readTextBraceGroup().trim()
        val kind = MathSymbols.MATRIX_ENVIRONMENTS[envName]
            ?: throw UnsupportedMathException("Unsupported environment '$envName'")
        return withDepth {
            val rows = mutableListOf<List<MathNode>>()
            var currentRow = mutableListOf<MathNode>()
            var totalCells = 0
            while (true) {
                skipWhitespaceAndComments()
                if (pos >= src.length) {
                    throw UnsupportedMathException("Unclosed environment '$envName'")
                }
                if (isControlWordAt(pos, "end")) {
                    pos += "\\end".length
                    val closing = readTextBraceGroup().trim()
                    if (closing != envName) {
                        throw UnsupportedMathException("Mismatched \\end{$closing} for \\begin{$envName}")
                    }
                    if (currentRow.isNotEmpty()) {
                        rows += currentRow
                    }
                    break
                }
                val cell = parseSequence(stopAtCellEnd = true, styleOverride = styleOverride)
                totalCells++
                if (totalCells > MathLimits.MAX_MATRIX_CELLS) {
                    throw UnsupportedMathException("Matrix exceeds cell limit (${MathLimits.MAX_MATRIX_CELLS})")
                }
                currentRow += cell
                if (currentRow.size > MathLimits.MAX_MATRIX_COLS) {
                    throw UnsupportedMathException("Matrix exceeds column limit (${MathLimits.MAX_MATRIX_COLS})")
                }
                skipWhitespaceAndComments()
                when {
                    pos < src.length && src[pos] == '&' -> pos++
                    src.startsWith("\\\\", pos) -> {
                        pos += 2
                        consumeOptionalBracketSpacing()
                        rows += currentRow
                        if (rows.size > MathLimits.MAX_MATRIX_ROWS) {
                            throw UnsupportedMathException("Matrix exceeds row limit (${MathLimits.MAX_MATRIX_ROWS})")
                        }
                        currentRow = mutableListOf()
                    }
                    isControlWordAt(pos, "end") -> Unit // handled on next loop iteration
                    else -> throw UnsupportedMathException("Unexpected token inside environment '$envName'")
                }
            }
            if (rows.isEmpty()) throw UnsupportedMathException("Empty environment '$envName'")
            countNode()
            MathNode.Matrix(kind, rows)
        }
    }

    private fun consumeOptionalBracketSpacing() {
        skipWhitespaceAndComments()
        if (pos < src.length && src[pos] == '[') {
            val close = src.indexOf(']', pos + 1)
            if (close > pos && close - pos <= 16) {
                pos = close + 1
            }
        }
    }

    private fun skipWhitespaceAndComments() {
        while (pos < src.length) {
            val c = src[pos]
            when {
                c.isWhitespace() -> pos++
                c == '%' -> {
                    while (pos < src.length && src[pos] != '\n') pos++
                }
                else -> return
            }
        }
    }

    private fun isControlWordAt(index: Int, word: String): Boolean {
        if (index + 1 + word.length > src.length) return false
        if (src[index] != '\\') return false
        if (!src.startsWith(word, index + 1)) return false
        val after = index + 1 + word.length
        return after >= src.length || !src[after].isLetter()
    }

    private fun uprightOrBold(override: MathTextStyle?): MathTextStyle = when (override) {
        MathTextStyle.BOLD_UPRIGHT, MathTextStyle.BOLD_ITALIC -> MathTextStyle.BOLD_UPRIGHT
        MathTextStyle.SANS -> MathTextStyle.SANS
        MathTextStyle.MONO -> MathTextStyle.MONO
        else -> MathTextStyle.UPRIGHT
    }

    private fun collapseRow(items: List<MathNode>): MathNode = when (items.size) {
        0 -> {
            countNode()
            MathNode.Space(0f)
        }
        1 -> items[0]
        else -> {
            countNode()
            MathNode.Row(items)
        }
    }
}
