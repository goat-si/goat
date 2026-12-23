package si.goat.mobile.features.prs.detail

import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.prs.data.PullRequestAction
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestMergeMethod
import si.goat.mobile.features.prs.data.PullRequestTarget

/**
 * The head this phone saw, for the only action that may carry one. GitHub and GitLab refuse auto-merge with a head, a GitHub
 * merge queue refuses a merge with one (actions_v1.rs), and the computer refuses one for a method its provider does not list
 * in expectedHeadMergeMethods (pr_writes_authorization.rs).
 */
internal fun mergeHeadSha(pr: PullRequestDetail, action: PullRequestAction, method: PullRequestMergeMethod?): String? =
    pr.headSha?.takeIf {
        action == PullRequestAction.MERGE && it.isNotBlank() && pr.mergeQueue?.enabled != true &&
            method in pr.capabilities.expectedHeadMergeMethods
    }

/**
 * A merge that names no commit takes whatever the branch holds by then. So does a merge queue, and auto-merge, which merges at once
 * when the pull request is ready. Commits that come after the person agreed are part of those two.
 */
internal fun mergesWithoutHead(pr: PullRequestDetail, action: PullRequestAction, method: PullRequestMergeMethod?): Boolean =
    action == PullRequestAction.ENABLE_AUTO_MERGE || action == PullRequestAction.MERGE && mergeHeadSha(pr, action, method) == null

/** False when the branch still ends where [seen] did. A forge that names no head at all says nothing about that. */
internal fun hasNewHead(seen: PullRequestDetail, now: PullRequestDetail): Boolean = now.headSha.orEmpty() != seen.headSha.orEmpty()

/** Reads the pull request again before a merge that names no commit. Null when it is still the one on screen, or names its commit. */
internal suspend fun newCommitProblem(
    coreClient: GoatCoreClient, target: PullRequestTarget, seen: PullRequestDetail, action: PullRequestAction, method: PullRequestMergeMethod?,
): PullRequestAlert? {
    if (!mergesWithoutHead(seen, action, method)) return null
    fun unchecked(reason: String) = PullRequestAlert("Couldn't complete the merge action", reason.ifBlank { "Try again." })
    // Otherwise the computer may answer from its cache, which does not know a new commit.
    val refreshed = coreClient.invalidatePullRequests(target.environmentId, target.ref)
    if (refreshed is CoreValueResult.Failure) return unchecked(refreshed.message)
    return when (val now = coreClient.loadPullRequestDetail(target.ref)) {
        is CoreValueResult.Failure -> unchecked(now.message)
        is CoreValueResult.Success -> if (!hasNewHead(seen, now.value)) null
        else PullRequestAlert("New commits arrived", "Nothing was merged. Check the new commits, then merge again.")
    }
}
