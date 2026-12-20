package si.goat.mobile.features.pullrequests.activity

import si.goat.mobile.features.pullrequests.PullRequestMarkdownSource

internal sealed interface MarkdownBlock {
    data class Paragraph(val text: String) : MarkdownBlock
    data class Heading(val text: String) : MarkdownBlock
    data class Bullet(val text: String) : MarkdownBlock
    data class OrderedItem(val number: String, val text: String) : MarkdownBlock
    data class Quote(val text: String) : MarkdownBlock
    data class CodeBlock(val code: String) : MarkdownBlock
    data class Table(val headers: List<String>, val rows: List<List<String>>) : MarkdownBlock
    data object HorizontalRule : MarkdownBlock
}

private val COMMENT_ORDERED_REGEX = Regex("""^\s*(\d+\.)\s+(.+)$""")
private val COMMENT_HR_REGEX = Regex("""^\s*(?:[-*_]\s*){3,}$""")
private val COMMENT_TABLE_SEP_REGEX = Regex("""^\s*\|?(\s*:?-{3,}:?\s*\|)+\s*:?-{3,}:?\s*\|?\s*$""")

private fun parseCommentTableRow(line: String): List<String> =
    line.trim().removePrefix("|").removeSuffix("|").split("|").map { it.trim() }

internal fun parseMarkdownBlocks(markdown: String): List<MarkdownBlock> {
    val source = PullRequestMarkdownSource(markdown)
    val blocks = mutableListOf<MarkdownBlock>()
    val paragraph = mutableListOf<String>()

    fun flushParagraph() {
        if (paragraph.isNotEmpty()) {
            blocks.add(MarkdownBlock.Paragraph(paragraph.joinToString("\n")))
            paragraph.clear()
        }
    }

    var i = 0
    while (i < source.lines.size) {
        val fence = source.fencedCodeAt(i)
        if (fence != null) {
            flushParagraph()
            blocks.add(MarkdownBlock.CodeBlock(fence.code))
            i = fence.nextLine
            continue
        }
        val line = source.lines[i].first
        val trimmed = line.trimStart()
        when {
            trimmed.isEmpty() -> {
                flushParagraph()
                i++
            }
            COMMENT_HR_REGEX.matches(line) -> {
                flushParagraph()
                blocks.add(MarkdownBlock.HorizontalRule)
                i++
            }
            trimmed.startsWith("#") && trimmed.dropWhile { it == '#' }.startsWith(" ") -> {
                flushParagraph()
                blocks.add(MarkdownBlock.Heading(trimmed.dropWhile { it == '#' }.trim()))
                i++
            }
            line.contains("|") && i + 1 < source.lines.size && COMMENT_TABLE_SEP_REGEX.matches(source.lines[i + 1].first) -> {
                flushParagraph()
                val headers = parseCommentTableRow(line)
                i += 2
                val rows = mutableListOf<List<String>>()
                while (i < source.lines.size) {
                    val rowLine = source.lines[i].first
                    if (rowLine.isBlank() || !rowLine.contains("|") || source.startsFence(i)) break
                    rows.add(parseCommentTableRow(rowLine))
                    i++
                }
                blocks.add(MarkdownBlock.Table(headers, rows))
            }
            trimmed.startsWith("- ") || trimmed.startsWith("* ") -> {
                flushParagraph()
                blocks.add(MarkdownBlock.Bullet(trimmed.substring(2).trim()))
                i++
            }
            COMMENT_ORDERED_REGEX.matches(line) -> {
                flushParagraph()
                val m = COMMENT_ORDERED_REGEX.matchEntire(line)!!
                blocks.add(MarkdownBlock.OrderedItem(m.groupValues[1], m.groupValues[2].trim()))
                i++
            }
            trimmed.startsWith("> ") || trimmed == ">" -> {
                flushParagraph()
                blocks.add(MarkdownBlock.Quote(trimmed.removePrefix(">").trim()))
                i++
            }
            else -> {
                paragraph.add(line)
                i++
            }
        }
    }
    flushParagraph()
    return blocks
}
