package si.goat.mobile.features.prs.detail

import si.goat.mobile.features.prs.data.PullRequestAction
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestMergeMethod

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
