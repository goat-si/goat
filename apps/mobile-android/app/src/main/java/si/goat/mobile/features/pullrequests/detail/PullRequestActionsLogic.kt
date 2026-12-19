package si.goat.mobile.features.pullrequests.detail

import si.goat.mobile.features.pullrequests.data.ChangeRequestTerminology
import si.goat.mobile.features.pullrequests.data.PullRequestAction
import si.goat.mobile.features.pullrequests.data.PullRequestDetail
import si.goat.mobile.features.pullrequests.data.PullRequestMergeMethod
import si.goat.mobile.features.pullrequests.data.PullRequestMergeability
import si.goat.mobile.features.pullrequests.data.PullRequestState
import si.goat.mobile.features.pullrequests.data.PullRequestUpdateMethod

/**
 * Status of the primary merge SplitButton (RN pullRequestActions.ts:113-155).
 */
data class MergeControlStatus(
    val label: String,
    val final: Boolean = false,
    val action: PullRequestAction? = null,
    val autoMergePending: Boolean = false,
    val isConflicting: Boolean = false,
    val isDraft: Boolean = false,
    val isClosed: Boolean = false,
    val isMerged: Boolean = false,
)

/**
 * Pure Kotlin port of RN `features/pull-requests/pullRequestActions.ts`, `components/ui/statusLabels.ts`
 * (`localizeMergeMethod`), `pullRequestList.ts` (`pullRequestLabelColor`), and forge display labels from
 * `packages/goat2-client/src/forge-definitions`.
 */
object PullRequestActionsLogic {
    /** STATUS_ACTIONS (PullRequestStatusRows.tsx:41-47). */
    val STATUS_ACTIONS: List<PullRequestAction> = listOf(
        PullRequestAction.READY,
        PullRequestAction.DRAFT,
        PullRequestAction.CLOSE,
        PullRequestAction.REOPEN,
        PullRequestAction.REVERT,
    )

    /** localizeMergeMethod (components/ui/statusLabels.ts:318-334). */
    fun localizeMergeMethod(method: PullRequestMergeMethod): String = when (method) {
        PullRequestMergeMethod.SQUASH -> "Squash"
        PullRequestMergeMethod.MERGE -> "Merge"
        PullRequestMergeMethod.REBASE -> "Rebase"
        PullRequestMergeMethod.FAST_FORWARD -> "Fast-forward"
    }

    /** mergeMethodTitle (pullRequestActions.ts:44-58). */
    fun mergeMethodTitle(method: PullRequestMergeMethod): String = when (method) {
        PullRequestMergeMethod.SQUASH -> "Squash and merge"
        PullRequestMergeMethod.MERGE -> "Create a merge commit"
        PullRequestMergeMethod.REBASE -> "Rebase and merge"
        PullRequestMergeMethod.FAST_FORWARD -> "Fast-forward merge"
    }

    /** MERGE_METHODS descriptions (pullRequestActions.ts:31-42). */
    fun mergeMethodDescription(method: PullRequestMergeMethod): String = when (method) {
        PullRequestMergeMethod.SQUASH -> "Combine the commits into one commit."
        PullRequestMergeMethod.MERGE -> "Keep the commits and add a merge commit."
        PullRequestMergeMethod.REBASE -> "Add the commits without a merge commit."
        PullRequestMergeMethod.FAST_FORWARD -> "Add the commits as they are. Needs the branch to contain the base."
    }

    /** pullRequestActionLabel (pullRequestActions.ts:60-90). */
    fun actionLabel(action: PullRequestAction, terminology: ChangeRequestTerminology): String {
        val isMr = terminology.singular == "merge request"
        return when (action) {
            PullRequestAction.MERGE -> if (isMr) "Merge merge request" else "Merge pull request"
            PullRequestAction.READY -> "Mark ready for review"
            PullRequestAction.DRAFT -> "Convert to draft"
            PullRequestAction.CLOSE -> if (isMr) "Close merge request" else "Close pull request"
            PullRequestAction.REOPEN -> if (isMr) "Reopen merge request" else "Reopen pull request"
            PullRequestAction.UPDATE_BRANCH -> "Update branch"
            PullRequestAction.ENABLE_AUTO_MERGE -> "Enable auto-merge"
            PullRequestAction.DISABLE_AUTO_MERGE -> "Disable auto-merge"
            PullRequestAction.REVERT -> if (isMr) "Create revert merge request" else "Create revert pull request"
            PullRequestAction.DELETE_BRANCH -> "Delete branch"
            PullRequestAction.APPROVE_WORKFLOWS -> "Approve workflows"
        }
    }

