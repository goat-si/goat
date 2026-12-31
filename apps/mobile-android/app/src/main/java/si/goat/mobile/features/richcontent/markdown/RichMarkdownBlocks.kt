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
     * Null for text that reads the same twice, for text with reference links ([resolveReferenceLinks]), and
     * without the Rust core. Then [text] is parsed when it is drawn.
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
        /** The cells as the document parse read them, header row first. */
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

internal val DISPLAY_MATH_START = Regex("""^ {0,3}\$\$(.*)$""")

private data class ParsedRichBlocks(
    val blocks: List<RichBlock>,
    val remainingBudget: GenUiBudget,
)

/**
 * Splits [markdown] into blocks, delegating to Rust `parseRichMarkdownWithOptions` (`LANE-RS-7`)
 * when the native UniFFI library is available and preserving exact per-message [genUiBudget]
 * accounting across top-level blocks, `::artifact-template` splits, and `<details>` folds.
 * Without the library the text is one plain paragraph.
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
                            blocks += rustBlocks ?: listOf(RichBlock.Paragraph(tplSegment.markdown, segOffset))
                        }
                    }
                }
            }
        }
    }
    return ParsedRichBlocks(blocks, remaining)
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
