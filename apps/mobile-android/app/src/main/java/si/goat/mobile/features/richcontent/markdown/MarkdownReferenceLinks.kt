package si.goat.mobile.features.richcontent.markdown

import si.goat.mobile.features.richcontent.marks.isMarkBracket
import si.goat.mobile.features.richcontent.math.isRenderableInlineMath
import si.goat.mobile.features.richcontent.math.matchInlineMath

/**
 * Reference links (`[text][1]`, `[text][]`, `[text]` with `[1]: https://…` elsewhere in the message). The Rust parser leaves
 * both parts as text, so this turns every reference into an inline link and takes the used definitions out of the text.
 */
internal fun resolveReferenceLinks(blocks: List<RichBlock>): List<RichBlock> {
    val definitions = HashMap<String, String>()
    collectDefinitions(blocks, definitions)
    if (definitions.isEmpty()) return blocks
    // A definition nobody refers to stays visible, so the first pass finds the used ones.
    val used = HashSet<String>()
    ReferenceResolver(definitions, used, hidden = emptySet()).resolve(blocks)
    return if (used.isEmpty()) blocks else ReferenceResolver(definitions, HashSet(), hidden = used).resolve(blocks)
}

private const val MAX_DEFINITIONS = 1_000

/** The longest label CommonMark allows. */
private const val MAX_LABEL = 999

/** How far a link destination is followed to its closing parenthesis. */
private const val MAX_DESTINATION = 2_048
private val DEFINITION =
    Regex("""^ {0,3}\[((?:[^\[\]\\]|\\.){1,999}+)]:[ \t]*+(<[^<>]*+>|[^\s<]\S*+)[ \t]*+(?:"[^"]*+"|'[^']*+'|\([^()]*+\))?+[ \t]*+$""")

/** The label and destination of a definition line. A word after the colon is prose (`[참고]: 내용`), so the destination has to look like an address. */
private fun matchDefinition(line: String): Pair<String, String>? {
    if (!line.contains("]:")) return null
    val match = DEFINITION.matchEntire(line) ?: return null
    val label = match.groupValues[1]
    val destination = match.groupValues[2].removePrefix("<").removeSuffix(">")
    if (label.isBlank() || label.startsWith("^") || !looksLikeAddress(destination)) return null
    return normalizeLabel(label) to destination
}

private fun looksLikeAddress(destination: String): Boolean = '/' in destination || destination.startsWith('#') ||
    destination.startsWith("mailto:", ignoreCase = true) || destination.startsWith("www.", ignoreCase = true)

private fun normalizeLabel(label: String): String = label.trim().split(' ', '\t', '\n').filter { it.isNotEmpty() }.joinToString(" ").lowercase()

private fun collectDefinitions(blocks: List<RichBlock>, into: MutableMap<String, String>) {
    for (block in blocks) {
        when (block) {
            is RichBlock.Paragraph -> if (block.text.contains("]:")) {
                for (line in block.text.lineSequence()) {
                    val (label, destination) = matchDefinition(line) ?: break
                    if (into.size < MAX_DEFINITIONS) into.putIfAbsent(label, destination)
                }
            }
            is RichBlock.ListBlock -> block.items.forEach { collectDefinitions(it.blocks, into) }
            is RichBlock.Quote -> collectDefinitions(block.children, into)
            is RichBlock.Details -> collectDefinitions(block.children, into)
            else -> Unit
        }
    }
}