    /** allowedMergeMethods (pullRequestActions.ts:171-173). */
    fun allowedMergeMethods(pr: PullRequestDetail): List<PullRequestMergeMethod> =
        pr.capabilities.mergeMethods.filter { it in pr.mergeMethodsAllowed }

    /** resolveMergeMethod (pullRequestActions.ts:175-186). */
    fun resolveMergeMethod(
        pr: PullRequestDetail,
        selected: PullRequestMergeMethod?,
        projectDefault: PullRequestMergeMethod?,
        lastUsed: PullRequestMergeMethod?,
    ): PullRequestMergeMethod? {
        val methods = allowedMergeMethods(pr)
        return listOf(selected, projectDefault, lastUsed, PullRequestMergeMethod.SQUASH)
            .firstOrNull { it != null && it in methods }
            ?: methods.firstOrNull()
    }

    /** allowedUpdateMethods (pullRequestActions.ts:188-192). */
    fun allowedUpdateMethods(pr: PullRequestDetail): List<PullRequestUpdateMethod> {
        val allowed = pr.viewerPermissions.updateMethods.orEmpty()
        return pr.capabilities.updateMethods.filter { it in allowed }
    }

    /** canPerformPullRequestAction (pullRequestActions.ts:194-220). */
    fun canPerform(pr: PullRequestDetail, action: PullRequestAction): Boolean {
        if (action !in pr.capabilities.actions || action !in pr.viewerPermissions.actions) return false
        if (action == PullRequestAction.REOPEN) return pr.state == PullRequestState.CLOSED
        if (action == PullRequestAction.REVERT) return pr.state == PullRequestState.MERGED
        if (action == PullRequestAction.DELETE_BRANCH) {
            return pr.state != PullRequestState.OPEN && pr.capabilities.deleteBranch
        }
        if (pr.state != PullRequestState.OPEN) return false
        return when (action) {
            PullRequestAction.UPDATE_BRANCH -> allowedUpdateMethods(pr).isNotEmpty()
            PullRequestAction.APPROVE_WORKFLOWS -> (pr.workflowApprovalsRequired ?: 0) > 0
            PullRequestAction.READY -> pr.isDraft
            PullRequestAction.DRAFT -> !pr.isDraft
            PullRequestAction.MERGE ->
                !pr.isDraft &&
                    pr.mergeability != PullRequestMergeability.CONFLICTING &&
                    allowedMergeMethods(pr).isNotEmpty()
            PullRequestAction.ENABLE_AUTO_MERGE ->
                !pr.isDraft &&
                    pr.autoMergeEnabled == false &&
                    allowedMergeMethods(pr).isNotEmpty()
            PullRequestAction.DISABLE_AUTO_MERGE -> pr.autoMergeEnabled == true
            else -> true
        }
    }

    /** pullRequestStateAction (pullRequestActions.ts:222-230). */
    fun stateAction(pr: PullRequestDetail?, canWrite: Boolean, busy: Boolean): PullRequestAction? {
        if (pr == null || !canWrite || busy) return null
        if (canPerform(pr, PullRequestAction.CLOSE)) return PullRequestAction.CLOSE
        return if (canPerform(pr, PullRequestAction.REOPEN)) PullRequestAction.REOPEN else null
    }

    /** canExecuteImmediateMerge (pullRequestActions.ts:106-111). */
    fun canExecuteImmediateMerge(pr: PullRequestDetail, canMerge: Boolean): Boolean =
        canMerge && pr.autoMergeEnabled != true

    /** mergeControlStatus (pullRequestActions.ts:113-155). */
    fun mergeControlStatus(
        pr: PullRequestDetail,
        actionAvailable: Boolean,
        checkingStack: Boolean,
        busy: Boolean,
        terminology: ChangeRequestTerminology,
    ): MergeControlStatus? {
        val action = when {
            pr.state == PullRequestState.CLOSED -> PullRequestAction.REOPEN
            pr.state == PullRequestState.OPEN && pr.isDraft -> PullRequestAction.READY
            else -> null
        }
        if (action != null && actionAvailable) {
            return MergeControlStatus(
                label = actionLabel(action, terminology),
                final = action == PullRequestAction.REOPEN,
                action = action,
            )
        }
        if (pr.state == PullRequestState.MERGED) {
            return MergeControlStatus(label = "Merged", final = true, isMerged = true)
        }
        if (pr.state == PullRequestState.CLOSED) {
            return MergeControlStatus(label = "Closed", final = true, isClosed = true)
        }
        if (pr.isDraft) {
            return MergeControlStatus(label = "Draft", isDraft = true)
        }
        if (pr.mergeability == PullRequestMergeability.CONFLICTING) {
            return MergeControlStatus(label = "Resolve conflicts to merge", isConflicting = true)
        }
        if (pr.autoMergeEnabled == true) {
            val label = pr.autoMergeMethod?.let { "Auto-merge pending (${localizeMergeMethod(it)})" }
                ?: "Auto-merge pending"
            return MergeControlStatus(label = label, autoMergePending = true)
        }
        return if (checkingStack && !busy) {
            MergeControlStatus(label = "Checking stack\u2026")
        } else {
            null
        }
    }

