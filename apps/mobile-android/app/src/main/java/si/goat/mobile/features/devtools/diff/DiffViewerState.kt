package si.goat.mobile.features.devtools.diff

import si.goat.mobile.features.devtools.DiffCommitItem
import si.goat.mobile.features.devtools.DiffFileDetail
import si.goat.mobile.features.devtools.DiffFileSummaryItem
import si.goat.mobile.features.devtools.DiffHunkItem
import si.goat.mobile.features.devtools.DiffLineItem
import si.goat.mobile.features.devtools.DiffLineKind
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.features.devtools.DiffSnapshot
import si.goat.mobile.features.devtools.PrReviewCommentItem
import si.goat.mobile.features.prs.files.isPullRequestTestFile
import java.util.concurrent.atomic.AtomicReference

const val MAX_DIFF_ROW_WIDTH_DP = 4096f
const val MAX_DIFF_LINE_DISPLAY_COLUMNS = 240
private const val TAB_STOP_SPACES = 4

sealed interface DiffViewerLoadState {
    data object Idle : DiffViewerLoadState
    data object Loading : DiffViewerLoadState
    data class Loaded(val snapshot: DiffSnapshot) : DiffViewerLoadState
    data class Failed(val message: String) : DiffViewerLoadState
}

sealed interface DiffFileLoadState {
    data object Idle : DiffFileLoadState
    data object Loading : DiffFileLoadState
    data class Loaded(val detail: DiffFileDetail) : DiffFileLoadState
    data class Failed(val message: String) : DiffFileLoadState
}

enum class DiffReviewFilter(val label: String) {
    ALL("All"),
    UNREVIEWED("Unreviewed"),
    REVIEWED("Reviewed"),
}

/**
 * Expands tab characters deterministically so width measurement and visual rendering agree 1:1.
 */
fun normalizeDiffLineText(raw: String): String {
    if (!raw.contains('\t')) return raw
    val out = StringBuilder(raw.length + 16)
    var col = 0
    for (ch in raw) {
        if (ch == '\t') {
            val spaces = TAB_STOP_SPACES - (col % TAB_STOP_SPACES)
            repeat(spaces) { out.append(' ') }
            col += spaces
        } else {
            out.append(ch)
            col += 1
        }
    }
    return out.toString()
}

/**
 * Computes visual display column width for a single Unicode code point (combining marks = 0,
 * East Asian / Emoji wide glyphs = 2, narrow ASCII/Latin = 1).
 */
private fun diffCodePointDisplayColumns(cp: Int): Int {
    if (cp == 0x200D || cp in 0xFE00..0xFE0F || cp in 0xE0100..0xE01EF || cp in 0x1F3FB..0x1F3FF) return 0
    val type = Character.getType(cp)
    if (type == Character.NON_SPACING_MARK.toInt() || type == Character.ENCLOSING_MARK.toInt()) return 0
    val isWide = cp in 0x1100..0x115F ||
        cp in 0x2600..0x27BF ||
        cp in 0x2E80..0x303E ||
        cp in 0x3040..0x33FF ||
        cp in 0x3400..0x4DBF ||
        cp in 0x4E00..0xA4CF ||
        cp in 0xAC00..0xD7A3 ||
        cp in 0xF900..0xFAFF ||
        cp in 0xFF00..0xFF60 ||
        cp in 0x1F300..0x1FAFF ||
        cp in 0x20000..0x3FFFD
    return if (isWide) 2 else 1
}

/**
 * Splits oversized single diff lines (including double-width Korean/CJK/emoji lines and minified
 * bundles) by display-column budget so no chunk ever exceeds [MAX_DIFF_ROW_WIDTH_DP] or clips
 * visually, while keeping combining marks attached to their base glyph.
 */
