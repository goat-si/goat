package si.goat.mobile.features.pullrequests.files

import si.goat.mobile.features.pullrequests.data.ChangeRequestTerminology
import si.goat.mobile.features.pullrequests.data.PendingReviewComment
import si.goat.mobile.features.pullrequests.data.PullRequestActivity
import si.goat.mobile.features.pullrequests.data.PullRequestDetail
import si.goat.mobile.features.pullrequests.data.PullRequestEnvironment
import si.goat.mobile.features.pullrequests.data.PullRequestFileViewedState
import si.goat.mobile.features.pullrequests.data.PullRequestPermissions
import si.goat.mobile.features.pullrequests.data.PullRequestReviewPosition
import si.goat.mobile.features.pullrequests.data.PullRequestTarget

/** Payload needed to open `PullRequestInlineComment` for a selected diff line. */
data class InlineCommentRequest(
    val path: String,
    val oldPath: String?,
    val position: PullRequestReviewPosition,
    val headSha: String,
    val code: String,
    val draftId: String?,
)

/**
 * UI state for `PullRequestFile` (PullRequestRouteScreen.tsx:791-1334).
 */
data class PullRequestFileDiffUiState(
    val target: PullRequestTarget,
    val commit: String? = null,
    val requestedPath: String = "",
    val focusLine: Int? = null,
    val environment: PullRequestEnvironment? = null,
    val detail: PullRequestDetail? = null,
    val activity: PullRequestActivity? = null,
    val terminology: ChangeRequestTerminology = ChangeRequestTerminology.UNKNOWN,
    val permissions: PullRequestPermissions = PullRequestPermissions.of(null, null),
    val diffHeadSha: String? = null,
    val staleDiff: Boolean = false,
    val replacingDraftId: String? = null,
    val rawParsed: PullRequestParsedDiff = PullRequestParsedDiff.Empty,
    val parsed: PullRequestParsedDiff = PullRequestParsedDiff.Empty,
    val rows: List<PullRequestDiffRow> = emptyList(),
    val hideTestFiles: Boolean = false,
    val hiddenTestFileCount: Int = 0,
    val wordWrap: Boolean = false,
    val isLoadingDetail: Boolean = true,
    val isLoadingDiff: Boolean = true,
    val isLoadingMore: Boolean = false,
    val isRefreshing: Boolean = false,
    val diffError: String? = null,
    val diffUnavailableMessage: String? = null,
    val nextCursor: String? = null,
    val selectedRowId: String? = null,
    val collapsedFileIds: Set<String> = emptySet(),
    val visibleFileId: String? = null,
    val viewedSupported: Boolean = false,
    val canToggleViewed: Boolean = false,
    val serverViewed: Map<String, PullRequestFileViewedState> = emptyMap(),
    val viewedOverlay: Map<String, Boolean> = emptyMap(),
    val viewedLoaded: Boolean = false,
    val viewedError: String? = null,
    val commitViewedPaths: Set<String> = emptySet(),
    val pendingDraftComments: List<PendingReviewComment> = emptyList(),
    val withheldRefetching: Boolean = false,
) {
    val title: String get() = if (commit != null) "Commit changes" else "Changes"

    val files: List<PullRequestDiffFile>
        get() = (parsed as? PullRequestParsedDiff.Files)?.files.orEmpty()

    val targetFile: PullRequestDiffFile?
        get() {
            val allRaw = (rawParsed as? PullRequestParsedDiff.Files)?.files.orEmpty()
            val requested = allRaw.firstOrNull { it.path == requestedPath }
            return files.firstOrNull { it.path == requestedPath }
                ?: if (requestedPath.isEmpty() || requested != null) files.firstOrNull() else null
        }

    val visibleFile: PullRequestDiffFile?
        get() = files.firstOrNull { it.id == visibleFileId } ?: targetFile

    val seekingFile: Boolean
        get() = targetFile == null && nextCursor != null

    val showInitialLoader: Boolean
        get() = (isLoadingDiff && rows.isEmpty()) || (seekingFile && diffError == null)

    val canCommentOnDiff: Boolean
        get() = permissions.canInlineComment &&
            commit == null &&
            !staleDiff &&
            !isLoadingDetail &&
            !isLoadingDiff &&
            !withheldRefetching &&
            diffError == null

    val lineCommentLabel: String
        get() = if (replacingDraftId != null) "Move draft to this line" else "Add review comment"

    val selectedRow: PullRequestDiffRow.Line?
        get() = rows.firstOrNull { it.id == selectedRowId } as? PullRequestDiffRow.Line

    val selectedFile: PullRequestDiffFile?
        get() {
            val row = selectedRow ?: return null
            return files.firstOrNull { it.id == row.fileId }
        }

    val canToggleFileViewedControl: Boolean
        get() = commit != null || canToggleViewed

    fun isFileViewed(path: String): Boolean =
        if (commit != null) {
            path in commitViewedPaths
        } else if (!viewedSupported) {
            false
        } else {
            viewedOverlay[path] ?: (serverViewed[path] == PullRequestFileViewedState.VIEWED)
        }

    /** Header subtitle (PullRequestRouteScreen.tsx:1058-1067). */
    val headerSubtitle: String
        get() {
            val fileCountLabel = if (files.size == 1) "1 file" else "${files.size} files"
            val hiddenLabel = if (hideTestFiles && hiddenTestFileCount > 0) {
                if (hiddenTestFileCount == 1) "1 test hidden" else "$hiddenTestFileCount tests hidden"
            } else {
                null
            }
            val base = "${commit?.take(7) ?: "#${target.number}"} · $fileCountLabel"
            return if (hiddenLabel != null) "$base · $hiddenLabel" else base
        }

    val truncatedNotice: String?
        get() = (parsed as? PullRequestParsedDiff.Files)?.notice

    val pendingReviewCount: Int
        get() = if (permissions.verdicts.isNotEmpty()) pendingDraftComments.size else 0
}
