package si.goat.mobile.features.richcontent.markdown

import si.goat.mobile.features.richcontent.genui.card.MAX_GENUI_FOLD_DEPTH
import si.goat.mobile.features.richcontent.genui.card.NO_GENUI_BUDGET
import si.goat.mobile.features.richcontent.genui.card.budgetAfterLiveSegments
import si.goat.mobile.features.richcontent.livehtml.GENUI_MESSAGE_BUDGET
import si.goat.mobile.features.richcontent.livehtml.GenUiBudget
import si.goat.mobile.features.richcontent.livehtml.LiveVisualBlockSegment
import si.goat.mobile.features.richcontent.livehtml.splitLiveVisualBlocks

enum class TableColumnAlignment {
    START,
    CENTER,
    END,
}

private const val MAX_TABLE_COLUMNS = 32
private const val MAX_TABLE_ROWS = 200
private const val MAX_TABLE_CELLS = 2_000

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
    data class Table(
        val header: List<String>,
        val rows: List<List<String>>,
        override val sourceOffset: Int,
        val alignments: List<TableColumnAlignment> = emptyList(),
    ) : RichBlock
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
        /** The first word of the info string, lower case, split as RN splits it (N17-204). */
        val language: String get() = fenceInfoLanguage(info)

        /** The info string after the language (live-html, chart-json and genui meta). */
        val meta: String get() = fenceInfoMeta(info)
    }
}

// Linear-time forms (MarkdownLinearScanners.kt): the regexes these replace backtracked over long lines.
private val FENCE_OPEN = MARKDOWN_FENCE_OPEN
private val BULLET = MARKDOWN_BULLET
private val ORDERED = MARKDOWN_ORDERED
private val QUOTE = Regex("""^ {0,3}>[ ]?(.*)$""")
private val TABLE_DIVIDER = MARKDOWN_TABLE_DIVIDER
internal val DISPLAY_MATH_START = Regex("""^ {0,3}\$\$(.*)$""")
private val BLANK_LINE_BETWEEN = Regex("""\n[ \t]*\n""")

private data class ParsedRichBlocks(
    val blocks: List<RichBlock>,
    val remainingBudget: GenUiBudget,
)

/**
 * Splits [markdown] into blocks, delegating to Rust `parseRichMarkdownWithOptions` (`LANE-RS-7`)
 * when the native UniFFI library is available and preserving exact per-message [genUiBudget]
 * accounting across top-level blocks, `::artifact-template` splits, and `<details>` folds.
 * Falls back cleanly to the linear-time pure-JVM parser when native `.so` is absent in JVM tests.
 */
fun parseRichBlocks(
    markdown: String,
    streaming: Boolean = false,
    genUiBudget: GenUiBudget = GENUI_MESSAGE_BUDGET,
): List<RichBlock> {
    if (markdown.isEmpty()) return emptyList()
    if (!markdown.contains("::artifact-template")) {
        val budgetedOffsets = collectBudgetedGenUiOffsets(markdown, streaming, genUiBudget)
        RustRichMarkdownBridge.parseRichBlocksOrNull(
            markdown = markdown,
            baseOffset = 0,
            budgetedGenUiOffsets = budgetedOffsets,
        )?.let { return it }
    }
    return parseRichBlocksInternal(
        markdown = markdown,
        baseOffset = 0,
        detailsDepth = 0,
        streaming = streaming,
        genUiBudget = genUiBudget,
    ).blocks
}

internal fun collectBudgetedGenUiOffsets(
    markdown: String,
    streaming: Boolean,
    genUiBudget: GenUiBudget,
): Set<Int> {
    if (!markdown.contains("genui", ignoreCase = true) &&
        !markdown.contains("interactive-card", ignoreCase = true)
    ) {
        return emptySet()
    }
    val offsets = HashSet<Int>()
    collectBudgetedGenUiOffsetsRecursive(
        markdown = markdown,
        baseOffset = 0,
        detailsDepth = 0,
        streaming = streaming,
        budget = genUiBudget,
        out = offsets,
    )
    return offsets
}