fun chunkNormalizedDiffText(
    normalized: String,
    maxDisplayColumns: Int = MAX_DIFF_LINE_DISPLAY_COLUMNS,
): List<String> {
    if (normalized.isEmpty()) return listOf("")
    val chunks = mutableListOf<String>()
    val current = StringBuilder()
    var currentCols = 0
    var i = 0
    while (i < normalized.length) {
        val cp = Character.codePointAt(normalized, i)
        val charCount = Character.charCount(cp)
        val cpCols = diffCodePointDisplayColumns(cp)
        // Only start a new chunk on a non-combining base character once budget is reached.
        if (cpCols > 0 && currentCols > 0 && currentCols + cpCols > maxDisplayColumns) {
            chunks.add(current.toString())
            current.clear()
            currentCols = 0
        }
        current.append(normalized, i, i + charCount)
        currentCols += cpCols
        i += charCount
    }
    if (current.isNotEmpty() || chunks.isEmpty()) {
        chunks.add(current.toString())
    }
    return chunks
}

/**
 * Flattened virtual items for [LazyColumn] rendering so large expanded diff hunks virtualize
 * line-by-line instead of eagerly composing every line in a single nested [Column].
 */
sealed interface DiffVirtualItem {
    val stableKey: String

    data class HunkHeader(
        val hunk: DiffHunkItem,
        val collapsed: Boolean,
        val hasBody: Boolean,
    ) : DiffVirtualItem {
        override val stableKey: String = "hunk-header:${hunk.id}"
    }

    data class CodeLine(
        val hunkId: String,
        val line: DiffLineItem,
        val renderedText: String,
        val chunkIndex: Int = 0,
        /** Where in the whole line the code of [renderedText] starts. */
        val textStart: Int = 0,
        val isContinuationChunk: Boolean = false,
        val isLastInHunk: Boolean,
        /** Revealed around the hunk. It is not part of the diff, so it takes no comment. */
        val isRevealedContext: Boolean = false,
    ) : DiffVirtualItem {
        override val stableKey: String = if (chunkIndex == 0) {
            "hunk-line:$hunkId:${line.id}"
        } else {
            "hunk-line:$hunkId:${line.id}:c$chunkIndex"
        }
    }

    data class ReviewComment(
        val hunkId: String,
        val comment: PrReviewCommentItem,
        val isFirstInGroup: Boolean,
        val isLastInHunk: Boolean,
    ) : DiffVirtualItem {
        override val stableKey: String = "hunk-comment:$hunkId:${comment.commentId}"
    }

    /** Unchanged lines that are not shown. */
    data class ContextGap(val gap: DiffContextGap) : DiffVirtualItem {
        override val stableKey: String = "context-gap:${gap.index}"
    }
}

fun buildDiffVirtualItems(
    detail: DiffFileDetail,
    collapsedHunkIds: Set<String>,
    commentsForHunk: (DiffHunkItem) -> List<PrReviewCommentItem>,
): List<DiffVirtualItem> = buildDiffVirtualItems(
    detail = detail,
    collapsedHunkIds = collapsedHunkIds,
    wordWrap = false,
    commentsForHunk = commentsForHunk,
)

