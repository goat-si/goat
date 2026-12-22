package si.goat.mobile.features.richcontent.markdown

/**
 * Reference links (`[text][1]`, `[text][]`, `[text]` with `[1]: https://…` elsewhere in the message). The Rust parser leaves
 * both parts as text, so this turns every reference into an inline link and takes the definitions out of the text.
 */
internal fun resolveReferenceLinks(blocks: List<RichBlock>): List<RichBlock> {
    val definitions = HashMap<String, String>()
    collectDefinitions(blocks, definitions)
    return if (definitions.isEmpty()) blocks else resolveBlocks(blocks, definitions)
}

private const val MAX_DEFINITIONS = 1_000
private val DEFINITION =
    Regex("""^ {0,3}\[((?:[^\[\]\\]|\\.){1,999}+)]:[ \t]*+(<[^<>]*+>|[^\s<]\S*+)[ \t]*+(?:"[^"]*+"|'[^']*+'|\([^()]*+\))?+[ \t]*+$""")

/** The label and destination of a definition line. A word after the colon is prose (`[참고]: 내용`), so the destination has to look like one. */
private fun matchDefinition(line: String): Pair<String, String>? {
    if (!line.contains("]:")) return null
    val match = DEFINITION.matchEntire(line) ?: return null
    val label = match.groupValues[1]
    val destination = match.groupValues[2].removePrefix("<").removeSuffix(">")
    if (label.isBlank() || label.startsWith("^") || destination.none { it in "/#:." }) return null
    return normalizeLabel(label) to destination
}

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

private fun resolveBlocks(blocks: List<RichBlock>, definitions: Map<String, String>): List<RichBlock> = blocks.mapNotNull { block ->
    when (block) {
        is RichBlock.Paragraph -> {
            val shown = block.text.lineSequence().dropWhile { matchDefinition(it) != null }.joinToString("\n")
            val text = resolveText(shown, definitions)
            when {
                text.isBlank() -> null
                text == block.text -> block
                // The text is source with its escapes, so reading it here is its first and only parse.
                else -> block.copy(text = text, inline = null)
            }
        }
        is RichBlock.Heading -> {
            val text = resolveText(block.text, definitions)
            if (text == block.text) block else block.copy(text = text, inline = null)
        }
        is RichBlock.Table -> {
            val rows = (listOf(block.header) + block.rows).map { row -> row.map { resolveText(it, definitions) } }
            block.copy(
                header = rows.first(),
                rows = rows.drop(1),
                inlineRows = block.inlineRows.mapIndexed { row, cells ->
                    val before = if (row == 0) block.header else block.rows.getOrNull(row - 1).orEmpty()
                    cells.mapIndexed { column, cell -> cell.takeIf { before.getOrNull(column) == rows.getOrNull(row)?.getOrNull(column) } }
                },
            )
        }
        is RichBlock.ListBlock -> block.copy(items = block.items.map { it.copy(blocks = resolveBlocks(it.blocks, definitions)) })
        is RichBlock.Quote -> block.copy(children = resolveBlocks(block.children, definitions))
        is RichBlock.Details -> block.copy(children = resolveBlocks(block.children, definitions))
        else -> block
    }
}

/** [text] with its references written as inline links. Escapes, code spans and inline links stay as they are. */
private fun resolveText(text: String, definitions: Map<String, String>): String {
    if ('[' !in text) return text
    // For every opening bracket its closing one, for every escape or code span the index after it.
    val closing = IntArray(text.length) { -1 }
    val literalEnd = IntArray(text.length)
    val open = ArrayDeque<Int>()
    var index = 0
    while (index < text.length) {
        when (text[index]) {
            '\\' -> literalEnd[index] = minOf(index + 2, text.length)
            '`' -> {
                var ticks = 0
                while (index + ticks < text.length && text[index + ticks] == '`') ticks++
                val close = findClosingBackticks(text, index + ticks, ticks)
                literalEnd[index] = if (close >= 0) close + ticks else index + ticks
            }
            '[' -> open.addLast(index)
            ']' -> open.removeLastOrNull()?.let { closing[it] = index }
        }
        index = maxOf(index + 1, literalEnd[index])
    }
    return buildString(text.length) {
        var i = 0
        while (i < text.length) {
            val close = closing[i]
            val next = close + 1
            when {
                literalEnd[i] > i -> {
                    append(text, i, literalEnd[i])
                    i = literalEnd[i]
                }
                close < 0 -> append(text[i++])
                next < text.length && text[next] == '(' -> {
                    append(text, i, next)
                    i = next
                }
                else -> {
                    val label = text.substring(i + 1, close)
                    val full = next < text.length && text[next] == '[' && closing[next] > 0
                    val reference = if (full) text.substring(next + 1, closing[next]).ifBlank { label } else label
                    val destination = definitions[normalizeLabel(reference)]
                    if (destination == null) {
                        append(text[i++])
                    } else {
                        val target = if (destination.any { it == '(' || it == ')' || it.isWhitespace() }) "<$destination>" else destination
                        append('[').append(label).append("](").append(target).append(')')
                        i = if (full) closing[next] + 1 else next
                    }
                }
            }
        }
    }
}
