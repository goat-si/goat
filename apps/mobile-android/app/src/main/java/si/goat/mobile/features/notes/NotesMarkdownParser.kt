package si.goat.mobile.features.notes

/** Structured block elements produced by [NotesMarkdownParser]. */
sealed interface NotesMarkdownBlock {
    data class Heading(val level: Int, val inlines: List<NotesMarkdownInline>) : NotesMarkdownBlock
    data class Paragraph(val inlines: List<NotesMarkdownInline>) : NotesMarkdownBlock
    data class CodeBlock(val language: String?, val code: String) : NotesMarkdownBlock
    data class BulletItem(val inlines: List<NotesMarkdownInline>) : NotesMarkdownBlock
    data class OrderedItem(val number: Int, val inlines: List<NotesMarkdownInline>) : NotesMarkdownBlock
    data class TaskItem(val checked: Boolean, val inlines: List<NotesMarkdownInline>) : NotesMarkdownBlock
    data class BlockQuote(val lines: List<List<NotesMarkdownInline>>) : NotesMarkdownBlock
    data object HorizontalRule : NotesMarkdownBlock
}

/** Structured inline spans produced by [NotesMarkdownParser] (preserves single tildes literally per DESIGN.md §9). */
sealed interface NotesMarkdownInline {
    data class Plain(val text: String) : NotesMarkdownInline
    data class Bold(val text: String) : NotesMarkdownInline
    data class Italic(val text: String) : NotesMarkdownInline
    data class Strikethrough(val text: String) : NotesMarkdownInline
    data class InlineCode(val code: String) : NotesMarkdownInline
    data class Link(val label: String, val url: String) : NotesMarkdownInline
}

/**
 * Deterministic, pure Markdown parser for the Notes Preview surface.
 * Handles ATX headings (`# `..`#### `), fenced code blocks with optional language tag,
 * task lists (`- [x]` / `- [ ]`), bullet & ordered lists, blockquotes, horizontal rules,
 * and inline bold, italic, `~~strikethrough~~` (keeping single `~` literal), inline code, and links.
 */
object NotesMarkdownParser {
    private val headingRegex = Regex("""^(#{1,6})\s+(.+)$""")
    private val trailingAtxHashesRegex = Regex("""\s+#+\s*$""")
    private val fenceOpenRegex = Regex("""^(`{3,})(.*)$""")
    private val taskRegex = Regex("""^(?:[-*+]|\d+[.)])\s+\[([ xX])\]\s+(.*)$""")
    private val bulletRegex = Regex("""^[-*+]\s+(.+)$""")
    private val orderedRegex = Regex("""^(\d+)[.)]\s+(.+)$""")
    private val hrRegex = Regex("""^([-*_])(?:\s*\1){2,}\s*$""")

    fun parse(markdown: String): List<NotesMarkdownBlock> {
        val rawLines = markdown.lines()
        val blocks = mutableListOf<NotesMarkdownBlock>()
        var i = 0
        while (i < rawLines.size) {
            val line = rawLines[i]
            val trimmed = line.trimStart()
            if (trimmed.isEmpty()) {
                i += 1
                continue
            }

            // Fenced code block (supports >= 3 backticks so embedded triple backticks don't terminate early)
            val fenceMatch = fenceOpenRegex.matchEntire(trimmed)
            if (fenceMatch != null) {
                val fenceTicks = fenceMatch.groupValues[1]
                val lang = fenceMatch.groupValues[2].trim().takeIf { it.isNotEmpty() }
                val codeLines = mutableListOf<String>()
                i += 1
                while (i < rawLines.size) {
                    val candidate = rawLines[i].trimStart()
                    if (candidate.startsWith(fenceTicks) && candidate.drop(fenceTicks.length).all { it == '`' || it.isWhitespace() }) {
                        i += 1
                        break
                    }
                    codeLines += rawLines[i]
                    i += 1
                }
                blocks += NotesMarkdownBlock.CodeBlock(language = lang, code = codeLines.joinToString("\n"))
                continue
            }

            // Horizontal rule
            if (hrRegex.matches(trimmed)) {
                blocks += NotesMarkdownBlock.HorizontalRule
                i += 1
                continue
            }

            // Heading (requires whitespace after '#' so `#hashtag` stays prose; preserves `# C#`)
            val headingMatch = headingRegex.matchEntire(trimmed)
            if (headingMatch != null) {
                val level = headingMatch.groupValues[1].length.coerceIn(1, 6)
                val text = headingMatch.groupValues[2].replace(trailingAtxHashesRegex, "").trim()
                blocks += NotesMarkdownBlock.Heading(level = level, inlines = parseInlines(text))
                i += 1
                continue
            }

            // Blockquote (group consecutive `>` lines)
            if (trimmed.startsWith(">")) {
                val quoteLines = mutableListOf<List<NotesMarkdownInline>>()
                while (i < rawLines.size && rawLines[i].trimStart().startsWith(">")) {
                    val content = rawLines[i].trimStart().removePrefix(">").removePrefix(" ")
                    quoteLines += parseInlines(content)
                    i += 1
                }
                blocks += NotesMarkdownBlock.BlockQuote(lines = quoteLines)
                continue
            }

            // Task list item
            val taskMatch = taskRegex.matchEntire(trimmed)
            if (taskMatch != null) {
                val checked = taskMatch.groupValues[1].equals("x", ignoreCase = true)
                blocks += NotesMarkdownBlock.TaskItem(checked = checked, inlines = parseInlines(taskMatch.groupValues[2]))
                i += 1
                continue
            }

            // Bullet list item
            val bulletMatch = bulletRegex.matchEntire(trimmed)
            if (bulletMatch != null) {
                blocks += NotesMarkdownBlock.BulletItem(inlines = parseInlines(bulletMatch.groupValues[1]))
                i += 1
                continue
            }

            // Ordered list item
            val orderedMatch = orderedRegex.matchEntire(trimmed)
            if (orderedMatch != null) {
                val number = orderedMatch.groupValues[1].toIntOrNull() ?: 1
                blocks += NotesMarkdownBlock.OrderedItem(number = number, inlines = parseInlines(orderedMatch.groupValues[2]))
                i += 1
                continue
            }

            // Prose paragraph (merge contiguous plain lines until blank or structural marker)
            val paragraphLines = mutableListOf(line)
            i += 1
            while (i < rawLines.size) {
                val nextTrimmed = rawLines[i].trimStart()
                if (nextTrimmed.isEmpty() || isStructuralStart(nextTrimmed)) break
                paragraphLines += rawLines[i]
                i += 1
            }
            blocks += NotesMarkdownBlock.Paragraph(inlines = parseInlines(paragraphLines.joinToString("\n")))
        }
        return blocks
    }

