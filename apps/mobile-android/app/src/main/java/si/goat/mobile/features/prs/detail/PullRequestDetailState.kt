package si.goat.mobile.features.prs.detail

import si.goat.mobile.features.prs.data.ChangeRequestTerminology
import si.goat.mobile.features.prs.data.PullRequestAction
import si.goat.mobile.features.prs.data.PullRequestActivity
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestForgeActionKind
import si.goat.mobile.features.prs.data.PullRequestLinkedThread
import si.goat.mobile.features.prs.data.PullRequestMergeMethod
import si.goat.mobile.features.prs.data.PullRequestPermissions
import si.goat.mobile.features.prs.data.PullRequestReactionContent
import si.goat.mobile.features.prs.data.PullRequestStack
import si.goat.mobile.features.prs.data.PullRequestTarget

enum class PullRequestDetailTab { OVERVIEW, GUIDE, ACTIVITY }

enum class PullRequestHeaderActionId {
    SUBMIT_REVIEW,
    ADD_COMMENT,
    EDIT_TITLE,
    EDIT_DESCRIPTION,
    MAINTAINER_EDITS,
    OPEN_ON_PROVIDER,
    COPY_LINK,
    SHARE,
    CLOSE_OR_REOPEN,
    DELETE_BRANCH,
}

data class PullRequestHeaderActionSpec(
    val id: PullRequestHeaderActionId,
    val title: String,
    val subtitle: String? = null,
    val overflowOnly: Boolean = false,
    val enabled: Boolean = true,
    val destructive: Boolean = false,
    val checked: Boolean? = null,
)

data class PullRequestConfirmation(
    val title: String,
    val message: String,
    val confirmLabel: String,
    val destructive: Boolean = false,
    val action: PullRequestAction,
    val mergeMethod: PullRequestMergeMethod? = null,
    /** The pull request as it was when a merge was asked for. A push can change the page while the question is open. */
    val seen: PullRequestDetail? = null,
)

data class PullRequestAlert(val title: String, val message: String)

/**
 * UI state for the PullRequest detail route (RN `PullRequestRouteScreen.tsx:1-790`).
 */
