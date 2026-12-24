package si.goat.mobile.features.richcontent.markdown

import androidx.compose.runtime.Immutable
import si.goat.mobile.features.richcontent.genui.card.MAX_GENUI_FOLD_DEPTH
import si.goat.mobile.features.richcontent.genui.card.NO_GENUI_BUDGET
import si.goat.mobile.features.richcontent.genui.card.budgetAfterLiveSegments
import si.goat.mobile.features.richcontent.genui.card.budgetedGenUiFenceOffsets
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
 *
 * [Immutable] lets Compose skip a block that equals the one it drew. The parsers fill the lists before they hand a block out, and
 * nothing may change one after that: the screen would keep the old text.
 */
@Immutable
sealed interface RichBlock {
    val sourceOffset: Int

    /**
     * [text] is the Markdown source. [inline] is the same text as the document parse read it and is what gets drawn.
     * Null for text that reads the same twice, for text with reference links ([resolveReferenceLinks]), and from the JVM
     * parser. Then [text] is parsed when it is drawn.
     */
    data class Heading(
        val level: Int,
        val text: String,
        override val sourceOffset: Int,
        val inline: RustRichMarkdownText? = null,
    ) : RichBlock

    /** See [Heading] for [text] and [inline]. */
    data class Paragraph(
        val text: String,
        override val sourceOffset: Int,
        val inline: RustRichMarkdownText? = null,
    ) : RichBlock
    @Immutable
    data class ListBlock(
        val ordered: Boolean,
        val start: Int,
        val items: List<RichListItem>,
        override val sourceOffset: Int,
    ) : RichBlock
    @Immutable
    data class Quote(
        val children: List<RichBlock>,
        override val sourceOffset: Int,
        val alert: MarkdownAlertKind? = null,
    ) : RichBlock {
        /** The quoted Markdown without its `>` markers. */
        val text: String get() = richBlocksToMarkdown(children)
    }
    data class Rule(override val sourceOffset: Int) : RichBlock
    @Immutable
    data class Table(
        val header: List<String>,
        val rows: List<List<String>>,
        override val sourceOffset: Int,
        val alignments: List<TableColumnAlignment> = emptyList(),
        /** The cells as the document parse read them, header row first. Empty from the JVM parser. */
        val inlineRows: List<List<RustRichMarkdownText?>> = emptyList(),
    ) : RichBlock {
        val columnCount: Int get() = maxOf(header.size, rows.maxOfOrNull { it.size } ?: 0)
    }
    data class MathDisplay(
        val tex: String,
        val rawSource: String,
        override val sourceOffset: Int,
    ) : RichBlock
    @Immutable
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

/** Lists and quotes nested deeper than this stay text in the JVM parser. */
private const val MAX_CONTAINER_DEPTH = 16
private val TASK_MARKER = Regex("""^\[([ xX])][ \t]+(?=\S)""")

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
        val budgetedOffsets = budgetedGenUiFenceOffsets(markdown, streaming, genUiBudget)
        RustRichMarkdownBridge.parseRichBlocksOrNull(
            markdown = markdown,
            baseOffset = 0,
            budgetedGenUiOffsets = budgetedOffsets,
        )?.let { return resolveReferenceLinks(it) }
    }
    val blocks = parseRichBlocksInternal(
        markdown = markdown,
        baseOffset = 0,
        detailsDepth = 0,
        streaming = streaming,
        genUiBudget = genUiBudget,
    ).blocks
    return resolveReferenceLinks(blocks)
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
    parseLines(lines, blocks, budgetedGenUiOffsets, depth = 0)
}

