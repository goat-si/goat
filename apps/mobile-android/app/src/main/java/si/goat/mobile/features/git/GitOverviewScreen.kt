package si.goat.mobile.features.git

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.CallSplit
import androidx.compose.material.icons.rounded.Link
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.RateReview
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GitHostCalls
import si.goat.mobile.core.GitLinkedPullRequest
import si.goat.mobile.core.GitStackedAction
import si.goat.mobile.core.GitStackedActionRequest
import si.goat.mobile.core.GitThreadStatusSnapshot
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.domainkit.DomainHeader
import si.goat.mobile.features.domainkit.DomainHeaderIconButton
import si.goat.mobile.features.domainkit.DomainListRow
import si.goat.mobile.features.domainkit.DomainRowDivider
import si.goat.mobile.features.domainkit.DomainSection
import si.goat.mobile.features.pullrequests.data.PullRequestCoreCalls
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.theme.GoatTheme

data class GitOverviewUiState(
    val status: GitThreadStatusSnapshot? = null,
    val isRefreshing: Boolean = false,
    val loadError: String? = null,
)

/**
 * State controller for [GitOverviewDestination] mirroring RN `GitOverviewSheet.tsx` +
 * `useSelectedThreadGitActions` + `useSelectedThreadGitState`.
 */
class GitOverviewController(
    private val ref: GoatThreadRef,
    private val gitHostCalls: GitHostCalls,
    private val scope: CoroutineScope,
    /** Lane A7's linked-PR host calls (RN useLinkedPullRequestActions.ts:47-50). */
    private val prCalls: PullRequestCoreCalls,
    private val actionStore: GitActionStateStore = GitActionStateStore,
) {
    private val _uiState = MutableStateFlow(GitOverviewUiState())
    val uiState: StateFlow<GitOverviewUiState> = _uiState.asStateFlow()

    fun load(refresh: Boolean = false) {
        scope.launch {
            if (refresh) _uiState.update { it.copy(isRefreshing = true) }
            when (val result = gitHostCalls.loadGitStatus(ref.environmentId, ref.threadId, refresh = refresh)) {
                is CoreValueResult.Success -> _uiState.update {
                    it.copy(status = result.value, isRefreshing = false, loadError = null)
                }
                is CoreValueResult.Failure -> {
                    _uiState.update { it.copy(isRefreshing = false, loadError = result.message) }
                    actionStore.showError(ref, result.message, title = GitText.Res(R.string.a8_git_action_failed))
                }
            }
        }
    }

    fun pullLatest() {
        val status = _uiState.value.status ?: return
        if (!status.capabilities.canWriteSourceControl || !status.capabilities.gitPullSupported) return
        if (actionStore.operationLabelFor(ref) != null) return
        val deferred = actionStore.runnerFor(ref).pullLatest(gitHostCalls)
        scope.launch {
            val result = deferred.await()
            if (result is CoreValueResult.Success) {
                val updated = result.value.updatedStatus ?: actionStore.latestStatusFor(ref)
                if (updated != null) {
                    _uiState.update { it.copy(status = updated, loadError = null) }
                }
            }
        }
    }

    fun runDirectAction(action: GitStackedAction) {
        val status = _uiState.value.status ?: return
        if (!status.capabilities.canWriteSourceControl) return
        if (actionStore.operationLabelFor(ref) != null) return
        val request = GitStackedActionRequest(action = action)
        val deferred = actionStore.runnerFor(ref).runStackedAction(gitHostCalls, request)
        scope.launch {
            val result = deferred.await()
            if (result is CoreValueResult.Success) {
                val updated = result.value.updatedStatus ?: actionStore.latestStatusFor(ref)
                if (updated != null) {
                    _uiState.update { it.copy(status = updated, loadError = null) }
                }
            }
        }
    }

    fun linkPullRequest(reference: String, onAlert: (GitText, GitText) -> Unit) {
        val term = changeRequestTerminologyFor(_uiState.value.status?.sourceControlProviderKind)
        val deferred = actionStore.runnerFor(ref).linkPullRequest(prCalls, gitHostCalls, reference, term)
        scope.launch {
            when (val result = deferred.await()) {
                is CoreValueResult.Success -> result.value?.let { fresh -> _uiState.update { it.copy(status = fresh) } }
                is CoreValueResult.Failure -> onAlert(
                    GitText.Res(R.string.a8_git_err_link_cr, term.singular),
                    GitText.Raw(result.message),
                )
            }
        }
    }

    fun unlinkPullRequest(pr: GitLinkedPullRequest, onAlert: (GitText, GitText) -> Unit) {
        val term = changeRequestTerminologyFor(_uiState.value.status?.sourceControlProviderKind)
        val deferred = actionStore.runnerFor(ref).unlinkPullRequest(prCalls, gitHostCalls, pr, term)
        scope.launch {
            when (val result = deferred.await()) {
                is CoreValueResult.Success -> result.value?.let { fresh -> _uiState.update { it.copy(status = fresh) } }
                is CoreValueResult.Failure -> onAlert(
                    GitText.Res(R.string.a8_git_err_unlink_cr, term.singular),
                    GitText.Raw(result.message),
                )
            }
        }
    }

    fun toggleWatchPullRequest(pr: GitLinkedPullRequest, onAlert: (GitText, GitText) -> Unit) {
        val deferred = actionStore.runnerFor(ref).setPullRequestWatching(
            prCalls = prCalls,
            gitHostCalls = gitHostCalls,
            pr = pr,
            watching = !pr.isWatching,
        )
        scope.launch {
            when (val result = deferred.await()) {
                is CoreValueResult.Success -> result.value?.let { fresh -> _uiState.update { it.copy(status = fresh) } }
                is CoreValueResult.Failure -> onAlert(
                    GitText.Res(R.string.a8_git_err_change_watching),
                    GitText.Raw(result.message),
                )
            }
        }
    }
}