fun buildDiffVirtualItems(
    detail: DiffFileDetail,
    collapsedHunkIds: Set<String>,
    wordWrap: Boolean,
    gaps: List<DiffContextGap> = emptyList(),
    commentsForHunk: (DiffHunkItem) -> List<PrReviewCommentItem>,
): List<DiffVirtualItem> {
    if (detail.summary.isBinary || detail.hunks.isEmpty()) return emptyList()
    val items = mutableListOf<DiffVirtualItem>()
    val chunkBudget = if (wordWrap) 4096 else MAX_DIFF_LINE_DISPLAY_COLUMNS
    val gapAt = gaps.associateBy { it.index }
    fun addGap(index: Int) {
        gapAt[index]?.takeIf { it.hiddenCount > 0 }?.let { items.add(DiffVirtualItem.ContextGap(it)) }
    }
    detail.hunks.forEachIndexed { hunkIndex, hunk ->
        addGap(hunkIndex)
        val collapsed = hunk.id in collapsedHunkIds
        val comments = if (collapsed) emptyList() else commentsForHunk(hunk)
        val hasBody = !collapsed && (hunk.lines.isNotEmpty() || comments.isNotEmpty())
        items.add(DiffVirtualItem.HunkHeader(hunk = hunk, collapsed = collapsed, hasBody = hasBody))
        if (!collapsed) {
            val above = gapAt[hunkIndex]?.linesBeforeNext.orEmpty()
            val shown = above + hunk.lines + gapAt[hunkIndex + 1]?.linesAfterPrevious.orEmpty()
            val hunkLines = above.size until above.size + hunk.lines.size
            shown.forEachIndexed { lineIdx, line ->
                val normalized = normalizeDiffLineText(line.content)
                val chunks = chunkNormalizedDiffText(normalized, maxDisplayColumns = chunkBudget)
                var textStart = 0
                chunks.forEachIndexed { chunkIdx, segment ->
                    val isLastSegmentOfLastLine = lineIdx == shown.lastIndex &&
                        chunkIdx == chunks.lastIndex &&
                        comments.isEmpty()
                    val prefix = when {
                        chunkIdx > 0 -> "↳"
                        line.kind == DiffLineKind.ADDITION -> "+"
                        line.kind == DiffLineKind.DELETION -> "-"
                        line.kind == DiffLineKind.CONTEXT -> " "
                        else -> "\\"
                    }
                    items.add(
                        DiffVirtualItem.CodeLine(
                            hunkId = hunk.id,
                            line = line,
                            renderedText = "$prefix$segment",
                            chunkIndex = chunkIdx,
                            textStart = textStart,
                            isContinuationChunk = chunkIdx > 0,
                            isLastInHunk = isLastSegmentOfLastLine,
                            isRevealedContext = lineIdx !in hunkLines,
                        ),
                    )
                    textStart += segment.length
                }
            }
            comments.forEachIndexed { index, comment ->
                items.add(
                    DiffVirtualItem.ReviewComment(
                        hunkId = hunk.id,
                        comment = comment,
                        isFirstInGroup = index == 0,
                        isLastInHunk = index == comments.lastIndex,
                    ),
                )
            }
        }
    }
    addGap(detail.hunks.size)
    return items
}

/**
 * Computes a bounded shared full-width row width for every line in a hunk so `+`/`-` background
 * tints span edge-to-edge without stair-step ragged bars and never exceed Compose constraints.
 */
fun computeDiffHunkRowWidthDp(
    viewportWidthDp: Float,
    maxCodeWidthDp: Float,
    gutterAndPaddingDp: Float,
    maxAllowedWidthDp: Float = MAX_DIFF_ROW_WIDTH_DP,
): Float {
    val ceiling = maxOf(viewportWidthDp, maxAllowedWidthDp)
    return maxOf(viewportWidthDp, maxCodeWidthDp + gutterAndPaddingDp).coerceAtMost(ceiling)
}

/**
 * Selects candidate normalized line texts to measure with Compose's [TextMeasurer] so tabs,
 * combining marks, wide Unicode characters, and long ASCII lines are all accurately measured.
 */
fun selectDiffMeasurementCandidates(
    hunkLines: List<DiffLineItem>,
    maxCandidates: Int = 64,
): List<String> {
    if (hunkLines.isEmpty()) return emptyList()
    val renderedSegments = hunkLines.flatMap { line ->
        chunkNormalizedDiffText(normalizeDiffLineText(line.content)).map { "+$it" }
    }
    if (renderedSegments.size <= maxCandidates) return renderedSegments

    val byDisplayCols = renderedSegments.sortedByDescending { estimateDiffLineColumns(it) }.take(maxCandidates / 2)
    val byLength = renderedSegments.sortedByDescending { it.length }.take(maxCandidates / 2)
    return (byDisplayCols + byLength).distinct()
}

/** Estimates visual column count (combining marks = 0, wide CJK/emoji = 2, narrow = 1). */
fun estimateDiffLineColumns(content: String): Int {
    var cols = 0
    var i = 0
    while (i < content.length) {
        val cp = Character.codePointAt(content, i)
        cols += if (cp == '\t'.code) TAB_STOP_SPACES else diffCodePointDisplayColumns(cp)
        i += Character.charCount(cp)
    }
    return cols
}

/** One line of the open file a comment can name. */
data class DiffCommentLine(val hunkId: String, val line: DiffLineItem)

/** The lines picked for a comment, as positions in [DiffViewerUiState.commentLines]. [end] is null until it is picked. */
data class DiffRangeSelection(val anchor: Int, val end: Int? = null) {
    val indices: IntRange get() = minOf(anchor, end ?: anchor)..maxOf(anchor, end ?: anchor)
}

