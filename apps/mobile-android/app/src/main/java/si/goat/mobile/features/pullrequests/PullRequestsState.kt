package si.goat.mobile.features.pullrequests

import si.goat.mobile.core.PrCheckConclusion
import si.goat.mobile.core.PrCheckRollupItem
import si.goat.mobile.core.PrCheckRollupState
import si.goat.mobile.core.PrCheckStatus
import si.goat.mobile.core.PrDetailItem
import si.goat.mobile.core.PrFilter
import si.goat.mobile.core.PrMergeMethod
import si.goat.mobile.core.PrMergeableState
import si.goat.mobile.core.PrSnapshot
import si.goat.mobile.core.PrState

sealed interface PullRequestsLoadState {
    data object Idle : PullRequestsLoadState
    data object Loading : PullRequestsLoadState
    data class Loaded(val snapshot: PrSnapshot) : PullRequestsLoadState
    data class Failed(val message: String) : PullRequestsLoadState
}

sealed interface PullRequestDetailLoadState {
    data object Idle : PullRequestDetailLoadState
    data object Loading : PullRequestDetailLoadState
    data class Loaded(val detail: PrDetailItem) : PullRequestDetailLoadState
    data class Failed(val message: String) : PullRequestDetailLoadState
}

enum class PrStateFilterOption(val label: String, val prState: PrState?) {
    ALL("All", null),
    OPEN("Open", PrState.OPEN),
    DRAFT("Draft", PrState.DRAFT),
    MERGED("Merged", PrState.MERGED),
    CLOSED("Closed", PrState.CLOSED),
}

enum class PrFeedbackTone {
    INFO,
    WARNING,
    DANGER,
}

fun humanizeCheckLabel(
    status: PrCheckStatus,
    conclusion: PrCheckConclusion,
): String = when (status) {
    PrCheckStatus.QUEUED -> "Queued"
    PrCheckStatus.IN_PROGRESS -> "In progress"
    PrCheckStatus.COMPLETED -> when (conclusion) {
        PrCheckConclusion.SUCCESS -> "Passed"
        PrCheckConclusion.FAILURE -> "Failed"
        PrCheckConclusion.TIMED_OUT -> "Timed out"
        PrCheckConclusion.ACTION_REQUIRED -> "Action required"
        PrCheckConclusion.CANCELLED -> "Cancelled"
        PrCheckConclusion.SKIPPED -> "Skipped"
        PrCheckConclusion.NEUTRAL -> "Neutral"
        PrCheckConclusion.PENDING -> "Pending"
    }
}

fun humanizeMergeableLabel(
    state: PrState,
    mergeable: PrMergeableState,
): String? = when (state) {
    PrState.MERGED, PrState.CLOSED -> null
    PrState.DRAFT -> if (mergeable == PrMergeableState.CONFLICTING) "Has conflicts" else null
    PrState.OPEN -> mergeable.label
}

/**
 * Reports actual check conclusion counts (never mislabeling skipped or neutral checks as passed
 * when `PrCheckRollupState.PASSING` includes non-blocking skipped/neutral runs).
 */
fun humanizeRollupSummary(rollup: PrCheckRollupItem): String = when (rollup.state) {
    PrCheckRollupState.EMPTY -> "No checks"
    PrCheckRollupState.PASSING -> {
        if (rollup.passed == rollup.total && rollup.total > 0) {
            if (rollup.total == 1) "1 check passed" else "All ${rollup.passed} passed"
        } else {
            val parts = buildList {
                if (rollup.passed > 0) add("${rollup.passed} passed")
                if (rollup.skipped > 0) add("${rollup.skipped} skipped")
                if (rollup.neutral > 0) add("${rollup.neutral} neutral")
            }
            if (parts.isEmpty()) "No checks" else parts.joinToString(" · ")
        }
    }
    PrCheckRollupState.FAILING -> {
        val base = "${rollup.failed} of ${rollup.total} failed"
        if (rollup.pending > 0) "$base · ${rollup.pending} running" else base
    }
    PrCheckRollupState.PENDING -> "${rollup.passed}/${rollup.total} passed · ${rollup.pending} running"
    PrCheckRollupState.CANCELLED -> "${rollup.cancelled} cancelled"
}

sealed interface PendingPrConfirmation {
    val prId: String
    val number: Long
    val headSha: String
    val title: String
    val confirmButtonTitle: String
    val isDestructive: Boolean

    val shortSha: String
        get() = headSha.take(7)

    data class Merge(
        override val prId: String,
        override val number: Long,
        override val headSha: String,
        val method: PrMergeMethod,
    ) : PendingPrConfirmation {
        override val title: String = "${method.label} merge PR #$number?"
        override val confirmButtonTitle: String = "Confirm ${method.label} Merge"
        override val isDestructive: Boolean = false
    }

    data class Approve(
        override val prId: String,
        override val number: Long,
        override val headSha: String,
    ) : PendingPrConfirmation {
        override val title: String = "Approve PR #$number?"
        override val confirmButtonTitle: String = "Confirm Approve"
        override val isDestructive: Boolean = false
    }

    data class RequestChanges(
        override val prId: String,
        override val number: Long,
        override val headSha: String,
        val body: String,
    ) : PendingPrConfirmation {
        override val title: String = "Request changes on PR #$number?"
        override val confirmButtonTitle: String = "Submit Changes Requested"
        override val isDestructive: Boolean = true
    }

    data class Close(
        override val prId: String,
        override val number: Long,
        override val headSha: String,
    ) : PendingPrConfirmation {
        override val title: String = "Close PR #$number?"
        override val confirmButtonTitle: String = "Confirm Close"
        override val isDestructive: Boolean = true
    }

    data class Reopen(
        override val prId: String,
        override val number: Long,
        override val headSha: String,
    ) : PendingPrConfirmation {
        override val title: String = "Reopen PR #$number?"
        override val confirmButtonTitle: String = "Confirm Reopen"
        override val isDestructive: Boolean = false
    }
}

data class PullRequestsUiState(
    val stateFilter: PrStateFilterOption = PrStateFilterOption.ALL,
    val watchedOnly: Boolean = false,
    val searchQuery: String = "",
    val selectedPrId: String? = null,
    val selectedMergeMethod: PrMergeMethod = PrMergeMethod.SQUASH,
    val reviewFeedbackDraft: String = "",
    val pendingConfirmation: PendingPrConfirmation? = null,
    val listState: PullRequestsLoadState = PullRequestsLoadState.Idle,
    val detailState: PullRequestDetailLoadState = PullRequestDetailLoadState.Idle,
    val isPerformingAction: Boolean = false,
    val actionMessage: String? = null,
    val actionMessageTone: PrFeedbackTone = PrFeedbackTone.INFO,
    val actionMessagePrId: String? = null,
) {
    val snapshot: PrSnapshot?
        get() = (listState as? PullRequestsLoadState.Loaded)?.snapshot

    val activeDetail: PrDetailItem?
        get() = (detailState as? PullRequestDetailLoadState.Loaded)?.detail

    /** Detail feedback scoped to the currently open PR so late notifications for PR A never bleed into PR B. */
    val visibleDetailActionMessage: String?
        get() = actionMessage?.takeIf { actionMessagePrId == null || actionMessagePrId == selectedPrId }

    val currentFilter: PrFilter
        get() = PrFilter(
            state = stateFilter.prState,
            repo = null,
            watchedOnly = watchedOnly,
            searchQuery = searchQuery.trim().ifEmpty { null },
        )
}