data class PullRequestDetailUiState(
    val target: PullRequestTarget,
    val environment: PullRequestEnvironment? = null,
    val detail: PullRequestDetail? = null,
    val activity: PullRequestActivity? = null,
    val stack: PullRequestStack? = null,
    val stackFresh: Boolean = false,
    val stackError: String? = null,
    val supportsStackActions: Boolean = false,
    val linkedThreads: List<PullRequestLinkedThread> = emptyList(),
    val linkedThreadsLoading: Boolean = false,
    val selectedTab: PullRequestDetailTab = PullRequestDetailTab.OVERVIEW,
    val refreshGeneration: Int = 0,
    val detailReadVersion: Int = 0,
    val isLoading: Boolean = true,
    val isRefreshing: Boolean = false,
    val errorMessage: String? = null,
    val isUnavailable: Boolean = false,
    val actionBusy: Boolean = false,
    val mergeBusy: Boolean = false,
    val selectedMergeMethod: PullRequestMergeMethod? = null,
    val maintainerEditsSaving: Boolean = false,
    val maintainerEditsChoice: MaintainerEditsChoice? = null,
    val descriptionDraft: DescriptionDraft? = null,
    val pendingReactionsSignature: String = "",
    val pendingReactions: Map<PullRequestReactionContent, Boolean> = emptyMap(),
    val pendingConfirmation: PullRequestConfirmation? = null,
    val pendingForgeAction: PullRequestForgeConfirmation? = null,
    val alert: PullRequestAlert? = null,
    /** Whether a new-thread draft route can draw (thread drafts belong to lane A3 and may be closed). */
    val canStartNewThread: Boolean = false,
) {
    val connected: Boolean get() = environment?.connected == true
    val guidesEnabled: Boolean get() = environment?.reviewGuidesEnabled == true
    val terminology: ChangeRequestTerminology get() = ChangeRequestTerminology.forProvider(detail?.provider)
    val permissions: PullRequestPermissions get() = PullRequestPermissions.of(environment, detail)
    val canAsk: Boolean get() = !connected || environment?.canOperate == true
    val canWatch: Boolean get() = environment?.canWatch == true

    /** RN offers "Start a new thread" when it may ask; here also only when that destination can open. */
    val canAskInNewThread: Boolean get() = canAsk && canStartNewThread

    /** Some agent task has somewhere to go: a linked thread, or a new thread that can open. */
    val agentReachable: Boolean get() = PullRequestAgentLogic.hasDestination(linkedThreads, PullRequestAgentTask.ASK, canAskInNewThread)

    /** [task] has somewhere to go (PullRequestAgentLogic.hasDestination). */
    fun agentReachableFor(task: PullRequestAgentTask): Boolean =
        PullRequestAgentLogic.hasDestination(linkedThreads, task, canAskInNewThread)

    /** [action] can run now: asking is allowed, the action applies, and its task has somewhere to go. */
    fun agentActionEnabled(action: PullRequestAgentActionItem): Boolean =
        canAsk && !action.disabled && agentReachableFor(action.task)

    /** RN PullRequestRouteScreen.tsx:413-415 (AndroidScreenHeader title/subtitle). */
    val headerTitle: String
        get() = if (connected || environment == null) "#${target.number}" else "#${target.number} \u00B7 Offline"

    val headerSubtitle: String get() = target.repository

    val effectiveDescriptionBody: String
        get() {
            val active = PullRequestEditingLogic.descriptionDraftInForce(
                descriptionDraft,
                detail?.url.orEmpty(),
                detailReadVersion,
            )
            return active?.body ?: detail?.body.orEmpty()
        }

    val descriptionPending: Boolean
        get() = PullRequestEditingLogic.descriptionDraftInForce(
            descriptionDraft,
            detail?.url.orEmpty(),
            detailReadVersion,
        ) != null

    val maintainerEditsValue: Boolean
        get() {
            val active = PullRequestEditingLogic.maintainerEditsInForce(
                maintainerEditsChoice,
                detail?.url.orEmpty(),
                detailReadVersion,
                maintainerEditsSaving,
            )
            return active?.value ?: (detail?.maintainerCanModify == true)
        }

    val maintainerEditsSubtitle: String
        get() = if (maintainerEditsSaving) {
            "Saving\u2026"
        } else {
            "Maintainers can push to this branch. If your fork has workflows, this can also give access to its secrets."
        }

    val stateAction: PullRequestAction?
        get() = PullRequestActionsLogic.stateAction(detail, permissions.canWrite, actionBusy)

    val showsDeleteBranch: Boolean
        get() = detail != null && PullRequestActionsLogic.canPerform(detail, PullRequestAction.DELETE_BRANCH)

    fun isActionAvailable(action: PullRequestAction): Boolean =
        detail != null && !actionBusy && permissions.canWrite && PullRequestActionsLogic.canPerform(detail, action)

    /** The head-bound actions this person can use now, for the rows of the overview and the Manage sheet. */
    val forgeActions: Set<PullRequestForgeActionKind>
        get() = if (detail == null || !permissions.canWrite) emptySet() else PullRequestForgeActionsLogic.available(detail)

    /** Builds Android header actions in exact RN order (PullRequestRouteScreen.tsx:418-510). */
    fun buildHeaderActions(
        canDrawReview: Boolean,
        canDrawEdit: Boolean,
    ): List<PullRequestHeaderActionSpec> {
        val pr = detail
        val perms = permissions
        val term = terminology
        return buildList {
            if (perms.verdicts.isNotEmpty() && canDrawReview) {
                add(PullRequestHeaderActionSpec(PullRequestHeaderActionId.SUBMIT_REVIEW, "Submit review"))
            }
            if (perms.canComment && canDrawReview) {
                add(PullRequestHeaderActionSpec(PullRequestHeaderActionId.ADD_COMMENT, "Add comment"))
            }
            if (perms.canEditChangeRequest && canDrawEdit) {
                add(
                    PullRequestHeaderActionSpec(
                        id = PullRequestHeaderActionId.EDIT_TITLE,
                        title = "Edit title",
                        overflowOnly = true,
                    ),
                )
                add(
                    PullRequestHeaderActionSpec(
                        id = PullRequestHeaderActionId.EDIT_DESCRIPTION,
                        title = "Edit description",
                        subtitle = if (descriptionPending) "Saving\u2026" else null,
                        enabled = !descriptionPending,
                        overflowOnly = true,
                    ),
                )
            }
            if (perms.canEditMaintainerEdits) {
                add(
                    PullRequestHeaderActionSpec(
                        id = PullRequestHeaderActionId.MAINTAINER_EDITS,
                        title = "Allow edits from maintainers",
                        subtitle = maintainerEditsSubtitle,
                        enabled = !maintainerEditsSaving,
                        checked = maintainerEditsValue,
                        overflowOnly = true,
                    ),
                )
            }
            if (pr != null) {
                add(
                    PullRequestHeaderActionSpec(
                        id = PullRequestHeaderActionId.OPEN_ON_PROVIDER,
                        title = PullRequestActionsLogic.openOnProviderLabel(pr.provider),
                    ),
                )
                add(
                    PullRequestHeaderActionSpec(
                        id = PullRequestHeaderActionId.COPY_LINK,
                        title = "Copy link",
                        overflowOnly = true,
                    ),
                )
                add(
                    PullRequestHeaderActionSpec(
                        id = PullRequestHeaderActionId.SHARE,
                        title = "Share\u2026",
                        overflowOnly = true,
                    ),
                )
            }
            stateAction?.let { action ->
                add(
                    PullRequestHeaderActionSpec(
                        id = PullRequestHeaderActionId.CLOSE_OR_REOPEN,
                        title = PullRequestActionsLogic.actionLabel(action, term),
                        destructive = action == PullRequestAction.CLOSE,
                        overflowOnly = true,
                    ),
                )
            }
            if (showsDeleteBranch && pr != null) {
                val subtitle = when {
                    actionBusy -> "Deleting\u2026"
                    connected -> pr.headBranch
                    else -> "Reconnect to delete this branch."
                }
                add(
                    PullRequestHeaderActionSpec(
                        id = PullRequestHeaderActionId.DELETE_BRANCH,
                        title = PullRequestActionsLogic.actionLabel(PullRequestAction.DELETE_BRANCH, term),
                        subtitle = subtitle,
                        enabled = isActionAvailable(PullRequestAction.DELETE_BRANCH),
                        destructive = true,
                        overflowOnly = true,
                    ),
                )
            }
        }
    }
}