data class DiffViewerUiState(
    val selectedScope: DiffScope = DiffScope.WORKING_TREE,
    val selectedRunId: String? = null,
    val selectedCommitSha: String? = null,
    val commits: List<DiffCommitItem> = emptyList(),
    val searchQuery: String = "",
    val reviewFilter: DiffReviewFilter = DiffReviewFilter.ALL,
    val selectedFilePath: String? = null,
    val collapsedHunkIds: Set<String> = emptySet(),
    val snapshotState: DiffViewerLoadState = DiffViewerLoadState.Idle,
    val fileState: DiffFileLoadState = DiffFileLoadState.Idle,
    val reviewComments: List<PrReviewCommentItem> = emptyList(),
    val isRefreshing: Boolean = false,
    val wordWrap: Boolean = false,
    val hideTestFiles: Boolean = false,
    val rangeSelection: DiffRangeSelection? = null,
    /** The whole open file, to show unchanged lines around its hunks; null when the host sent only a patch. */
    val fileLines: DiffFileLines? = null,
    val revealedContext: Map<Int, DiffContextReveal> = emptyMap(),
    val actionBannerMessage: String? = null,
    val lastCopiedText: String? = null,
) {
    val snapshot: DiffSnapshot?
        get() = (snapshotState as? DiffViewerLoadState.Loaded)?.snapshot

    val selectedFileDetail: DiffFileDetail?
        get() = (fileState as? DiffFileLoadState.Loaded)?.detail

    /** The changed files the review counts and lists: all of them, or all but the tests. */
    val shownFiles: List<DiffFileSummaryItem>
        get() {
            val files = snapshot?.files.orEmpty()
            return if (hideTestFiles) files.filterNot { isPullRequestTestFile(it.path) } else files
        }

    val hiddenTestFileCount: Int
        get() = (snapshot?.files?.size ?: 0) - shownFiles.size

    /** Every line of the open file, across its hunks, so a range may span hunks as in RN. */
    val commentLines: List<DiffCommentLine>
        get() = selectedFileDetail?.hunks.orEmpty().flatMap { hunk ->
            hunk.lines.filter { it.kind != DiffLineKind.NO_NEWLINE }.map { DiffCommentLine(hunk.id, it) }
        }

    /** What a finished range comments on; null while its other end is still to be picked. */
    val rangeTarget: DiffLineCommentTarget?
        get() {
            val range = rangeSelection?.takeIf { it.end != null && it.end != it.anchor } ?: return null
            val path = selectedFileDetail?.summary?.path ?: return null
            val all = commentLines
            // The file may have been read again since, and be shorter now.
            if (range.indices.first < 0 || range.indices.last > all.lastIndex) return null
            val lines = all.slice(range.indices).map { it.line }
            return DiffLineCommentTarget(path, lines.first(), lines, range.indices.first)
        }

    val filteredFiles: List<DiffFileSummaryItem>
        get() {
            val files = shownFiles
            val needle = searchQuery.trim().lowercase()
            return files.filter { file ->
                val passesReview = when (reviewFilter) {
                    DiffReviewFilter.ALL -> true
                    DiffReviewFilter.UNREVIEWED -> !file.reviewed
                    DiffReviewFilter.REVIEWED -> file.reviewed
                }
                if (!passesReview) return@filter false
                if (needle.isEmpty()) return@filter true
                file.path.lowercase().contains(needle) ||
                    (file.oldPath?.lowercase()?.contains(needle) == true) ||
                    file.syntaxHint.lowercase().contains(needle)
            }
        }

    val areAllHunksCollapsed: Boolean
        get() {
            val hunks = selectedFileDetail?.hunks ?: return false
            return hunks.isNotEmpty() && hunks.all { it.id in collapsedHunkIds }
        }
}

internal fun diffLinePrefix(kind: DiffLineKind): String = when (kind) {
    DiffLineKind.ADDITION -> "+"
    DiffLineKind.DELETION -> "-"
    DiffLineKind.CONTEXT -> " "
    DiffLineKind.NO_NEWLINE -> "\\"
}

