package si.goat.mobile.features.richcontent.markdown

import si.goat.mobile.features.richcontent.genui.card.MAX_GENUI_FOLD_DEPTH
import si.goat.mobile.features.richcontent.genui.card.NO_GENUI_BUDGET
import si.goat.mobile.features.richcontent.genui.card.budgetAfterLiveSegments
import si.goat.mobile.features.richcontent.livehtml.GENUI_MESSAGE_BUDGET
import si.goat.mobile.features.richcontent.livehtml.GenUiBudget
import si.goat.mobile.features.richcontent.livehtml.LiveVisualBlockSegment
import si.goat.mobile.features.richcontent.livehtml.splitLiveVisualBlocks

/**
 * Block structure of assistant and artifact Markdown, the subset RN's native renderer draws
 * (`SelectableMarkdownText` / `EnrichedMarkdownText.tsx` / `AssistantMarkdownBlocks.tsx`):
 * headings, paragraphs, bullet and ordered lists, quotes, rules, GFM tables, fenced code,
 * display math (`$$...$$`), collapsible `<details>` folds, and `::artifact-template` cards.
 */
sealed interface RichBlock {
    val sourceOffset: Int

    data class Heading(val level: Int, val text: String, override val sourceOffset: Int) : RichBlock
    data class Paragraph(val text: String, override val sourceOffset: Int) : RichBlock
    data class ListBlock(val ordered: Boolean, val start: Int, val items: List<String>, override val sourceOffset: Int) : RichBlock
    data class Quote(val text: String, override val sourceOffset: Int) : RichBlock
    data class Rule(override val sourceOffset: Int) : RichBlock
    data class Table(val header: List<String>, val rows: List<List<String>>, override val sourceOffset: Int) : RichBlock
    data class MathDisplay(
        val tex: String,
        val rawSource: String,
        override val sourceOffset: Int,
    ) : RichBlock
    data class Details(
        val summary: String,
        val body: String,
        val open: Boolean,
        val children: List<RichBlock>,
        override val sourceOffset: Int,
    ) : RichBlock
    data class ArtifactTemplate(
        val template: CodexArtifactTemplate,
        override val sourceOffset: Int,
    ) : RichBlock
    data class Fence(
        val info: String,
        val code: String,
        val closed: Boolean,
        override val sourceOffset: Int,
        /** True when this `genui`/`interactive-card` fence fit inside the message's per-message GenUI budget. */
        val budgetedGenUi: Boolean = false,
    ) : RichBlock {
        /** The first word of the info string, lower case (CommonMark language). */
        val language: String get() = info.trim().substringBefore(' ').substringBefore('\t').lowercase()

        /** The info string after the language (live-html and chart-json meta). */
        val meta: String get() = info.trim().let { t -> t.indexOfFirst { it == ' ' || it == '\t' }.let { if (it < 0) "" else t.substring(it + 1).trim() } }
    }
}

private const val MAX_DETAILS_NESTING_DEPTH = 16

private val FENCE_OPEN = Regex("""^ {0,3}(`{3,}|~{3,})([^\r\n]*)$""")
private val HEADING = Regex("""^ {0,3}(#{1,6})(?:[ \t]+(.*?))?[ \t]*#*[ \t]*$""")
private val BULLET = Regex("""^ {0,3}([-*+])[ \t]+(.*)$""")
private val ORDERED = Regex("""^ {0,3}(\d{1,9})[.)][ \t]+(.*)$""")
private val RULE = Regex("""^ {0,3}((?:\*[ \t]*){3,}|(?:-[ \t]*){3,}|(?:_[ \t]*){3,})$""")
private val QUOTE = Regex("""^ {0,3}>[ ]?(.*)$""")
private val TABLE_DIVIDER = Regex("""^ {0,3}\|?[ \t]*:?-{1,}:?[ \t]*(\|[ \t]*:?-{1,}:?[ \t]*)*\|?[ \t]*$""")
private val DISPLAY_MATH_START = Regex("""^ {0,3}\$\$(.*)$""")
private val BLANK_LINE_BETWEEN = Regex("""\n[ \t]*\n""")