private class ReferenceResolver(
    private val definitions: Map<String, String>,
    private val used: MutableSet<String>,
    private val hidden: Set<String>,
) {
    fun resolve(blocks: List<RichBlock>): List<RichBlock> = blocks.mapNotNull { block ->
        when (block) {
            is RichBlock.Paragraph -> {
                val text = resolveParagraph(block.text)
                when {
                    text.isBlank() && block.text.isNotBlank() -> null
                    text == block.text -> block
                    // The text is source with its escapes, so reading it when it is drawn is its first and only parse.
                    else -> block.copy(text = text, inline = null)
                }
            }
            is RichBlock.Heading -> {
                val text = resolveText(block.text)
                if (text == block.text) block else block.copy(text = text, inline = null)
            }
            is RichBlock.Table -> resolveTable(block)
            is RichBlock.ListBlock -> block.copy(items = block.items.map { it.copy(blocks = resolve(it.blocks)) })
            is RichBlock.Quote -> block.copy(children = resolve(block.children))
            is RichBlock.Details -> block.copy(children = resolve(block.children))
            else -> block
        }
    }

    private fun resolveParagraph(text: String): String {
        val lines = text.split('\n')
        val leading = lines.map(::matchDefinition).takeWhile { it != null }
        if (leading.isEmpty()) return resolveText(text)
        val shown = lines.take(leading.size).filterIndexed { index, _ -> leading[index]?.first !in hidden }
        val rest = lines.drop(leading.size)
        return (shown + if (rest.isEmpty()) rest else listOf(resolveText(rest.joinToString("\n")))).joinToString("\n")
    }

    private fun resolveTable(table: RichBlock.Table): RichBlock.Table {
        val before = listOf(table.header) + table.rows
        val after = before.map { row -> row.map(::resolveText) }
        if (after == before) return table
        return table.copy(
            header = after.first(),
            rows = after.drop(1),
            inlineRows = table.inlineRows.mapIndexed { row, cells ->
                cells.mapIndexed { column, cell ->
                    cell.takeIf { before.getOrNull(row)?.getOrNull(column) == after.getOrNull(row)?.getOrNull(column) }
                }
            },
        )
    }

    /** [text] with its references written as inline links. Escapes, code, formulas and inline links stay as they are. */
    private fun resolveText(text: String): String {
        if ('[' !in text) return text
        val brackets = scanBrackets(text)
        return buildString(text.length) {
            var i = 0
            while (i < text.length) {
                val close = brackets.closing[i]
                val next = close + 1
                when {
                    brackets.literalEnd[i] > i -> {
                        append(text, i, brackets.literalEnd[i])
                        i = brackets.literalEnd[i]
                    }
                    close < 0 || isMarkBracket(text, i) -> append(text[i++])
                    next < text.length && text[next] == '(' -> {
                        val end = destinationEnd(text, next)
                        append(text, i, end)
                        i = end
                    }
                    else -> {
                        val full = next < text.length && text[next] == '[' && brackets.closing[next] > next + 1
                        val collapsed = next < text.length && text[next] == '[' && brackets.closing[next] == next + 1
                        val destination = if (full) brackets.lookup(text, next) else brackets.lookup(text, i)
                        if (destination == null) {
                            append(text[i++])
                        } else {
                            append(text, i, next).append('(').append(asInlineDestination(destination)).append(')')
                            i = if (full || collapsed) brackets.closing[next] + 1 else next
                        }
                    }
                }
            }
        }
    }

    /** The destination of the label that opens at [open]. A label holds no brackets, so each one is read once. */
    private fun Brackets.lookup(text: String, open: Int): String? {
        if (nested[open] || closing[open] - open - 1 > MAX_LABEL) return null
        val label = normalizeLabel(text.substring(open + 1, closing[open]))
        return definitions[label]?.also { used += label }
    }
}

private fun asInlineDestination(destination: String): String =
    if (destination.any { it == '(' || it == ')' || it.isWhitespace() }) "<$destination>" else destination

/** The index after the parenthesis that closes the one at [open], or the index after [open] when it is not a destination. */
private fun destinationEnd(text: String, open: Int): Int {
    var depth = 0
    for (index in open until minOf(text.length, open + MAX_DESTINATION)) {
        when (text[index]) {
            '\n' -> return open + 1
            '(' -> depth++
            ')' -> if (--depth == 0) return index + 1
        }
    }
    return open + 1
}

/** For every opening bracket its closing one (or -1) and whether it holds brackets; for every literal the index after it. */
private class Brackets(size: Int) {
    val closing = IntArray(size) { -1 }
    val nested = BooleanArray(size)
    val literalEnd = IntArray(size)
}

private fun scanBrackets(text: String): Brackets = Brackets(text.length).apply {
    val open = ArrayDeque<Int>()
    val unclosed = HashSet<String>()
    var index = 0
    while (index < text.length) {
        when (text[index]) {
            '\\' -> literalEnd[index] = texDelimiterEnd(text, index, unclosed) ?: minOf(index + 2, text.length)
            '$' -> matchInlineMath(text, index)?.let { if (isRenderableInlineMath(it.tex)) literalEnd[index] = it.end }
            '`' -> {
                var ticks = 0
                while (index + ticks < text.length && text[index + ticks] == '`') ticks++
                val close = findClosingBackticks(text, index + ticks, ticks)
                literalEnd[index] = if (close >= 0) close + ticks else index + ticks
            }
            '[' -> open.addLast(index)
            ']' -> open.removeLastOrNull()?.let {
                closing[it] = index
                open.lastOrNull()?.let { outer -> nested[outer] = true }
            }
        }
        index = maxOf(index + 1, literalEnd[index])
    }
}

/** The end of a `\\(…\\)` or `\\[…\\]` formula that starts at [start]. [unclosed] remembers a missing closer, so it is searched for once. */
private fun texDelimiterEnd(text: String, start: Int, unclosed: MutableSet<String>): Int? {
    val closer = when (text.getOrNull(start + 1)) {
        '(' -> "\\)"
        '[' -> "\\]"
        else -> return null
    }
    if (closer in unclosed) return null
    val end = text.indexOf(closer, start + 2)
    if (end < 0) unclosed += closer
    return if (end < 0) null else end + 2
}