private fun collectBudgetedGenUiOffsetsRecursive(
    markdown: String,
    baseOffset: Int,
    detailsDepth: Int,
    streaming: Boolean,
    budget: GenUiBudget,
    out: MutableSet<Int>,
): GenUiBudget {
    val detailSegments = if (detailsDepth < MAX_DETAILS_NESTING_DEPTH) {
        splitMarkdownDetails(markdown)
    } else {
        listOf(MarkdownDetailsSegment.Markdown(markdown, 0))
    }
    var remaining = budget
    for (segment in detailSegments) {
        when (segment) {
            is MarkdownDetailsSegment.Details -> {
                val after = collectBudgetedGenUiOffsetsRecursive(
                    markdown = segment.body,
                    baseOffset = baseOffset + segment.bodyOffset,
                    detailsDepth = detailsDepth + 1,
                    streaming = streaming,
                    budget = remaining,
                    out = out,
                )
                remaining = if (detailsDepth >= MAX_GENUI_FOLD_DEPTH) NO_GENUI_BUDGET else after
            }
            is MarkdownDetailsSegment.Markdown -> {
                val liveSegments = splitLiveVisualBlocks(
                    markdown = segment.markdown,
                    streaming = streaming,
                    budget = remaining,
                )
                for (live in liveSegments) {
                    if (live is LiveVisualBlockSegment.GenUi) {
                        out += baseOffset + segment.sourceOffset + live.sourceOffset
                    }
                }
                remaining = budgetAfterLiveSegments(remaining, liveSegments)
            }
        }
    }
    return remaining
}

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
                    baseOffset = baseOffset + segment.bodyOffset,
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
                            val rustBlocks = RustRichMarkdownBridge.parseRichBlocksOrNull(
                                markdown = tplSegment.markdown,
                                baseOffset = segOffset,
                                budgetedGenUiOffsets = budgetedGenUiOffsets,
                                options = RustRichMarkdownOptions(
                                    maskFrontmatter = segOffset == 0 && detailsDepth == 0,
                                    enableDetails = false,
                                    enableMath = true,
                                    enableGithubAlerts = true,
                                ),
                            )
                            if (rustBlocks != null) {
                                blocks.addAll(rustBlocks)
                            } else {
                                parseLeafBlocks(tplSegment.markdown, segOffset, blocks, budgetedGenUiOffsets)
                            }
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
        val heading = matchAtxHeading(line)
        if (heading != null) {
            blocks += RichBlock.Heading(heading.level, heading.text.trim(), start)
            i++
            continue
        }
        if (isThematicBreakLine(line)) {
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
            val header = tableCells(line).take(MAX_TABLE_COLUMNS)
            val alignments = parseTableAlignments(lines[i + 1].first).take(MAX_TABLE_COLUMNS)
            i += 2
            val rows = mutableListOf<List<String>>()
            var totalCells = header.size
            while (i < lines.size && lines[i].first.contains('|') && lines[i].first.isNotBlank()) {
                if (rows.size < MAX_TABLE_ROWS && totalCells < MAX_TABLE_CELLS) {
                    val rowCells = tableCells(lines[i].first).take(MAX_TABLE_COLUMNS)
                    val remainingCells = MAX_TABLE_CELLS - totalCells
                    val boundedRow = if (rowCells.size > remainingCells) rowCells.take(remainingCells) else rowCells
                    if (boundedRow.isNotEmpty()) {
                        rows += boundedRow
                        totalCells += boundedRow.size
                    }
                }
                i++
            }
            blocks += RichBlock.Table(header, rows, start, alignments)
            continue
        }
        val paragraph = mutableListOf(line)
        i++
        while (i < lines.size) {
            val next = lines[i].first
            if (next.isBlank() || FENCE_OPEN.matches(next) || matchAtxHeading(next) != null || isThematicBreakLine(next) ||
                QUOTE.matches(next) || BULLET.matches(next) || ORDERED.matches(next) ||
                (next.contains('|') && i + 1 < lines.size && TABLE_DIVIDER.matches(lines[i + 1].first)) ||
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

internal fun isEscapedClosingDollars(trimmedEnd: String): Boolean {
    val dollarStart = trimmedEnd.length - 2
    var backslashes = 0
    var idx = dollarStart - 1
    while (idx >= 0 && trimmedEnd[idx] == '\\') {
        backslashes++
        idx--
    }
    return backslashes % 2 == 1
}

internal fun parseTableAlignments(dividerLine: String): List<TableColumnAlignment> =
    tableCells(dividerLine).map { cell ->
        val trimmed = cell.trim()
        val left = trimmed.startsWith(':')
        val right = trimmed.endsWith(':')
        when {
            left && right -> TableColumnAlignment.CENTER
            right -> TableColumnAlignment.END
            else -> TableColumnAlignment.START
        }
    }

internal fun tableCells(line: String): List<String> {
    val trimmed = line.trim().removePrefix("|").let { candidate ->
        if (candidate.endsWith("|") && !isEscapedTrailingPipe(candidate)) {
            candidate.dropLast(1)
        } else {
            candidate
        }
    }
    val cells = mutableListOf<String>()
    val current = StringBuilder()
    var i = 0
    val n = trimmed.length
    var inCodeTicks = 0
    while (i < n) {
        val ch = trimmed[i]
        if (ch == '`') {
            var run = 0
            while (i + run < n && trimmed[i + run] == '`') run++
            val escapedBacktick = inCodeTicks == 0 && run == 1 && countPrecedingBackslashes(trimmed, i) % 2 == 1
            current.append(trimmed, i, i + run)
            if (!escapedBacktick) {
                inCodeTicks = when {
                    inCodeTicks == 0 && hasMatchingBackticks(trimmed, i + run, run) -> run
                    inCodeTicks == run -> 0
                    else -> inCodeTicks
                }
            }
            i += run
            continue
        }
        if (inCodeTicks == 0 && ch == '\\') {
            var slashCount = 0
            while (i + slashCount < n && trimmed[i + slashCount] == '\\') slashCount++
            if (i + slashCount < n && trimmed[i + slashCount] == '|') {
                if (slashCount % 2 == 1) {
                    // Odd backslash run escapes the pipe: keep preceding backslashes (slashCount - 1) and literal '|'.
                    repeat(slashCount - 1) { current.append('\\') }
                    current.append('|')
                    i += slashCount + 1
                } else {
                    // Even backslash run ends before a real cell separator '|'.
                    repeat(slashCount) { current.append('\\') }
                    i += slashCount
                }
                continue
            }
            repeat(slashCount) { current.append('\\') }
            i += slashCount
            continue
        }
        if (inCodeTicks == 0 && ch == '|') {
            cells += current.toString().trim()
            current.clear()
            i++
            continue
        }
        current.append(ch)
        i++
    }
    cells += current.toString().trim()
    return cells
}

private fun countPrecedingBackslashes(text: String, index: Int): Int {
    var count = 0
    var pos = index - 1
    while (pos >= 0 && text[pos] == '\\') {
        count++
        pos--
    }
    return count
}

internal fun findClosingBackticks(text: String, startAfterOpen: Int, ticks: Int): Int {
    var i = startAfterOpen
    val n = text.length
    while (i < n) {
        if (text[i] == '`') {
            var run = 0
            while (i + run < n && text[i + run] == '`') run++
            if (run == ticks) return i
            i += run
        } else {
            i++
        }
    }
    return -1
}

private fun hasMatchingBackticks(text: String, start: Int, tickCount: Int): Boolean =
    findClosingBackticks(text, start, tickCount) >= 0

private fun isEscapedTrailingPipe(text: String): Boolean {
    if (!text.endsWith('|')) return false
    return countPrecedingBackslashes(text, text.length - 1) % 2 == 1
}