private data class ParsedRichBlocks(
    val blocks: List<RichBlock>,
    val remainingBudget: GenUiBudget,
)

/**
 * Splits [markdown] into blocks, spending one per-message [genUiBudget] in document order across
 * top-level blocks, `::artifact-template` splits, and `<details>` folds (stopping fold budget
 * counting past [MAX_GENUI_FOLD_DEPTH] so a fold at depth >= 8 keeps what remained and everything
 * after it gets zero, matching RN `splitAssistantMarkdownBlocks`). An unclosed fence runs to the
 * end, as RN draws a streaming fence.
 */
fun parseRichBlocks(
    markdown: String,
    streaming: Boolean = false,
    genUiBudget: GenUiBudget = GENUI_MESSAGE_BUDGET,
): List<RichBlock> = parseRichBlocksInternal(
    markdown = markdown,
    baseOffset = 0,
    detailsDepth = 0,
    streaming = streaming,
    genUiBudget = genUiBudget,
).blocks

private fun parseRichBlocksInternal(
    markdown: String,
    baseOffset: Int,
    detailsDepth: Int,
    streaming: Boolean,
    genUiBudget: GenUiBudget,
): ParsedRichBlocks {
    if (markdown.isEmpty()) return ParsedRichBlocks(emptyList(), genUiBudget)
    val detailSegments = if (detailsDepth < MAX_DETAILS_NESTING_DEPTH) {
        splitMarkdownDetails(markdown)
    } else {
        listOf(MarkdownDetailsSegment.Markdown(markdown, 0))
    }

    var remaining = genUiBudget
    val blocks = mutableListOf<RichBlock>()
    for (segment in detailSegments) {
        when (segment) {
            is MarkdownDetailsSegment.Details -> {
                val foldBudget = remaining
                val parsedChildren = parseRichBlocksInternal(
                    markdown = segment.body,
                    baseOffset = baseOffset + segment.sourceOffset,
                    detailsDepth = detailsDepth + 1,
                    streaming = streaming,
                    genUiBudget = foldBudget,
                )
                remaining = if (detailsDepth >= MAX_GENUI_FOLD_DEPTH) {
                    NO_GENUI_BUDGET
                } else {
                    parsedChildren.remainingBudget
                }
                blocks += RichBlock.Details(
                    summary = segment.summary,
                    body = segment.body,
                    open = segment.open,
                    children = parsedChildren.blocks,
                    sourceOffset = baseOffset + segment.sourceOffset,
                )
            }
            is MarkdownDetailsSegment.Markdown -> {
                val templateSegments = splitCodexArtifactTemplateMarkdown(segment.markdown)
                for (tplSegment in templateSegments) {
                    val segOffset = baseOffset + segment.sourceOffset + tplSegment.sourceOffset
                    when (tplSegment) {
                        is CodexArtifactTemplateSegment.ArtifactTemplate -> {
                            blocks += RichBlock.ArtifactTemplate(
                                template = tplSegment.template,
                                sourceOffset = segOffset,
                            )
                        }
                        is CodexArtifactTemplateSegment.Markdown -> {
                            val liveSegments = splitLiveVisualBlocks(
                                markdown = tplSegment.markdown,
                                streaming = streaming,
                                budget = remaining,
                            )
                            val budgetedGenUiOffsets = liveSegments
                                .filterIsInstance<LiveVisualBlockSegment.GenUi>()
                                .mapTo(HashSet()) { segOffset + it.sourceOffset }
                            remaining = budgetAfterLiveSegments(remaining, liveSegments)
                            parseLeafBlocks(tplSegment.markdown, segOffset, blocks, budgetedGenUiOffsets)
                        }
                    }
                }
            }
        }
    }
    return ParsedRichBlocks(blocks, remaining)
}

