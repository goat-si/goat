package si.goat.mobile.features.notes

data class NoteCheckboxSlot(
    val offset: Int,
    val lineStart: Int,
    val lineEnd: Int,
    val checked: Boolean,
    val label: String,
)

enum class NoteFormatCommand {
    BOLD,
    ITALIC,
    HEADING,
    BULLET,
    TASK,
}

data class NoteTextEdit(
    val text: String,
    val cursor: Int,
)

private val FENCE_REGEX = Regex("^\\s{0,3}(`{3,}|~{3,})")
private val TASK_LINE_REGEX = Regex("^(\\s*(?:[-+*]|\\d{1,9}[.)])\\s+)\\[([ xX])\\](?:[ \\t]+(.*)|\\s*)$")

/**
 * Parses GFM task-list checkboxes outside fenced code blocks, capturing exact byte/char offsets
 * of the ` ` / `x` / `X` character for safe toggling (`note-markdown.ts`).
 */
fun parseNoteCheckboxes(markdown: String): List<NoteCheckboxSlot> {
    val slots = mutableListOf<NoteCheckboxSlot>()
    var inFence: String? = null
    var offset = 0
    val length = markdown.length
    while (offset <= length) {
        val nextNewline = markdown.indexOf('\n', offset)
        val lineEnd = if (nextNewline == -1) length else nextNewline
        val rawLine = markdown.substring(offset, lineEnd)
        val line = rawLine.removeSuffix("\r")

        val fenceMatch = FENCE_REGEX.find(line)
        if (fenceMatch != null) {
            val marker = fenceMatch.groupValues[1]
            if (inFence == null) {
                inFence = marker
            } else if (marker[0] == inFence[0] && marker.length >= inFence.length) {
                inFence = null
            }
        } else if (inFence == null) {
            val match = TASK_LINE_REGEX.matchEntire(line)
            if (match != null) {
                val prefix = match.groupValues[1]
                val mark = match.groupValues[2]
                val label = match.groupValues[3].trim()
                val markOffset = offset + prefix.length + 1 // character inside `[ ]`
                slots.add(
                    NoteCheckboxSlot(
                        offset = markOffset,
                        lineStart = offset,
                        lineEnd = lineEnd,
                        checked = mark.equals("x", ignoreCase = true),
                        label = label,
                    ),
                )
            }
        }

        if (nextNewline == -1) break
        offset = nextNewline + 1
    }
    return slots
}

/** Exact port of `packages/goat2-client/src/shared/noteMarkdown.ts` `toggleNoteCheckbox`. */
fun toggleNoteCheckbox(
    markdown: String,
    offset: Int,
    parsed: List<NoteCheckboxSlot>,
): String {
    val slot = parsed.find { it.offset == offset } ?: return markdown
    if (offset <= 0 || offset + 1 >= markdown.length) return markdown
    if (markdown[offset - 1] != '[' || markdown[offset + 1] != ']') return markdown
    val current = markdown[offset]
    if (current != ' ' && current != 'x' && current != 'X') return markdown
    val replacement = if (slot.checked) ' ' else 'x'
    return markdown.substring(0, offset) + replacement + markdown.substring(offset + 1)
}

/** Applies one RN `NoteEditorToolbar` formatting command to markdown source + selection. */
fun applyNoteFormatCommand(
    text: String,
    selectionStart: Int,
    selectionEnd: Int,
    command: NoteFormatCommand,
): NoteTextEdit {
    val start = selectionStart.coerceIn(0, text.length)
    val end = selectionEnd.coerceIn(start, text.length)
    return when (command) {
        NoteFormatCommand.BOLD -> wrapSelection(text, start, end, "**", "**")
        NoteFormatCommand.ITALIC -> wrapSelection(text, start, end, "*", "*")
        NoteFormatCommand.HEADING -> prefixLine(text, start, "# ")
        NoteFormatCommand.BULLET -> prefixLine(text, start, "- ")
        NoteFormatCommand.TASK -> prefixLine(text, start, "- [ ] ")
    }
}

