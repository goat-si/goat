package si.goat.mobile.features.richcontent.selection

import androidx.compose.ui.text.AnnotatedString

private const val SELECTION_BLOCK_TAG = "message-selection-block"

/** The place of an icon in a line. Nobody reads it. */
private const val ICON = "\uFFFC"

/** What a text is in its message. Compose joins the texts of a selection without anything between them. */
internal enum class SelectionBlock { PARAGRAPH, LIST_MARKER, FIRST_CELL, NEXT_CELL }

/** This text, which [selectedWords] can then tell from its neighbours. */
internal fun AnnotatedString.asSelectionBlock(block: SelectionBlock = SelectionBlock.PARAGRAPH): AnnotatedString =
    if (isEmpty()) this else AnnotatedString.Builder(this).apply { addStringAnnotation(SELECTION_BLOCK_TAG, block.name, 0, length) }.toAnnotatedString()

/** The words of a selection as they are read: paragraphs, list items and table rows on lines of their own. */
internal fun selectedWords(selected: AnnotatedString): String {
    val blocks = selected.getStringAnnotations(SELECTION_BLOCK_TAG, 0, selected.length).sortedBy { it.start }
    val text = selected.text
    if (blocks.size < 2) return text.replace(ICON, "")
    val words = StringBuilder(text.substring(0, blocks.first().start))
    var before: SelectionBlock? = null
    var isInList = false
    blocks.forEachIndexed { index, range ->
        val block = SelectionBlock.valueOf(range.item)
        if (words.isNotEmpty() && before != null) {
            words.append(
                when {
                    before == SelectionBlock.LIST_MARKER -> " "
                    block == SelectionBlock.LIST_MARKER && isInList -> "\n"
                    block == SelectionBlock.NEXT_CELL -> "\t"
                    block == SelectionBlock.FIRST_CELL && before != SelectionBlock.PARAGRAPH -> "\n"
                    else -> "\n\n"
                },
            )
        }
        isInList = block == SelectionBlock.LIST_MARKER || before == SelectionBlock.LIST_MARKER
        before = block
        // What follows a block without a mark of its own stays behind it.
        words.append(text, range.start, blocks.getOrNull(index + 1)?.start ?: text.length)
    }
    return words.toString().replace(ICON, "")
}
