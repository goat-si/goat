package si.goat.mobile.features.pullrequests.activity

import si.goat.mobile.features.pullrequests.PullRequestMarkdownSource

internal sealed interface MarkdownBlock {
    data class Paragraph(val text: String) : MarkdownBlock
    data class Heading(val text: String) : MarkdownBlock
    data class Bullet(val text: String) : MarkdownBlock
    data class Quote(val text: String) : MarkdownBlock
    data class CodeBlock(val code: String) : MarkdownBlock
}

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
        val line = source.lines[i++].first
        val trimmed = line.trimStart()
        when {
            trimmed.isEmpty() -> flushParagraph()
            trimmed.startsWith("#") && trimmed.dropWhile { it == '#' }.startsWith(" ") -> {
                flushParagraph()
                blocks.add(MarkdownBlock.Heading(trimmed.dropWhile { it == '#' }.trim()))
            }
            trimmed.startsWith("- ") || trimmed.startsWith("* ") -> {
                flushParagraph()
                blocks.add(MarkdownBlock.Bullet(trimmed.substring(2).trim()))
            }
            trimmed.startsWith("> ") -> {
                flushParagraph()
                blocks.add(MarkdownBlock.Quote(trimmed.substring(2).trim()))
            }
            else -> paragraph.add(line)
        }
    }
    flushParagraph()
    return blocks
}