object DiffClipboardFormatter {
    fun formatFile(detail: DiffFileDetail): String {
        val lines = mutableListOf<String>()
        val oldHeader = detail.summary.oldPath ?: detail.summary.path
        lines.add("--- a/$oldHeader")
        lines.add("+++ b/${detail.summary.path}")
        for (hunk in detail.hunks) {
            lines.add(formatHunk(hunk))
        }
        return lines.joinToString("\n")
    }

    fun formatHunk(hunk: DiffHunkItem): String {
        val out = mutableListOf(hunk.header)
        for (line in hunk.lines) {
            out.add("${diffLinePrefix(line.kind)}${line.content}")
        }
        return out.joinToString("\n")
    }
}

/**
 * Shared active review-comment target across `DiffViewerScreen` and `GoatRoute.ThreadReviewComment`
 * (mirrors RN `reviewCommentSelection.ts` `useReviewCommentTarget()`).
 */
data class ActiveReviewCommentSelection(
    val target: DiffLineCommentTarget? = null,
    val filePath: String? = null,
    val scopeTitle: String = "Working tree",
    val scopeId: String = "working-tree",
)

object ReviewCommentSelectionStore {
    private val current = AtomicReference<ActiveReviewCommentSelection?>(null)

    fun set(selection: ActiveReviewCommentSelection?) {
        current.set(selection)
    }

    fun get(): ActiveReviewCommentSelection? = current.get()

    fun clear() {
        current.set(null)
    }
}

/**
 * Formats line and header review comments in the canonical RN `<review_comment ...>` block format
 * (`apps/mobile/src/features/review/reviewCommentSelection.ts:formatReviewCommentContext`).
 */
object ReviewCommentFormatter {
    fun format(
        scopeId: String,
        scopeTitle: String,
        filePath: String?,
        target: DiffLineCommentTarget?,
        commentBody: String,
    ): String {
        val trimmed = commentBody.trim()
        val resolvedPath = target?.filePath?.takeIf { it.isNotBlank() }
            ?: filePath?.takeIf { it.isNotBlank() }
            ?: scopeTitle
        val rangeLabel = target?.rangeLabel ?: if (!filePath.isNullOrBlank()) "file" else "review"
        val startIdx = (target?.startIndex ?: target?.unifiedLineNumber ?: 0).coerceAtLeast(0)
        val endIdx = startIdx + (target?.lines?.size ?: 1) - 1
        val headerAttrs = buildString {
            append("<review_comment")
            append(" sectionId=\"").append(escapeAttr(scopeId)).append('"')
            append(" sectionTitle=\"").append(escapeAttr(scopeTitle)).append('"')
            append(" filePath=\"").append(escapeAttr(resolvedPath)).append('"')
            append(" startIndex=\"").append(startIdx).append('"')
            append(" endIndex=\"").append(endIdx).append('"')
            append(" rangeLabel=\"").append(escapeAttr(rangeLabel)).append('"')
            append(">")
        }
        if (target == null) {
            return "$headerAttrs\n$trimmed\n</review_comment>"
        }
        val oldLines = target.lines.mapNotNull { it.oldLine }
        val newLines = target.lines.mapNotNull { it.newLine }
        val hunkHeader = "@@ -${oldLines.firstOrNull() ?: 0},${oldLines.size} +${newLines.firstOrNull() ?: 0},${newLines.size} @@"
        val diffBlock = target.lines.joinToString("\n", prefix = "$hunkHeader\n") { "${diffLinePrefix(it.kind)}${it.content}" }
        val longestBacktickRun = Regex("`+").findAll(diffBlock).maxOfOrNull { it.value.length } ?: 0
        val fence = "`".repeat(maxOf(3, longestBacktickRun + 1))
        return buildString {
            append(headerAttrs).append('\n')
            append(trimmed).append('\n')
            append(fence).append("diff\n")
            append(diffBlock).append('\n')
            append(fence).append('\n')
            append("</review_comment>")
        }
    }

    private fun escapeAttr(value: String): String = value
        .replace("&", "&amp;")
        .replace("\"", "&quot;")
        .replace("<", "&lt;")
        .replace(">", "&gt;")
}
