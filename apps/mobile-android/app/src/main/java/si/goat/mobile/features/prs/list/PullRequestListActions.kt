package si.goat.mobile.features.prs.list

import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.data.ChangeRequestTerminology
import si.goat.mobile.features.prs.data.PullRequestAction
import si.goat.mobile.features.prs.data.PullRequestActionInput
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestEnvironment
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestState

/** Empty/offline/error state modeled 1:1 on `PullRequestsScreen.tsx:438-466`. */
data class PullRequestListEmptyState(
    val title: String,
    val detail: String,
    /** The list could not be read, so asking again can help. */
    val canRetry: Boolean = false,
)

/** Quick action row in a PR row's long-press context menu (`usePullRequestListActions.ts:169-216`). */
data class PullRequestRowQuickAction(
    val id: String,
    val title: String,
    val destructive: Boolean = false,
)

/**
 * Pure and suspending helpers extracted from `usePullRequestListActions.ts` and
 * `PullRequestsScreen.tsx` empty-state classification.
 */
object PullRequestListActions {
    const val ACTION_OPEN = "open"
    const val ACTION_REQUEST_REVIEW = "request-review"
    const val ACTION_READY = "ready"
    const val ACTION_DRAFT = "draft"
    const val ACTION_CLOSE = "close"
    const val ACTION_REOPEN = "reopen"
    const val ACTION_SHARE = "share"
    const val ACTION_COPY = "copy"
    const val ACTION_PROVIDER = "provider"

    /**
     * Long-press quick actions (`usePullRequestListActions.ts:169-216`).
     * Exposes NO watch toggle (audit row U5-18).
     */
    fun quickActionsFor(
        item: EnvironmentPullRequestListEntry,
        environments: List<PullRequestEnvironment>,
        canOpenDetail: Boolean,
        canOpenReviewers: Boolean,
    ): List<PullRequestRowQuickAction> {
        val entry = item.entry
        val env = environments.firstOrNull { it.id == item.environmentId }
        val writable = env != null && env.connected && env.canWriteSourceControl
        val terminology = ChangeRequestTerminology.forProvider(entry.provider)
        val isMr = terminology.singular == "merge request"
        return buildList {
            if (canOpenDetail) {
                add(
                    PullRequestRowQuickAction(
                        id = ACTION_OPEN,
                        title = if (isMr) "Open merge request" else "Open pull request",
                    ),
                )
            }
            if (writable && entry.state == PullRequestState.OPEN) {
                if (canOpenReviewers) {
                    add(PullRequestRowQuickAction(id = ACTION_REQUEST_REVIEW, title = "Request review"))
                }
                add(
                    PullRequestRowQuickAction(
                        id = if (entry.isDraft) ACTION_READY else ACTION_DRAFT,
                        title = if (entry.isDraft) "Mark ready for review" else "Convert to draft",
                    ),
                )
                add(
                    PullRequestRowQuickAction(
                        id = ACTION_CLOSE,
                        title = actionLabel(PullRequestAction.CLOSE, terminology),
                        destructive = true,
                    ),
                )
            } else if (writable && entry.state == PullRequestState.CLOSED) {
                add(
                    PullRequestRowQuickAction(
                        id = ACTION_REOPEN,
                        title = actionLabel(PullRequestAction.REOPEN, terminology),
                    ),
                )
            }
            add(PullRequestRowQuickAction(id = ACTION_SHARE, title = "Share…"))
            add(PullRequestRowQuickAction(id = ACTION_COPY, title = "Copy link"))
            add(PullRequestRowQuickAction(id = ACTION_PROVIDER, title = openOnProviderLabel(entry.provider)))
        }
    }

    /** Exact empty-state decision tree from `PullRequestsScreen.tsx:438-466` (audit row U5-21). */
    fun resolveEmptyState(
        emptyError: String?,
        hasTargets: Boolean,
        hasConnectedTargets: Boolean,
        loadedSourceCount: Int,
        hasProviders: Boolean,
        projectScoped: Boolean,
        hasQuery: Boolean,
    ): PullRequestListEmptyState {
        val noRepository = emptyError == null && !hasQuery && loadedSourceCount > 0 && !hasProviders
        val title = when {
            emptyError != null -> "Couldn't load pull requests"
            hasTargets && !hasConnectedTargets -> "Environment offline"
            hasTargets && noRepository && projectScoped -> "Pull requests are unavailable for this project."
            hasTargets && noRepository -> "No repositories found"
            hasTargets && hasQuery -> "No results"
            hasTargets -> "No matching pull requests"
            else -> "Connect an environment"
        }
        val detail = when {
            emptyError != null -> emptyError
            hasTargets && !hasConnectedTargets ->
                "Reconnect to load pull requests that aren't saved on this device."
            hasTargets && noRepository && projectScoped ->
                "No supported Git remote found for this project."
            hasTargets && noRepository ->
                "None of the selected environments' projects have a supported Git repository."
            hasTargets ->
                "Pull requests from the selected environments' projects appear here."
            else ->
                "Add an environment in Settings to browse its pull requests."
        }
        return PullRequestListEmptyState(title = title, detail = detail, canRetry = emptyError != null)
    }