private fun wrapSelection(
    text: String,
    start: Int,
    end: Int,
    prefix: String,
    suffix: String,
): NoteTextEdit {
    val selected = text.substring(start, end)
    val updated = text.substring(0, start) + prefix + selected + suffix + text.substring(end)
    val cursor = if (selected.isEmpty()) start + prefix.length else end + prefix.length + suffix.length
    return NoteTextEdit(updated, cursor)
}

private fun prefixLine(text: String, cursor: Int, prefix: String): NoteTextEdit {
    val lineStart = text.lastIndexOf('\n', (cursor - 1).coerceAtLeast(0)).let { if (it == -1 || cursor == 0) 0 else it + 1 }
    val updated = text.substring(0, lineStart) + prefix + text.substring(lineStart)
    return NoteTextEdit(updated, cursor + prefix.length)
}

/** Bounded undo/redo stack backing RN `NoteEditorToolbar` Undo and Redo controls. */
class NoteUndoHistory(
    initialText: String,
    private val maxEntries: Int = 100,
) {
    private val entries = mutableListOf(initialText)
    private var index = 0

    val canUndo: Boolean get() = index > 0
    val canRedo: Boolean get() = index < entries.lastIndex

    fun reset(text: String) {
        entries.clear()
        entries.add(text)
        index = 0
    }

    fun record(text: String) {
        if (entries[index] == text) return
        while (entries.lastIndex > index) {
            entries.removeAt(entries.lastIndex)
        }
        entries.add(text)
        if (entries.size > maxEntries) {
            entries.removeAt(0)
        }
        index = entries.lastIndex
    }

    fun undo(): String? {
        if (!canUndo) return null
        index -= 1
        return entries[index]
    }

    fun redo(): String? {
        if (!canRedo) return null
        index += 1
        return entries[index]
    }
}

/** Parsed block representation used by the native Compose markdown reader. */
sealed interface NoteMarkdownBlock {
    data class Heading(val level: Int, val text: String) : NoteMarkdownBlock
    data class TaskItem(val slot: NoteCheckboxSlot) : NoteMarkdownBlock
    data class BulletItem(val text: String) : NoteMarkdownBlock
    data class Quote(val text: String) : NoteMarkdownBlock
    data class CodeBlock(val language: String, val code: String) : NoteMarkdownBlock
    data class MediaLink(val label: String, val href: String) : NoteMarkdownBlock
    data class Table(val headers: List<String>, val rows: List<List<String>>) : NoteMarkdownBlock
    data class Paragraph(val text: String) : NoteMarkdownBlock
    data object HorizontalRule : NoteMarkdownBlock
}

private val HEADING_BLOCK_REGEX = Regex("^(#{1,6})\\s+(.+)$")
private val BULLET_BLOCK_REGEX = Regex("^\\s*(?:[-+*]|\\d{1,9}[.)])\\s+(.+)$")
private val IMAGE_BLOCK_REGEX = Regex("^!\\[([^\\]]*)\\]\\(([^)]+)\\)$")
private val HR_BLOCK_REGEX = Regex("^\\s*(?:---+|\\*\\*\\*+|___+)\\s*$")
private val NOTE_TABLE_SEP_REGEX = Regex("^\\s*\\|?(\\s*:?-{3,}:?\\s*\\|)+\\s*:?-{3,}:?\\s*\\|?\\s*$")

private fun parseNoteTableRow(line: String): List<String> =
    line.trim().removePrefix("|").removeSuffix("|").split("|").map { it.trim() }

