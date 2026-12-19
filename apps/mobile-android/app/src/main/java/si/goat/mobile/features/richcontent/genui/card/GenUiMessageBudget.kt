package si.goat.mobile.features.richcontent.genui.card

import si.goat.mobile.features.richcontent.livehtml.GENUI_MESSAGE_BUDGET
import si.goat.mobile.features.richcontent.livehtml.GenUiBudget
import si.goat.mobile.features.richcontent.livehtml.LiveVisualBlockSegment
import si.goat.mobile.features.richcontent.livehtml.splitLiveVisualBlocks
import si.goat.mobile.features.richcontent.livehtml.utf8ByteCountUpTo
import si.goat.mobile.features.richcontent.markdown.MARKDOWN_FENCE_OPEN
import si.goat.mobile.features.richcontent.markdown.MarkdownDetailsSegment
import si.goat.mobile.features.richcontent.markdown.MAX_DETAILS_NESTING_DEPTH
import si.goat.mobile.features.richcontent.markdown.isClosingFence
import si.goat.mobile.features.richcontent.markdown.splitMarkdownDetails

/**
 * Folds counted inside folds at most this deep; a fold at depth >= [MAX_GENUI_FOLD_DEPTH] keeps
 * whatever budget remained and everything after it gets [NO_GENUI_BUDGET].
 * Mirrors RN `apps/mobile/src/features/threads/assistantMarkdownGenUi.ts:19`.
 */
const val MAX_GENUI_FOLD_DEPTH: Int = 8

/** Zero remaining GenUI budget (`assistantMarkdownGenUi.ts:20`). */
val NO_GENUI_BUDGET: GenUiBudget = GenUiBudget(cards = 0, bytes = 0)

/**
 * Result of spending one per-message [GenUiBudget] across top-level markdown, `::artifact-template`
 * splits, and `<details>` folds in document order.
 */
data class GenUiMessageBudgetPlan(
    /** Exact character offsets in the source markdown of every `genui`/`interactive-card` fence allowed to render as a card. */
    val budgetedFenceOffsets: Set<Int>,
    /** Budget remaining after the whole document (for chunked streaming replies). */
    val remaining: GenUiBudget,
)

private val OPEN_DETAILS_TAG = Regex("""^<details\b(?:[^>"']|"[^"]*"|'[^']*')*>""", RegexOption.IGNORE_CASE)
private val DETAILS_SUMMARY_BLOCK = Regex("""^\s*<summary\b[^>]*>([\s\S]*?)<\/summary\s*>""", RegexOption.IGNORE_CASE)
private val ARTIFACT_DIRECTIVE_LINE = Regex("""^ {0,3}::artifact-template(?:\[[^\]]*])?\{[^}]*\}[ \t]*$""")
// The linear-time opener (MarkdownLinearScanners.kt); the greedy regex backtracked over long backtick lines.
private val FENCE_OPEN_LINE = MARKDOWN_FENCE_OPEN

/**
 * Spends one [initialBudget] in document order across top-level blocks, `::artifact-template`
 * directive splits, and `<details>` folds (stopping fold recursion at [MAX_GENUI_FOLD_DEPTH]),
 * matching RN `splitAssistantMarkdownBlocks` (`assistantMarkdownGenUi.ts:31-67`).
 *
 * Pure Kotlin (no Android/Compose imports) so both the thread feed (lane A3) and JVM tests can call it.
 */
fun planAssistantMarkdownGenUiBudget(
    markdown: String,
    streaming: Boolean = false,
    initialBudget: GenUiBudget = GENUI_MESSAGE_BUDGET,
): GenUiMessageBudgetPlan {
    val offsets = LinkedHashSet<Int>()
    val remaining = planInternal(
        markdown = markdown,
        baseOffset = 0,
        streaming = streaming,
        initialBudget = initialBudget,
        depth = 0,
        offsets = offsets,
    )
    return GenUiMessageBudgetPlan(budgetedFenceOffsets = offsets, remaining = remaining)
}

/**
 * Pure helper for lane A3's thread feed: call once per message to obtain the exact source offsets
 * of every `genui`/`interactive-card` fence permitted by the message's GenUI budget, then pass
 * `budgetedGenUi = fenceOffset in offsets` to `RichFeedFence`.
 */
fun budgetedGenUiFenceOffsets(
    markdown: String,
    streaming: Boolean = false,
    initialBudget: GenUiBudget = GENUI_MESSAGE_BUDGET,
): Set<Int> = planAssistantMarkdownGenUiBudget(markdown, streaming, initialBudget).budgetedFenceOffsets

/**
 * The GenUI budget left after rendering [markdown] as one piece (for chunked streaming replies).
 * Mirrors RN `spendAssistantMarkdownGenUi` (`assistantMarkdownGenUi.ts:70-76`).
 */
fun spendAssistantMarkdownGenUi(
    markdown: String,
    streaming: Boolean = false,
    budget: GenUiBudget = GENUI_MESSAGE_BUDGET,
): GenUiBudget = planAssistantMarkdownGenUiBudget(markdown, streaming, budget).remaining

/**
 * Computes the remaining budget after spending [liveSegments] from [budget] without rescanning
 * `splitLiveVisualBlocks` a second time.
 */
