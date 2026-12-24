package si.goat.mobile.features.richcontent.markdown

import androidx.compose.runtime.Immutable

private val ALERT_MARKER = Regex("""^\[!([A-Za-z]+)][ \t]*$""")

/** GitHub alert of a quote (`[!NOTE]` and its siblings). GitHub shows these titles in English in every language. */
enum class MarkdownAlertKind(val title: String) {
    NOTE("Note"),
    TIP("Tip"),
    IMPORTANT("Important"),
    WARNING("Warning"),
    CAUTION("Caution"),
    ;

    companion object {
        fun fromName(name: String?): MarkdownAlertKind? = entries.firstOrNull { it.name.equals(name?.trim(), ignoreCase = true) }

        /** The alert a quote's first line opens, or null for a line of ordinary text. */
        fun fromMarkerLine(line: String): MarkdownAlertKind? = ALERT_MARKER.matchEntire(line.trim())?.let { fromName(it.groupValues[1]) }
    }
}

/** One list item: its own blocks (text, nested lists, code, tables) and, for a task item, whether it is done. */
@Immutable
data class RichListItem(val blocks: List<RichBlock>, val checked: Boolean? = null) {
    /** The item as Markdown without its own marker, for a surface that draws an item as one string. */
    fun toMarkdown(): String {
        val task = when (checked) {
            true -> "[x] "
            false -> "[ ] "
            null -> ""
        }
        return task + richBlocksToMarkdown(blocks)
    }
}

/** Markdown source of [blocks]. Nested content is indented under its marker. */
internal fun richBlocksToMarkdown(blocks: List<RichBlock>): String = blocks.joinToString("\n", transform = ::richBlockToMarkdown).trim()

private fun richBlockToMarkdown(block: RichBlock): String = when (block) {
    is RichBlock.Heading -> "#".repeat(block.level) + " " + block.text
    is RichBlock.Paragraph -> block.text
    is RichBlock.ListBlock -> block.items.mapIndexed { index, item ->
        val marker = if (block.ordered) "${block.start + index}. " else "- "
        marker + item.toMarkdown().replace("\n", "\n" + " ".repeat(marker.length))
    }.joinToString("\n")
    is RichBlock.Quote -> {
        val marker = block.alert?.let { "[!${it.name}]\n" }.orEmpty()
        "> " + (marker + block.text).replace("\n", "\n> ")
    }
    is RichBlock.Rule -> "---"
    is RichBlock.Table -> tableToMarkdown(block)
    is RichBlock.MathDisplay -> block.rawSource.ifBlank { "$$\n${block.tex}\n$$" }
    is RichBlock.Details -> "<details>\n<summary>${block.summary}</summary>\n\n${block.body.trim()}\n</details>"
    is RichBlock.ArtifactTemplate -> ""
    is RichBlock.Fence -> {
        val fence = codeFenceFor(block.code)
        "$fence${block.info}\n${block.code}\n$fence"
    }
}

/** A fence longer than any run of backticks inside [code]. */
private fun codeFenceFor(code: String): String {
    var longest = 0
    var run = 0
    for (char in code) {
        run = if (char == '`') run + 1 else 0
        if (run > longest) longest = run
    }
    return "`".repeat(maxOf(3, longest + 1))
}

/** [table] as a GFM pipe table with its column alignment. */
internal fun tableToMarkdown(table: RichBlock.Table): String {
    val columns = table.columnCount
    if (columns == 0) return ""
    fun line(cells: List<String>) = (0 until columns).joinToString(" | ", "| ", " |") { escapeTableCell(cells.getOrElse(it) { "" }) }
    val divider = (0 until columns).joinToString(" | ", "| ", " |") { column ->
        when (table.alignments.getOrElse(column) { TableColumnAlignment.START }) {
            TableColumnAlignment.START -> "---"
            TableColumnAlignment.CENTER -> ":---:"
            TableColumnAlignment.END -> "---:"
        }
    }
    return (listOf(line(table.header), divider) + table.rows.map(::line)).joinToString("\n")
}

/** A pipe that is not escaped yet would start a new cell, and a line break would end the row. */
private fun escapeTableCell(cell: String): String = buildString(cell.length) {
    var backslashes = 0
    for (char in cell) {
        when {
            char == '\r' -> Unit
            char == '\n' -> append("<br>")
            char == '|' && backslashes % 2 == 0 -> append("\\|")
            else -> append(char)
        }
        backslashes = if (char == '\\') backslashes + 1 else 0
    }
}

private val CELL_LINE_BREAK = Regex("""[ \t]*<br[ \t]*/?>[ \t]*""", RegexOption.IGNORE_CASE)

/** [table] as RFC 4180 CSV. [plainText] gives a cell's text without its Markdown. */
internal fun tableToCsv(table: RichBlock.Table, plainText: (row: Int, column: Int, source: String) -> String): String {
    val columns = table.columnCount
    return (listOf(table.header) + table.rows).mapIndexed { row, cells ->
        (0 until columns).joinToString(",") { column ->
            val source = cells.getOrElse(column) { "" }
            val text = if (source.isEmpty()) "" else plainText(row, column, source).replace(CELL_LINE_BREAK, "\n")
            if (text.any { it == ',' || it == '"' || it == '\n' || it == '\r' }) "\"" + text.replace("\"", "\"\"") + "\"" else text
        }
    }.joinToString("\r\n")
}