/** Parses markdown into lightweight reader blocks while preserving exact checkbox offsets. */
fun parseNoteMarkdownBlocks(markdown: String): List<NoteMarkdownBlock> {
    if (markdown.isBlank()) return emptyList()
    val checkboxByLineStart = parseNoteCheckboxes(markdown).associateBy { it.lineStart }
    val lineEntries = mutableListOf<Pair<String, Int>>()
    run {
        var pos = 0
        val len = markdown.length
        while (pos <= len) {
            val nextNl = markdown.indexOf('\n', pos)
            val end = if (nextNl == -1) len else nextNl
            lineEntries.add(markdown.substring(pos, end).removeSuffix("\r") to pos)
            if (nextNl == -1) break
            pos = nextNl + 1
        }
    }
    val blocks = mutableListOf<NoteMarkdownBlock>()
    val paragraphBuffer = mutableListOf<String>()

    fun flushParagraph() {
        if (paragraphBuffer.isNotEmpty()) {
            blocks.add(NoteMarkdownBlock.Paragraph(paragraphBuffer.joinToString("\n")))
            paragraphBuffer.clear()
        }
    }

    var inFence: String? = null
    var fenceLang = ""
    val codeLines = mutableListOf<String>()
    var idx = 0
    while (idx < lineEntries.size) {
        val (line, offset) = lineEntries[idx]

        val fenceMatch = FENCE_REGEX.find(line)
        if (fenceMatch != null) {
            val marker = fenceMatch.groupValues[1]
            if (inFence == null) {
                flushParagraph()
                inFence = marker
                fenceLang = line.substring(fenceMatch.range.last + 1).trim()
                codeLines.clear()
            } else if (marker[0] == inFence[0] && marker.length >= inFence.length) {
                blocks.add(NoteMarkdownBlock.CodeBlock(fenceLang, codeLines.joinToString("\n")))
                codeLines.clear()
                inFence = null
                fenceLang = ""
            } else {
                codeLines.add(line)
            }
            idx++
            continue
        }
        if (inFence != null) {
            codeLines.add(line)
            idx++
            continue
        }

        val checkbox = checkboxByLineStart[offset]
        val trimmed = line.trim()
        when {
            trimmed.isEmpty() -> {
                flushParagraph()
                idx++
            }
            checkbox != null -> {
                flushParagraph()
                blocks.add(NoteMarkdownBlock.TaskItem(checkbox))
                idx++
            }
            HR_BLOCK_REGEX.matches(line) -> {
                flushParagraph()
                blocks.add(NoteMarkdownBlock.HorizontalRule)
                idx++
            }
            HEADING_BLOCK_REGEX.matches(trimmed) -> {
                flushParagraph()
                val m = HEADING_BLOCK_REGEX.matchEntire(trimmed)!!
                blocks.add(NoteMarkdownBlock.Heading(m.groupValues[1].length, m.groupValues[2].trim()))
                idx++
            }
            trimmed.startsWith(">") -> {
                flushParagraph()
                blocks.add(NoteMarkdownBlock.Quote(trimmed.removePrefix(">").trim()))
                idx++
            }
            IMAGE_BLOCK_REGEX.matches(trimmed) -> {
                val m = IMAGE_BLOCK_REGEX.matchEntire(trimmed)!!
                val mediaLabel = playableMediaLabel(m.groupValues[2], m.groupValues[1])
                if (mediaLabel != null) {
                    flushParagraph()
                    blocks.add(NoteMarkdownBlock.MediaLink(mediaLabel, m.groupValues[2]))
                } else {
                    paragraphBuffer.add(line)
                }
                idx++
            }
            line.contains("|") && idx + 1 < lineEntries.size && NOTE_TABLE_SEP_REGEX.matches(lineEntries[idx + 1].first) -> {
                flushParagraph()
                val headers = parseNoteTableRow(line)
                idx += 2
                val rows = mutableListOf<List<String>>()
                while (idx < lineEntries.size) {
                    val rowLine = lineEntries[idx].first
                    if (rowLine.isBlank() || !rowLine.contains("|") || FENCE_REGEX.find(rowLine) != null) break
                    rows.add(parseNoteTableRow(rowLine))
                    idx++
                }
                blocks.add(NoteMarkdownBlock.Table(headers, rows))
            }
            BULLET_BLOCK_REGEX.matches(line) -> {
                flushParagraph()
                val m = BULLET_BLOCK_REGEX.matchEntire(line)!!
                blocks.add(NoteMarkdownBlock.BulletItem(m.groupValues[1].trim()))
                idx++
            }
            else -> {
                paragraphBuffer.add(line)
                idx++
            }
        }
    }
    if (inFence != null && codeLines.isNotEmpty()) {
        blocks.add(NoteMarkdownBlock.CodeBlock(fenceLang, codeLines.joinToString("\n")))
    }
    flushParagraph()
    return blocks
}