internal fun budgetAfterLiveSegments(
    budget: GenUiBudget,
    liveSegments: List<LiveVisualBlockSegment>,
): GenUiBudget {
    var cards = budget.cards
    var bytes = budget.bytes
    for (segment in liveSegments) {
        if (segment !is LiveVisualBlockSegment.GenUi) continue
        cards -= 1
        bytes -= utf8ByteCountUpTo(segment.code, Int.MAX_VALUE - 1)
    }
    return GenUiBudget(cards = cards, bytes = bytes)
}

private fun planInternal(
    markdown: String,
    baseOffset: Int,
    streaming: Boolean,
    initialBudget: GenUiBudget,
    depth: Int,
    offsets: MutableSet<Int>,
): GenUiBudget {
    if (markdown.isEmpty()) return initialBudget
    var remaining = initialBudget
    // Same folds as parseRichBlocks: split while depth < MAX_DETAILS_NESTING_DEPTH, deeper text is plain Markdown.
    val segments = if (depth < MAX_DETAILS_NESTING_DEPTH) {
        splitMarkdownDetails(markdown)
    } else {
        listOf(MarkdownDetailsSegment.Markdown(markdown, 0))
    }
    for (segment in segments) {
        when (segment) {
            is MarkdownDetailsSegment.Details -> {
                val foldBudget = remaining
                // The fold renders with the budget it is handed at any depth (RN AssistantMarkdownBlocks.tsx:165-180);
                // past MAX_GENUI_FOLD_DEPTH only the count stops: everything after it gets nothing
                // (assistantMarkdownGenUi.ts:40-47).
                val bodyOffset = baseOffset + detailsBodyStartOffset(markdown, segment.sourceOffset)
                val afterFold = planInternal(
                    markdown = segment.body,
                    baseOffset = bodyOffset,
                    streaming = streaming,
                    initialBudget = foldBudget,
                    depth = depth + 1,
                    offsets = offsets,
                )
                remaining = if (depth >= MAX_GENUI_FOLD_DEPTH) NO_GENUI_BUDGET else afterFold
            }
            is MarkdownDetailsSegment.Markdown -> {
                val segBase = baseOffset + segment.sourceOffset
                for ((chunk, chunkOffset) in splitMarkdownAroundArtifactDirectives(segment.markdown)) {
                    val chunkBudget = remaining
                    val pieces = splitLiveVisualBlocks(chunk, streaming = streaming, budget = chunkBudget)
                    for (piece in pieces) {
                        if (piece is LiveVisualBlockSegment.GenUi) {
                            offsets.add(segBase + chunkOffset + piece.sourceOffset)
                        }
                    }
                    remaining = budgetAfterLiveSegments(chunkBudget, pieces)
                }
            }
        }
    }
    return remaining
}

/**
 * Finds the exact start offset of a `<details>` segment's body inside [markdown], skipping the
 * opening `<details ...>` tag and any leading `<summary>...</summary>` block, matching
 * `MarkdownDetailsParser.kt:71-75`.
 */
private fun detailsBodyStartOffset(markdown: String, foldStart: Int): Int {
    if (foldStart < 0 || foldStart >= markdown.length) return foldStart
    val tail = markdown.substring(foldStart)
    val openMatch = OPEN_DETAILS_TAG.find(tail) ?: return foldStart
    val afterOpen = openMatch.range.last + 1
    val summaryMatch = DETAILS_SUMMARY_BLOCK.find(tail.substring(afterOpen))
    return foldStart + afterOpen + (summaryMatch?.value?.length ?: 0)
}

/**
 * Pure-Kotlin counterpart to `splitCodexArtifactTemplateMarkdown` for markdown-only chunks:
 * splits out top-level `::artifact-template{...}` lines (never inside fences) while preserving
 * exact character offsets.
 */
private fun splitMarkdownAroundArtifactDirectives(markdown: String): List<Pair<String, Int>> {
    if (!markdown.contains("::artifact-template")) {
        return listOf(markdown to 0)
    }
    val chunks = mutableListOf<Pair<String, Int>>()
    var activeFenceChar: Char? = null
    var activeFenceLen = 0
    var cursor = 0
    var offset = 0
    for (rawLine in markdown.split('\n')) {
        val line = rawLine.removeSuffix("\r")
        val lineStart = offset
        val lineEnd = offset + rawLine.length
        offset += rawLine.length + 1

        if (activeFenceChar != null) {
            if (isClosingFence(line, activeFenceChar, activeFenceLen)) {
                activeFenceChar = null
                activeFenceLen = 0
            }
            continue
        }
        val fence = FENCE_OPEN_LINE.matchEntire(line)
        if (fence != null) {
            val marker = fence.groupValues[1]
            val rest = fence.groupValues[2]
            if (!(marker[0] == '`' && rest.contains('`'))) {
                activeFenceChar = marker[0]
                activeFenceLen = marker.length
                continue
            }
        }
        if (ARTIFACT_DIRECTIVE_LINE.matches(line)) {
            if (lineStart > cursor) {
                chunks += markdown.substring(cursor, lineStart) to cursor
            }
            cursor = lineEnd
        }
    }
    if (chunks.isEmpty()) return listOf(markdown to 0)
    if (cursor < markdown.length) {
        chunks += markdown.substring(cursor) to cursor
    }
    return chunks
}