    fun actionLabel(action: PullRequestAction, terminology: ChangeRequestTerminology): String {
        val isMr = terminology.singular == "merge request"
        return when (action) {
            PullRequestAction.CLOSE -> if (isMr) "Close merge request" else "Close pull request"
            PullRequestAction.REOPEN -> if (isMr) "Reopen merge request" else "Reopen pull request"
            PullRequestAction.READY -> "Mark ready for review"
            PullRequestAction.DRAFT -> "Convert to draft"
            else -> action.wire
        }
    }

    fun openOnProviderLabel(provider: String): String {
        val name = when (provider.lowercase()) {
            "github" -> "GitHub"
            "gitlab" -> "GitLab"
            "bitbucket" -> "Bitbucket"
            "azure-devops" -> "Azure DevOps"
            "forgejo" -> "Forgejo"
            "gitcafe" -> "GitCafe"
            else -> provider.replaceFirstChar { it.uppercaseChar() }
        }
        return "Open on $name"
    }

    internal suspend fun executeStateAction(
        coreClient: GoatCoreClient,
        environment: PullRequestEnvironment?,
        item: EnvironmentPullRequestListEntry,
        action: PullRequestAction,
    ): Result<Unit> {
        val entry = item.entry
        val terminology = ChangeRequestTerminology.forProvider(entry.provider)
        val ref = PullRequestRef(item.environmentId, entry.projectId, entry.repository, entry.number, entry.host)
        val pr = when (val detailResult = coreClient.loadPullRequestDetail(ref)) {
            is CoreValueResult.Failure -> return Result.failure(IllegalStateException(detailResult.message))
            is CoreValueResult.Success -> detailResult.value
        }
        if (environment == null || !environment.connected || !environment.canWriteSourceControl || !canPerformAction(pr, action)) {
            return Result.failure(IllegalStateException("This action isn't available for this ${terminology.singular}."))
        }
        return when (val res = coreClient.runPullRequestAction(PullRequestActionInput(ref = ref, action = action))) {
            is CoreValueResult.Failure -> Result.failure(IllegalStateException(res.message))
            is CoreValueResult.Success -> Result.success(Unit)
        }
    }

    internal suspend fun verifyRequestReview(
        coreClient: GoatCoreClient,
        environment: PullRequestEnvironment?,
        item: EnvironmentPullRequestListEntry,
    ): Result<Unit> {
        val entry = item.entry
        val terminology = ChangeRequestTerminology.forProvider(entry.provider)
        val ref = PullRequestRef(item.environmentId, entry.projectId, entry.repository, entry.number, entry.host)
        val pr = when (val detailResult = coreClient.loadPullRequestDetail(ref)) {
            is CoreValueResult.Failure -> return Result.failure(IllegalStateException(detailResult.message))
            is CoreValueResult.Success -> detailResult.value
        }
        if (
            environment == null ||
            !environment.connected ||
            !environment.canWriteSourceControl ||
            pr.state != PullRequestState.OPEN ||
            !pr.capabilities.reviewers.request ||
            !pr.viewerPermissions.requestReviewers
        ) {
            return Result.failure(
                IllegalStateException("Review requests aren't available for this ${terminology.singular}."),
            )
        }
        return Result.success(Unit)
    }

    private fun canPerformAction(pr: PullRequestDetail, action: PullRequestAction): Boolean {
        if (action !in pr.capabilities.actions || action !in pr.viewerPermissions.actions) return false
        return when (action) {
            PullRequestAction.REOPEN -> pr.state == PullRequestState.CLOSED
            PullRequestAction.READY -> pr.state == PullRequestState.OPEN && pr.isDraft
            PullRequestAction.DRAFT -> pr.state == PullRequestState.OPEN && !pr.isDraft
            PullRequestAction.CLOSE -> pr.state == PullRequestState.OPEN
            else -> false
        }
    }
}