    private fun isStructuralStart(trimmed: String): Boolean =
        trimmed.startsWith("```") ||
            trimmed.startsWith(">") ||
            hrRegex.matches(trimmed) ||
            headingRegex.matches(trimmed) ||
            taskRegex.matches(trimmed) ||
            bulletRegex.matches(trimmed) ||
            orderedRegex.matches(trimmed)

    fun parseInlines(text: String): List<NotesMarkdownInline> {
        if (text.isEmpty()) return emptyList()
        val result = mutableListOf<NotesMarkdownInline>()
        val plainBuffer = StringBuilder()

        fun flushPlain() {
            if (plainBuffer.isNotEmpty()) {
                result += NotesMarkdownInline.Plain(plainBuffer.toString())
                plainBuffer.clear()
            }
        }

        var idx = 0
        val n = text.length
        while (idx < n) {
            val ch = text[idx]

            // Inline code: `code`
            if (ch == '`') {
                val end = text.indexOf('`', idx + 1)
                if (end > idx + 1) {
                    flushPlain()
                    result += NotesMarkdownInline.InlineCode(text.substring(idx + 1, end))
                    idx = end + 1
                    continue
                }
            }

            // Bold: **text** or __text__
            if ((ch == '*' && idx + 1 < n && text[idx + 1] == '*') ||
                (ch == '_' && idx + 1 < n && text[idx + 1] == '_')
            ) {
                val marker = text.substring(idx, idx + 2)
                val end = text.indexOf(marker, idx + 2)
                if (end > idx + 2) {
                    flushPlain()
                    result += NotesMarkdownInline.Bold(text.substring(idx + 2, end))
                    idx = end + 2
                    continue
                }
            }

            // Strikethrough: ~~text~~ (single tilde stays literal per DESIGN.md §9)
            if (ch == '~' && idx + 1 < n && text[idx + 1] == '~') {
                val end = text.indexOf("~~", idx + 2)
                if (end > idx + 2) {
                    flushPlain()
                    result += NotesMarkdownInline.Strikethrough(text.substring(idx + 2, end))
                    idx = end + 2
                    continue
                }
            }

            // Italic: *text* or _text_ (word-boundary guarded for '_' so snake_case stays literal)
            if (ch == '*' && idx + 1 < n && text[idx + 1] != '*' && !text[idx + 1].isWhitespace()) {
                val end = text.indexOf('*', idx + 1)
                if (end > idx + 1 && !text[end - 1].isWhitespace()) {
                    flushPlain()
                    result += NotesMarkdownInline.Italic(text.substring(idx + 1, end))
                    idx = end + 1
                    continue
                }
            }
            if (ch == '_' &&
                idx + 1 < n &&
                text[idx + 1] != '_' &&
                !text[idx + 1].isWhitespace() &&
                (idx == 0 || !text[idx - 1].isLetterOrDigit())
            ) {
                val end = text.indexOf('_', idx + 1)
                if (end > idx + 1 &&
                    !text[end - 1].isWhitespace() &&
                    (end + 1 == n || !text[end + 1].isLetterOrDigit())
                ) {
                    flushPlain()
                    result += NotesMarkdownInline.Italic(text.substring(idx + 1, end))
                    idx = end + 1
                    continue
                }
            }

            // Link: [label](url) supporting balanced parentheses inside URLs
            if (ch == '[') {
                val closeBracket = text.indexOf(']', idx + 1)
                if (closeBracket > idx + 1 && closeBracket + 1 < n && text[closeBracket + 1] == '(') {
                    var parenDepth = 1
                    var scan = closeBracket + 2
                    var closeParen = -1
                    while (scan < n) {
                        when (text[scan]) {
                            '(' -> parenDepth += 1
                            ')' -> {
                                parenDepth -= 1
                                if (parenDepth == 0) {
                                    closeParen = scan
                                    break
                                }
                            }
                        }
                        scan += 1
                    }
                    if (closeParen > closeBracket + 2) {
                        val label = text.substring(idx + 1, closeBracket)
                        val url = text.substring(closeBracket + 2, closeParen).trim()
                        if (url.isNotEmpty()) {
                            flushPlain()
                            result += NotesMarkdownInline.Link(label = label, url = url)
                            idx = closeParen + 1
                            continue
                        }
                    }
                }
            }

            plainBuffer.append(ch)
            idx += 1
        }
        flushPlain()
        return result
    }
}