    /** mergeUnavailableReason (pullRequestActions.ts:232-261). */
    fun mergeUnavailableReason(
        pr: PullRequestDetail,
        connectionAllowsWrites: Boolean,
        terminology: ChangeRequestTerminology,
    ): String? {
        val isMr = terminology.singular == "merge request"
        if (pr.state == PullRequestState.MERGED) {
            return if (isMr) "This merge request has been merged." else "This pull request has been merged."
        }
        if (pr.state == PullRequestState.CLOSED) {
            return if (isMr) "Reopen this merge request before merging." else "Reopen this pull request before merging."
        }
        if (!connectionAllowsWrites) return "This environment connection is read-only."
        if (PullRequestAction.MERGE !in pr.capabilities.actions) {
            return "This provider does not support merging here."
        }
        if (PullRequestAction.MERGE !in pr.viewerPermissions.actions) {
            return if (isMr) "Your account cannot merge this merge request." else "Your account cannot merge this pull request."
        }
        if (pr.isDraft) return "Mark this draft ready for review before merging."
        if (pr.mergeability == PullRequestMergeability.CONFLICTING) {
            return "Resolve the branch conflicts before merging."
        }
        if (allowedMergeMethods(pr).isEmpty()) {
            return "This repository has no available merge methods."
        }
        return null
    }

    /** mergeSummary (pullRequestActions.ts:263-286). */
    fun mergeSummary(
        pr: PullRequestDetail,
        connectionAllowsWrites: Boolean,
        terminology: ChangeRequestTerminology,
    ): String {
        if (pr.state == PullRequestState.MERGED) return "Merged"
        if (pr.state == PullRequestState.CLOSED) return "Closed"
        if (pr.isDraft) return "Draft"
        if (pr.mergeability == PullRequestMergeability.CONFLICTING) return "Has conflicts"
        if (!connectionAllowsWrites) return "Read-only connection"
        val allowed = allowedMergeMethods(pr)
        val method = pr.autoMergeMethod
            ?: if (PullRequestMergeMethod.SQUASH in allowed) PullRequestMergeMethod.SQUASH else allowed.firstOrNull()
        val methodLabel = method?.let(::localizeMergeMethod) ?: "Merge"
        if (pr.autoMergeEnabled == true) return "$methodLabel \u00B7 auto-merge on"
        if (mergeUnavailableReason(pr, connectionAllowsWrites, terminology) != null) return "Unavailable"
        return if (pr.autoMergeEnabled == false) "$methodLabel \u00B7 auto-merge off" else methodLabel
    }

    /** Forge display labels (packages/goat2-client/src/forge-definitions). */
    fun providerDisplayLabel(provider: String): String = when (provider) {
        "github" -> "GitHub"
        "gitlab" -> "GitLab"
        "bitbucket" -> "Bitbucket"
        "gitcafe" -> "GitCafe"
        "cursor-origin" -> "Cursor Origin"
        "forgejo" -> "Forgejo"
        "azure-devops" -> "Azure DevOps"
        else -> "source control"
    }

    /** openOnProviderLabel (pullRequestActions.ts:288-291). */
    fun openOnProviderLabel(provider: String): String = "Open on ${providerDisplayLabel(provider)}"

    /** changeRequestChecksUrl (forge-definitions/github/definition.ts:115). */
    fun checksUrl(provider: String, changeRequestUrl: String): String =
        if (provider == "github") "${changeRequestUrl.trimEnd('/')}/checks" else changeRequestUrl

    /** pullRequestLabelColor (pullRequestList.ts:608-611). Returns 0xFFRRGGBB or null. */
    fun parseLabelColorArgb(color: String?): Int? {
        val hex = color?.removePrefix("#") ?: return null
        if (hex.length != 6 || !hex.all { it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' }) return null
        val rgb = hex.toIntOrNull(16) ?: return null
        return (0xFF shl 24) or rgb
    }
}
