package si.goat.mobile.features.pullrequests

import si.goat.mobile.core.PrDetailItem
import si.goat.mobile.core.PrFilter
import si.goat.mobile.core.PrMergeMethod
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
) {
    val snapshot: PrSnapshot?
        get() = (listState as? PullRequestsLoadState.Loaded)?.snapshot

    val activeDetail: PrDetailItem?
        get() = (detailState as? PullRequestDetailLoadState.Loaded)?.detail

    val currentFilter: PrFilter
        get() = PrFilter(
            state = stateFilter.prState,
            repo = null,
            watchedOnly = watchedOnly,
            searchQuery = searchQuery.trim().ifEmpty { null },
        )
}
