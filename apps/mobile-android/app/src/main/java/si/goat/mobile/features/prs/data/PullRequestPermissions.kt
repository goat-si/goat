package si.goat.mobile.features.prs.data

/**
 * usePullRequestPermissions (apps/mobile/src/features/pull-requests/usePullRequestPermissions.ts) as a pure function.
 * Every pull request write needs AuthSourceControlWriteScope ([PullRequestEnvironment.canWriteSourceControl]) and a
 * connected environment. Editing rules are packages/goat2-client/src/shared/pullRequestEditing.ts and reactions are
 * pullRequestReactions.ts:canReactPullRequestComment.
 */
data class PullRequestPermissions(
    val connected: Boolean,
    val canInlineComment: Boolean,
    val canReply: Boolean,
    val canResolve: Boolean,
    val canWrite: Boolean,
    val canEditChangeRequest: Boolean,
    val canEditMaintainerEdits: Boolean,
    val canReact: Boolean,
    val canComment: Boolean,
    val verdicts: List<PullRequestReviewVerdict>,
    private val detail: PullRequestDetail?,
    private val writable: Boolean,
    /** Which review can be dismissed is up to [canDismissReview]. */
    private val canDismissReviews: Boolean = false,
) {
    /** Only a verdict can be dismissed (WEB PullRequestTimelineTab.tsx). */
    fun canDismissReview(comment: PullRequestComment): Boolean =
        canDismissReviews && comment.kind == PullRequestCommentKind.REVIEW &&
            PullRequestStatus.normalizedReviewState(comment.reviewState?.trim()) in setOf("APPROVED", "CHANGES_REQUESTED")

    fun canEditComment(author: PullRequestActor?, canEdit: Boolean?, kind: PullRequestCommentKind): Boolean =
        writable && detail != null && canEditComment(detail, author, canEdit, kind)

    fun canReactComment(kind: PullRequestCommentKind): Boolean =
        writable && detail != null && canReactComment(detail, kind)

    companion object {
        fun of(environment: PullRequestEnvironment?, pr: PullRequestDetail?): PullRequestPermissions {
            val connected = environment?.connected == true
            val writable = connected && environment?.canWriteSourceControl == true
            val open = pr?.state == PullRequestState.OPEN
            val review = pr?.capabilities?.review
            val allowed = pr?.viewerPermissions
            return PullRequestPermissions(
                connected = connected,
                canInlineComment = writable && open && review?.inlineComment == true && allowed?.comment == true &&
                    review.verdicts.any { it in allowed.verdicts },
                canReply = writable && review?.reply == true && allowed?.comment == true,
                canResolve = writable && review?.resolve == true && allowed?.resolve == true,
                canWrite = writable,
                canEditChangeRequest = writable && pr != null && canEditChangeRequest(pr),
                canEditMaintainerEdits = writable && pr != null && canEditMaintainerEdits(pr),
                canReact = writable && pr?.capabilities?.reactions == true,
                canComment = writable && pr?.capabilities?.comment == true && allowed?.comment == true,
                verdicts = if (writable && open && review != null && allowed != null) {
                    review.verdicts.filter { it in allowed.verdicts }
                } else {
                    emptyList()
                },
                detail = pr,
                writable = writable,
                canDismissReviews = writable && allowed?.requestReviewers == true &&
                    PullRequestForgeActionKind.DISMISS_REVIEW in pr.capabilities.forgeActions &&
                    PullRequestForgeActionKind.DISMISS_REVIEW in allowed.forgeActions,
            )
        }

        private fun sameLogin(one: String?, other: String?): Boolean =
            one != null && other != null && one.trim().equals(other.trim(), ignoreCase = true)

        /** canEditPullRequestChangeRequest (pullRequestEditing.ts). */
        fun canEditChangeRequest(pr: PullRequestDetail): Boolean {
            if (pr.capabilities.edit?.changeRequest != true) return false
            pr.viewerPermissions.editChangeRequest?.let { return it }
            return sameLogin(pr.viewer, pr.author?.login) || PullRequestAction.MERGE in pr.viewerPermissions.actions
        }

        /** canEditPullRequestMaintainerEdits (pullRequestEditing.ts). */
        fun canEditMaintainerEdits(pr: PullRequestDetail): Boolean =
            pr.state == PullRequestState.OPEN && pr.capabilities.edit?.maintainerEdits == true &&
                pr.viewerPermissions.maintainerEdits == true && pr.maintainerCanModify != null

        /** canEditPullRequestComment (pullRequestEditing.ts): review summaries cannot be rewritten. */
        fun canEditComment(pr: PullRequestDetail, author: PullRequestActor?, canEdit: Boolean?, kind: PullRequestCommentKind): Boolean {
            if (pr.capabilities.edit?.comment != true) return false
            if (kind == PullRequestCommentKind.REVIEW) return false
            canEdit?.let { return it }
            return sameLogin(pr.viewer, author?.login)
        }

        /** canReactPullRequestComment (pullRequestReactions.ts). */
        fun canReactComment(pr: PullRequestDetail, kind: PullRequestCommentKind): Boolean =
            pr.capabilities.reactions && !(pr.provider == "gitcafe" && kind == PullRequestCommentKind.REVIEW)
    }
}
