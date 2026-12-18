package si.goat.mobile.features.diffviewer

import si.goat.mobile.core.DiffFileDetail
import si.goat.mobile.core.DiffFileSummaryItem
import si.goat.mobile.core.DiffHunkItem
import si.goat.mobile.core.DiffLineKind
import si.goat.mobile.core.DiffScope
import si.goat.mobile.core.DiffSnapshot
import si.goat.mobile.core.PrReviewCommentItem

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

data class DiffViewerUiState(
    val selectedScope: DiffScope = DiffScope.WORKING_TREE,
    val searchQuery: String = "",
    val reviewFilter: DiffReviewFilter = DiffReviewFilter.ALL,
    val selectedFilePath: String? = null,
    val collapsedHunkIds: Set<String> = emptySet(),
    val snapshotState: DiffViewerLoadState = DiffViewerLoadState.Idle,
    val fileState: DiffFileLoadState = DiffFileLoadState.Idle,
    val reviewComments: List<PrReviewCommentItem> = emptyList(),
    val actionBannerMessage: String? = null,
    val lastCopiedText: String? = null,
) {
    val snapshot: DiffSnapshot?
        get() = (snapshotState as? DiffViewerLoadState.Loaded)?.snapshot

    val selectedFileDetail: DiffFileDetail?
        get() = (fileState as? DiffFileLoadState.Loaded)?.detail

    val filteredFiles: List<DiffFileSummaryItem>
        get() {
            val files = snapshot?.files ?: return emptyList()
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
            val prefix = when (line.kind) {
                DiffLineKind.ADDITION -> "+"
                DiffLineKind.DELETION -> "-"
                DiffLineKind.CONTEXT -> " "
                DiffLineKind.NO_NEWLINE -> "\\"
            }
            out.add("$prefix${line.content}")
        }
        return out.joinToString("\n")
    }
}