private fun parseLines(
    lines: List<Pair<String, Int>>,
    blocks: MutableList<RichBlock>,
    budgetedGenUiOffsets: Set<Int>,
    depth: Int,
) {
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
        if (depth < MAX_CONTAINER_DEPTH && QUOTE.matches(line)) {
            val quoted = mutableListOf<Pair<String, Int>>()
            while (i < lines.size) {
                val content = QUOTE.matchEntire(lines[i].first)?.groupValues?.get(1) ?: break
                quoted += content to (lines[i].second + lines[i].first.length - content.length)
                i++
            }
            val alert = MarkdownAlertKind.fromMarkerLine(quoted.first().first)
            val children = mutableListOf<RichBlock>()
            parseLines(if (alert != null) quoted.drop(1) else quoted, children, budgetedGenUiOffsets, depth + 1)
            blocks += RichBlock.Quote(children, start, alert)
            continue
        }
        if (depth < MAX_CONTAINER_DEPTH && listMarker(line) != null) {
            i = parseList(lines, i, listMarker(line)!!, blocks, budgetedGenUiOffsets, depth)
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

/** A line that opens a list item: the marker's kind and number, and the column its text starts at. */
private data class ListMarker(val ordered: Boolean, val delimiter: Char, val number: Int, val contentColumn: Int)

private fun listMarker(line: String): ListMarker? {
    val bullet = BULLET.matchEntire(line)
    if (bullet != null) {
        return ListMarker(false, bullet.groupValues[1][0], 1, line.length - bullet.groupValues[2].length)
    }
    val ordered = ORDERED.matchEntire(line) ?: return null
    val number = ordered.groupValues[1]
    val delimiter = line[line.indexOf(number) + number.length]
    return ListMarker(true, delimiter, number.toInt(), line.length - ordered.groupValues[2].length)
}

private fun indentOf(line: String): Int = line.indexOfFirst { it != ' ' }.let { if (it < 0) line.length else it }

/**
 * Reads the list that starts at [startIndex] and returns the index after it. A line indented to an item's text belongs
 * to that item and is parsed again as blocks of its own, which is what nests lists, code and tables.
 */
private fun parseList(
    lines: List<Pair<String, Int>>,
    startIndex: Int,
    first: ListMarker,
    blocks: MutableList<RichBlock>,
    budgetedGenUiOffsets: Set<Int>,
    depth: Int,
): Int {
    val items = mutableListOf<RichListItem>()
    var i = startIndex
    while (i < lines.size) {
        val marker = listMarker(lines[i].first)
        if (marker == null || marker.ordered != first.ordered || marker.delimiter != first.delimiter ||
            isThematicBreakLine(lines[i].first)
        ) {
            break
        }
        val content = mutableListOf(dropColumns(lines[i], marker.contentColumn))
        i++
        while (i < lines.size) {
            val (line, _) = lines[i]
            if (line.isBlank()) {
                val next = (i until lines.size).firstOrNull { lines[it].first.isNotBlank() } ?: break
                if (indentOf(lines[next].first) < marker.contentColumn) break
                while (i < next) content += "" to lines[i++].second
                continue
            }
            if (indentOf(line) >= marker.contentColumn) {
                content += dropColumns(lines[i], marker.contentColumn)
            } else if (content.last().first.isBlank() || indentOf(line) < 2 || startsBlock(line)) {
                break
            } else {
                content += dropColumns(lines[i], indentOf(line))
            }
            i++
        }
        val task = TASK_MARKER.find(content.first().first)
        if (task != null) content[0] = dropColumns(content[0], task.value.length)
        val children = mutableListOf<RichBlock>()
        parseLines(content, children, budgetedGenUiOffsets, depth + 1)
        items += RichListItem(children, task?.let { it.groupValues[1] != " " })
        val next = (i until lines.size).firstOrNull { lines[it].first.isNotBlank() } ?: break
        val following = listMarker(lines[next].first)
        if (following != null && following.ordered == first.ordered && following.delimiter == first.delimiter) i = next
    }
    blocks += RichBlock.ListBlock(first.ordered, first.number, items, lines[startIndex].second)
    return i
}

private fun dropColumns(line: Pair<String, Int>, columns: Int): Pair<String, Int> = line.first.drop(columns) to (line.second + columns)

private fun startsBlock(line: String): Boolean = FENCE_OPEN.matches(line) || matchAtxHeading(line) != null ||
    isThematicBreakLine(line) || QUOTE.matches(line) || listMarker(line) != null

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
