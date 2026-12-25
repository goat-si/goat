package si.goat.mobile.features.richcontent.selection

import androidx.compose.ui.text.AnnotatedString

private const val SELECTION_BLOCK_TAG = "message-selection-block"

/** The place of an icon in a line. Nobody reads it. */
private const val ICON = "\uFFFC"

/** What a text is in its message. Compose sorts the texts of a selection by where they stand and joins them without anything between. */
internal sealed interface SelectionBlock {
    data object Paragraph : SelectionBlock

    /** The first text of a list item. [marker] is its bullet, number or box with a space, which is drawn beside it and not selected. */
    data class ListItem(val marker: String) : SelectionBlock

    /** A cell of the table that starts at [table] in the source. */
    data class Cell(val table: Int, val row: Int, val column: Int) : SelectionBlock
}

/** This text, which [selectedWords] can then tell from its neighbours. */
internal fun AnnotatedString.asSelectionBlock(block: SelectionBlock = SelectionBlock.Paragraph): AnnotatedString {
    if (isEmpty()) return this
    val item = when (block) {
        SelectionBlock.Paragraph -> ""
        is SelectionBlock.ListItem -> "l|$length|${block.marker}"
        is SelectionBlock.Cell -> "c|${block.table}|${block.row}|${block.column}"
    }
    return AnnotatedString.Builder(this).apply { addStringAnnotation(SELECTION_BLOCK_TAG, item, 0, length) }.toAnnotatedString()
}

private class SelectedText(val words: String, val block: SelectionBlock, val isWhole: Boolean = true)

/** The words of a selection as they are read: paragraphs, list items and table rows on lines of their own. */
internal fun selectedWords(selected: AnnotatedString): String {
    val texts = ArrayList<SelectedText>()
    fun add(start: Int, end: Int, item: String) {
        val words = selected.text.substring(start, end).replace(ICON, "")
        if (words.isEmpty()) return
        val parts = item.split('|', limit = 3)
        texts += when (parts[0]) {
            "l" -> SelectedText(words, SelectionBlock.ListItem(parts[2]), isWhole = parts[1].toInt() == end - start)
            "c" -> parts[2].split('|').let { (row, column) -> SelectedText(words, SelectionBlock.Cell(parts[1].toInt(), row.toInt(), column.toInt())) }
            else -> SelectedText(words, SelectionBlock.Paragraph)
        }
    }
    var end = 0
    for (range in selected.getStringAnnotations(SELECTION_BLOCK_TAG, 0, selected.length).sortedBy { it.start }) {
        // Between the marked texts stands one that is not Markdown, such as the title of a fold.
        add(end, range.start, "")
        add(range.start, range.end, range.item)
        end = range.end
    }
    add(end, selected.length, "")

    val out = StringBuilder()
    var before: SelectionBlock? = null
    inReadingOrder(texts).forEachIndexed { index, text ->
        val block = text.block
        val last = before
        out.append(
            when {
                last == null -> ""
                block is SelectionBlock.Cell && last is SelectionBlock.Cell && last.table == block.table ->
                    if (last.row == block.row) "\t".repeat(block.column - last.column) else "\n" + "\t".repeat(block.column)
                block is SelectionBlock.ListItem && last is SelectionBlock.ListItem -> "\n"
                else -> "\n\n"
            },
        )
        // A few words from the middle of an item are not the item.
        if (block is SelectionBlock.ListItem && (index > 0 || text.isWhole)) out.append(block.marker)
        out.append(text.words)
        before = block
    }
    return out.toString()
}

/** Cells of one row are centred, so where they stand does not say their order. */
private fun inReadingOrder(texts: List<SelectedText>): List<SelectedText> {
    if (texts.none { it.block is SelectionBlock.Cell }) return texts
    val ordered = ArrayList<SelectedText>(texts.size)
    var at = 0
    while (at < texts.size) {
        val table = (texts[at].block as? SelectionBlock.Cell)?.table
        var next = at + 1
        while (table != null && next < texts.size && (texts[next].block as? SelectionBlock.Cell)?.table == table) next++
        ordered += texts.subList(at, next).let { run ->
            if (table == null) run else run.sortedWith(compareBy({ (it.block as SelectionBlock.Cell).row }, { (it.block as SelectionBlock.Cell).column }))
        }
        at = next
    }
    return ordered
}