/**
 * Entry composable for `GoatRoute.GitOverview` — 1:1 port of RN Android `GitOverviewSheet.tsx`.
 */
@Composable
fun GitOverviewDestination(
    route: GoatRoute.GitOverview,
    coreClient: GoatCoreClient,
) {
    val navigator = LocalGoatNavigator.current
    val isBlankLink = route.ref.environmentId.isBlank() || route.ref.threadId.isBlank()
    LaunchedEffect(isBlankLink) {
        if (isBlankLink) navigator.goBack()
    }
    if (isBlankLink) return

    val scope = rememberCoroutineScope()
    val controller = remember(route.ref, coreClient) {
        GitOverviewController(route.ref, coreClient, scope, prCalls = coreClient)
    }
    val uiState by controller.uiState.collectAsState()
    val actionSnapshot by GitActionStateStore.state.collectAsState()
    val statusRevision = actionSnapshot.statusRevisions[route.ref] ?: 0L

    LaunchedEffect(route.ref, statusRevision) {
        controller.load(refresh = statusRevision > 0L)
    }

    val status = uiState.status
    val showLocalWorkspace = status?.showLocalWorkspace ?: true
    LaunchedEffect(showLocalWorkspace) {
        if (!showLocalWorkspace) navigator.goBack()
    }
    if (!showLocalWorkspace) return

    val colors = GoatTheme.colors
    val uriHandler = LocalUriHandler.current
    val clipboard = LocalClipboardManager.current

    var optionsMenuOpen by remember { mutableStateOf(false) }
    var linkDialogOpen by remember { mutableStateOf(false) }
    var alertDialog by remember { mutableStateOf<Pair<GitText, GitText>?>(null) }

    val operationLabel = actionSnapshot.operationLabels[route.ref]
    val notification = actionSnapshot.notifications[route.ref]
    val busy = operationLabel != null
    val isRepo = status?.isRepo ?: true
    val hasPrimaryRemote = status?.hasPrimaryRemote ?: false
    val isDefaultRef = status?.isDefaultRef ?: false
    val caps = status?.capabilities
    val canWriteSourceControl = caps?.canWriteSourceControl ?: true
    val canManageBranchRefs = caps?.canManageBranchRefs ?: caps?.canChangeThreadBranch ?: true
    val gitPullSupported = caps?.gitPullSupported ?: true
    val behindCount = status?.behindCount ?: 0

    val currentBranchLabel = status?.refName ?: status?.threadBranch ?: stringResource(R.string.a8_git_detached_head)
    val currentStatusSummary = gitStatusSummary(status).resolve()
    val terminology = changeRequestTerminologyFor(status?.sourceControlProviderKind)
    val menuItems = if (isRepo) buildGitMenuItems(status, busy, hasPrimaryRemote) else emptyList()

    val canOpenReview = navigator.canOpen(GoatRouteName.ThreadReview)

    fun openExternalUrl(url: String?, shortLabel: GitText, singular: GitText) {
        if (url.isNullOrBlank()) {
            alertDialog = GitText.Res(R.string.a8_git_no_open_cr_title, shortLabel) to
                GitText.Res(R.string.a8_git_no_open_cr_body, singular)
            return
        }
        val opened = runCatching { uriHandler.openUri(url) }.isSuccess
        if (!opened) {
            alertDialog = GitText.Res(R.string.a8_git_unable_open_cr_title, shortLabel) to
                GitText.Res(R.string.a8_git_unable_open_cr_body, singular)
        }
    }

    fun openPullRequest(url: String?, shortLabel: GitText, singular: GitText) {
        if (url.isNullOrBlank()) {
            openExternalUrl(url, shortLabel, singular)
            return
        }
        scope.launch {
            val prRoute = resolveThreadPullRequestRoute(coreClient, route.ref, url)
            if (prRoute != null && navigator.canDraw(prRoute)) {
                navigator.openPullRequestRoute(prRoute)
            } else {
                openExternalUrl(url, shortLabel, singular)
            }
        }
    }

    fun runActionWithPrompt(action: GitStackedAction) {
        if (!canWriteSourceControl) return
        val branchName = status?.refName
        if (branchName != null && requiresDefaultBranchConfirmation(action, isDefaultRef)) {
            if (navigator.canOpen(GoatRouteName.GitConfirm)) {
                navigator.push(GoatRoute.GitConfirm(route.ref, confirmAction = action.wireValue))
            }
            return
        }
        navigator.goBack()
        controller.runDirectAction(action)
    }

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .background(colors.card),
    ) {
        DomainHeader(
            title = currentBranchLabel,
            subtitle = currentStatusSummary,
            onBack = { navigator.goBack() },
            showBottomBorder = false,
            trailing = {
                Box {
                    DomainHeaderIconButton(
                        icon = Icons.Rounded.MoreHoriz,
                        contentDescription = stringResource(R.string.a8_git_repo_options),
                        onClick = { optionsMenuOpen = true },
                    )
                    DropdownMenu(
                        expanded = optionsMenuOpen,
                        onDismissRequest = { optionsMenuOpen = false },
                    ) {
                        DropdownMenuItem(
                            text = { Text(stringResource(R.string.a8_git_refresh_repo_status)) },
                            enabled = !busy && !uiState.isRefreshing,
                            onClick = {
                                optionsMenuOpen = false
                                controller.load(refresh = true)
                            },
                        )
                    }
                }
            },
        )

        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 8.dp)
                .padding(top = 8.dp, bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            GitActionFailureCard(
                notification = notification,
                onDismiss = { GitActionStateStore.dismissNotification(route.ref) },
            )

            DomainSection {
                var hasRows = false

                menuItems.forEach { item ->
                    val effectiveDisabled =
                        item.disabled || (!canWriteSourceControl && item.kind != GitMenuItemKind.OPEN_PR)
                    val disabledReason = if (!canWriteSourceControl && item.kind != GitMenuItemKind.OPEN_PR) {
                        GitText.Res(R.string.a8_git_cannot_change_source_control)
                    } else {
                        getGitActionDisabledReason(
                            item = item,
                            gitStatus = status,
                            isBusy = busy,
                            hasOriginRemote = hasPrimaryRemote,
                        )
                    }
                    if (hasRows) DomainRowDivider()
                    hasRows = true
                    DomainListRow(
                        label = item.label.resolve(),
                        description = (disabledReason ?: gitOverviewRowStatusDetail(item, status))?.resolve(),
                        icon = gitMenuItemIcon(item.icon),
                        enabled = !effectiveDisabled,
                        onClick = {
                            if (effectiveDisabled) return@DomainListRow
                            when {
                                item.kind == GitMenuItemKind.OPEN_PR -> {
                                    val prUrl = status?.pr?.takeIf { it.state == "open" }?.url
                                    openPullRequest(prUrl, terminology.shortLabel, terminology.singular)
                                }
                                item.dialogAction == GitDialogAction.COMMIT -> {
                                    if (navigator.canOpen(GoatRouteName.GitCommit)) {
                                        navigator.push(GoatRoute.GitCommit(route.ref))
                                    }
                                }
                                item.dialogAction == GitDialogAction.PUSH -> {
                                    runActionWithPrompt(GitStackedAction.PUSH)
                                }
                                item.dialogAction == GitDialogAction.CREATE_PR -> {
                                    runActionWithPrompt(GitStackedAction.CREATE_PR)
                                }
                            }
                        },
                    )
                }

                if (behindCount > 0) {
                    val pullState = pullLatestRow(
                        behindCount = behindCount,
                        canWriteSourceControl = canWriteSourceControl,
                        busy = busy,
                        isRepo = isRepo,
                        gitPullSupported = gitPullSupported,
                    )
                    if (hasRows) DomainRowDivider()
                    hasRows = true
                    DomainListRow(
                        label = stringResource(R.string.a8_git_pull_latest),
                        description = pullState.description.resolve(),
                        icon = PullIcon,
                        enabled = !pullState.disabled,
                        onClick = { controller.pullLatest() },
                    )
                }

                if (canOpenReview) {
                    if (hasRows) DomainRowDivider()
                    hasRows = true
                    DomainListRow(
                        label = stringResource(R.string.a8_git_review_changes),
                        description = stringResource(R.string.a8_git_review_changes_desc),
                        icon = Icons.Rounded.RateReview,
                        enabled = !busy && isRepo,
                        showChevron = true,
                        onClick = {
                            val target = GoatRoute.ThreadReview(route.ref)
                            if (resolveGitOverviewReviewNavigationAction(GitOverviewPresentation.SHEET) ==
                                GitOverviewReviewNavigationAction.REPLACE &&
                                navigator.topRoute is GoatRoute.GitOverview
                            ) {
                                navigator.replace(target)
                            } else {
                                navigator.push(target)
                            }
                        },
                    )
                }

                if (hasRows) DomainRowDivider()
                hasRows = true
                DomainListRow(
                    label = stringResource(R.string.a8_git_branches_and_worktrees),
                    description = stringResource(
                        if (canManageBranchRefs) {
                            R.string.a8_git_branches_desc_manage
                        } else {
                            R.string.a8_git_branches_desc_view
                        },
                    ),
                    icon = Icons.AutoMirrored.Rounded.CallSplit,
                    enabled = !busy && isRepo,
                    showChevron = true,
                    onClick = {
                        if (navigator.canOpen(GoatRouteName.GitBranches)) {
                            navigator.push(GoatRoute.GitBranches(route.ref))
                        }
                    },
                )

                if (caps?.canLinkPullRequests == true) {
                    val singular = stringResource(terminology.singularRes)
                    if (hasRows) DomainRowDivider()
                    hasRows = true
                    DomainListRow(
                        label = stringResource(R.string.a8_git_link_cr, singular),
                        description = stringResource(R.string.a8_git_link_cr_desc, singular),
                        icon = Icons.Rounded.Link,
                        enabled = !busy,
                        onClick = { linkDialogOpen = true },
                    )
                }
            }

            if (status != null && status.linkedPullRequests.isNotEmpty()) {
                GitLinkedPullRequestsSection(
                    terminology = terminology,
                    pullRequests = status.linkedPullRequests,
                    canEdit = caps?.canLinkPullRequests == true,
                    canWatch = caps?.canWatchPullRequests == true,
                    canStartWatch = caps?.canStartWatchPullRequests == true,
                    onOpen = { pr -> openPullRequest(pr.url, terminology.shortLabel, terminology.singular) },
                    onCopyLink = { pr -> clipboard.setText(AnnotatedString(pr.url)) },
                    onOpenInBrowser = { pr -> openExternalUrl(pr.url, terminology.shortLabel, terminology.singular) },
                    onToggleWatch = { pr ->
                        controller.toggleWatchPullRequest(pr) { title, msg -> alertDialog = title to msg }
                    },
                    onUnlink = { pr ->
                        controller.unlinkPullRequest(pr) { title, msg -> alertDialog = title to msg }
                    },
                )
            }

            if (!status?.worktreePath.isNullOrBlank()) {
                DomainSection(title = stringResource(R.string.a8_git_worktree)) {
                    SelectionContainer {
                        Text(
                            text = status!!.worktreePath!!,
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                            modifier = Modifier.padding(16.dp),
                        )
                    }
                }
            }
        }
    }

    if (linkDialogOpen) {
        GitLinkPullRequestDialog(
            terminology = terminology,
            onDismiss = { linkDialogOpen = false },
            onConfirm = { reference ->
                linkDialogOpen = false
                controller.linkPullRequest(reference) { title, msg -> alertDialog = title to msg }
            },
        )
    }

    alertDialog?.let { (title, message) ->
        GitSimpleAlertDialog(
            title = title.resolve(),
            message = message.resolve(),
            onDismiss = { alertDialog = null },
        )
    }
}