/** Confirmation dialog copy builders matching RN usePullRequestAction.ts and PullRequestMergeControls.tsx. */
internal object PullRequestConfirmations {
    fun close(pr: PullRequestDetail): PullRequestConfirmation {
        val term = ChangeRequestTerminology.forProvider(pr.provider)
        val isMr = term.singular == "merge request"
        val title = PullRequestActionsLogic.actionLabel(PullRequestAction.CLOSE, term)
        return PullRequestConfirmation(
            title = title,
            message = if (isMr) {
                "Close this merge request without merging its changes?"
            } else {
                "Close this pull request without merging its changes?"
            },
            confirmLabel = title,
            destructive = true,
            action = PullRequestAction.CLOSE,
        )
    }

    fun reopen(pr: PullRequestDetail): PullRequestConfirmation {
        val term = ChangeRequestTerminology.forProvider(pr.provider)
        val title = PullRequestActionsLogic.actionLabel(PullRequestAction.REOPEN, term)
        return PullRequestConfirmation(
            title = title,
            message = "Reopen this ${term.singular}?",
            confirmLabel = title,
            action = PullRequestAction.REOPEN,
        )
    }

    fun revert(pr: PullRequestDetail): PullRequestConfirmation {
        val term = ChangeRequestTerminology.forProvider(pr.provider)
        val title = PullRequestActionsLogic.actionLabel(PullRequestAction.REVERT, term)
        return PullRequestConfirmation(
            title = title,
            message = "Open a new ${term.singular} that reverses these changes?",
            confirmLabel = title,
            action = PullRequestAction.REVERT,
        )
    }