private fun parseLeafBlocks(
    markdown: String,
    baseOffset: Int,
    blocks: MutableList<RichBlock>,
    budgetedGenUiOffsets: Set<Int>,
) {
    if (markdown.isEmpty()) return
    val lines = mutableListOf<Pair<String, Int>>()
    var offset = 0
    for (raw in markdown.split('\n')) {
        lines += raw.removeSuffix("\r") to (baseOffset + offset)
        offset += raw.length + 1
    }
    val closings = displayMathClosings(lines)
    var i = 0
    while (i < lines.size) {
        val (line, start) = lines[i]
        val fence = FENCE_OPEN.matchEntire(line)
        val fenceMarker = fence?.groupValues?.get(1)
        if (fence != null && fenceMarker != null && !(fenceMarker[0] == '`' && fence.groupValues[2].contains('`'))) {
            val fenceChar = fenceMarker[0]
            val body = mutableListOf<String>()
            var closed = false
            i++
            while (i < lines.size) {
                if (isClosingFence(lines[i].first, fenceChar, fenceMarker.length)) {
                    closed = true
                    i++
                    break
                }
                body += lines[i].first
                i++
            }
            blocks += RichBlock.Fence(
                info = fence.groupValues[2].trim(),
                code = body.joinToString("\n"),
                closed = closed,
                sourceOffset = start,
                budgetedGenUi = start in budgetedGenUiOffsets,
            )
            continue
        }
        val mathMatch = matchDisplayMathBlock(lines, i, closings)
        if (mathMatch != null) {
            blocks += mathMatch.block
            i = mathMatch.nextIndex
            continue
        }
        if (line.isBlank()) {
            i++
            continue
        }
        val heading = HEADING.matchEntire(line)
        if (heading != null) {
            blocks += RichBlock.Heading(heading.groupValues[1].length, heading.groupValues[2].trim(), start)
            i++
            continue
        }
        if (RULE.matches(line)) {
            blocks += RichBlock.Rule(start)
            i++
            continue
        }
        if (QUOTE.matches(line)) {
            val quoted = mutableListOf<String>()
            while (i < lines.size && QUOTE.matches(lines[i].first)) {
                quoted += QUOTE.matchEntire(lines[i].first)!!.groupValues[1]
                i++
            }
            blocks += RichBlock.Quote(quoted.joinToString("\n").trim(), start)
            continue
        }
        if (BULLET.matches(line) || ORDERED.matches(line)) {
            val ordered = ORDERED.matches(line)
            val pattern = if (ordered) ORDERED else BULLET
            val first = if (ordered) ORDERED.matchEntire(line)!!.groupValues[1].toInt() else 1
            val items = mutableListOf<String>()
            while (i < lines.size) {
                val current = lines[i].first
                val item = pattern.matchEntire(current)
                when {
                    item != null -> items += item.groupValues[2]
                    current.isNotBlank() && current.startsWith("  ") && items.isNotEmpty() ->
                        items[items.lastIndex] = items.last() + "\n" + current.trim()
                    else -> break
                }
                i++
            }
            blocks += RichBlock.ListBlock(ordered, first, items, start)
            continue
        }
        if (line.contains('|') && i + 1 < lines.size && TABLE_DIVIDER.matches(lines[i + 1].first)) {
            val header = tableCells(line)
            i += 2
            val rows = mutableListOf<List<String>>()
            while (i < lines.size && lines[i].first.contains('|') && lines[i].first.isNotBlank()) {
                rows += tableCells(lines[i].first)
                i++
            }
            blocks += RichBlock.Table(header, rows, start)
            continue
        }
        val paragraph = mutableListOf(line)
        i++
        while (i < lines.size) {
            val next = lines[i].first
            if (next.isBlank() || FENCE_OPEN.matches(next) || HEADING.matches(next) || RULE.matches(next) ||
                QUOTE.matches(next) || BULLET.matches(next) || ORDERED.matches(next) ||
                matchDisplayMathBlock(lines, i, closings) != null
            ) {
                break
            }
            paragraph += next
            i++
        }
        blocks += RichBlock.Paragraph(paragraph.joinToString("\n"), start)
    }
}