    fun deleteBranch(pr: PullRequestDetail): PullRequestConfirmation {
        val term = ChangeRequestTerminology.forProvider(pr.provider)
        val title = PullRequestActionsLogic.actionLabel(PullRequestAction.DELETE_BRANCH, term)
        val repo = pr.headRepositoryNameWithOwner ?: pr.repository
        return PullRequestConfirmation(
            title = title,
            message = "Delete ${pr.headBranch} from $repo? Local branches and worktrees are not changed.",
            confirmLabel = title,
            destructive = true,
            action = PullRequestAction.DELETE_BRANCH,
        )
    }

    fun approveWorkflows(pr: PullRequestDetail): PullRequestConfirmation {
        val term = ChangeRequestTerminology.forProvider(pr.provider)
        return PullRequestConfirmation(
            title = "Approve workflows",
            message = "Allow this ${term.singular}'s workflows to run? Review the workflow changes first.",
            confirmLabel = "Approve workflows",
            action = PullRequestAction.APPROVE_WORKFLOWS,
        )
    }

    fun merge(
        state: PullRequestDetailUiState,
        action: PullRequestAction,
        method: PullRequestMergeMethod?,
    ): PullRequestConfirmation? {
        val pr = state.detail ?: return null
        val term = state.terminology
        val isMr = term.singular == "merge request"
        val methodLabel = method?.let(PullRequestActionsLogic::localizeMergeMethod) ?: "Merge"
        val scope = state.stack?.let { PullRequestStackLogic.mergeScope(it, pr.number, term) }
        val title = when (action) {
            PullRequestAction.MERGE -> if (scope != null && scope.layers.size > 1) {
                "Merge ${scope.layers.size} stack layers?"
            } else {
                "${PullRequestActionsLogic.actionLabel(PullRequestAction.MERGE, term)}?"
            }
            PullRequestAction.ENABLE_AUTO_MERGE -> "Enable auto-merge?"
            PullRequestAction.DISABLE_AUTO_MERGE -> "Disable auto-merge?"
            else -> return null
        }
        val message = when {
            action == PullRequestAction.MERGE && scope != null -> {
                val layersText = scope.layers.joinToString(" \u2192 ") { "#${it.number}" }
                "Merge $layersText into ${state.stack.base} using $methodLabel. Layers above #${pr.number} stay open."
            }
            action == PullRequestAction.ENABLE_AUTO_MERGE ->
                "Merge #${pr.number} using $methodLabel when its requirements are met. This may happen immediately."
            action == PullRequestAction.DISABLE_AUTO_MERGE ->
                if (isMr) "Stop the provider from automatically merging this merge request."
                else "Stop the provider from automatically merging this pull request."
            else -> "Merge #${pr.number} into ${pr.baseBranch} using $methodLabel."
        }
        val confirmLabel = when (action) {
            PullRequestAction.MERGE -> if (method != null) {
                if (scope != null && scope.layers.size > 1) {
                    "${PullRequestActionsLogic.mergeMethodTitle(method)} stack (${scope.layers.size})"
                } else {
                    PullRequestActionsLogic.mergeMethodTitle(method)
                }
            } else {
                "Merge"
            }
            PullRequestAction.ENABLE_AUTO_MERGE -> "Enable auto-merge"
            PullRequestAction.DISABLE_AUTO_MERGE -> "Disable auto-merge"
            else -> title
        }
        return PullRequestConfirmation(
            title = title,
            message = message,
            confirmLabel = confirmLabel,
            action = action,
            mergeMethod = method,
            seen = pr,
        )
    }
}