private data class DisplayMathMatch(
    val block: RichBlock.MathDisplay,
    val nextIndex: Int,
)

/**
 * For each line index, the first line at or after it that closes display math (`...$$`, not escaped), or -1.
 * Computed once per parse, so an opening `$$` with no closing line fails at once instead of rescanning the rest
 * of the document (many unclosed openers would otherwise make parsing quadratic).
 */
internal fun displayMathClosings(lines: List<Pair<String, Int>>): IntArray {
    val closings = IntArray(lines.size + 1) { -1 }
    for (index in lines.indices.reversed()) {
        val trimmed = lines[index].first.trimEnd()
        closings[index] = if (trimmed.endsWith("$$") && !isEscapedClosingDollars(trimmed)) index else closings[index + 1]
    }
    return closings
}

private fun matchDisplayMathBlock(lines: List<Pair<String, Int>>, startIndex: Int, closings: IntArray): DisplayMathMatch? {
    val (firstLine, startOffset) = lines[startIndex]
    val open = DISPLAY_MATH_START.matchEntire(firstLine) ?: return null
    val afterOpen = open.groupValues[1]

    // Single-line `$$ expr $$`
    val trimmedAfterOpen = afterOpen.trimEnd()
    if (trimmedAfterOpen.endsWith("$$") && !isEscapedClosingDollars(trimmedAfterOpen)) {
        val inner = trimmedAfterOpen.dropLast(2).trim()
        if (inner.isNotEmpty()) {
            return DisplayMathMatch(
                block = RichBlock.MathDisplay(tex = inner, rawSource = firstLine, sourceOffset = startOffset),
                nextIndex = startIndex + 1,
            )
        }
    }

    // Multi-line `$$ ... $$` — must find a closing `$$` line, otherwise stays plain paragraph.
    val close = closings[startIndex + 1]
    if (close < 0) return null
    val bodyLines = mutableListOf<String>()
    if (afterOpen.isNotBlank()) {
        bodyLines += afterOpen
    }
    val rawLines = mutableListOf(firstLine)
    var j = startIndex + 1
    while (j <= close) {
        val candidate = lines[j].first
        rawLines += candidate
        val trimmed = candidate.trimEnd()
        if (trimmed.endsWith("$$") && !isEscapedClosingDollars(trimmed)) {
            val beforeClose = trimmed.dropLast(2)
            if (beforeClose.isNotBlank()) {
                bodyLines += beforeClose
            }
            val normalizedTex = bodyLines.joinToString("\n").replace(BLANK_LINE_BETWEEN, "\n").trim()
            if (normalizedTex.isEmpty()) return null
            return DisplayMathMatch(
                block = RichBlock.MathDisplay(
                    tex = normalizedTex,
                    rawSource = rawLines.joinToString("\n"),
                    sourceOffset = startOffset,
                ),
                nextIndex = j + 1,
            )
        }
        bodyLines += candidate
        j++
    }
    return null
}

private fun isEscapedClosingDollars(trimmedEnd: String): Boolean {
    val dollarStart = trimmedEnd.length - 2
    var backslashes = 0
    var idx = dollarStart - 1
    while (idx >= 0 && trimmedEnd[idx] == '\\') {
        backslashes++
        idx--
    }
    return backslashes % 2 == 1
}

internal fun tableCells(line: String): List<String> {
    val trimmed = line.trim().removePrefix("|").removeSuffix("|")
    val cells = mutableListOf<String>()
    val current = StringBuilder()
    var escaped = false
    for (char in trimmed) {
        when {
            escaped -> {
                current.append(char)
                escaped = false
            }
            char == '\\' -> escaped = true
            char == '|' -> {
                cells += current.toString().trim()
                current.clear()
            }
            else -> current.append(char)
        }
    }
    cells += current.toString().trim()
    return cells
}
