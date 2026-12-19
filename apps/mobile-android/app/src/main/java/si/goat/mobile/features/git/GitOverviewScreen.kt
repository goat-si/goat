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
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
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
                    actionStore.showError(ref, result.message, title = "Git action failed")
                }
            }
        }
    }

    fun pullLatest() {
        val status = _uiState.value.status ?: return
        if (!status.capabilities.canWriteSourceControl || !status.capabilities.gitPullSupported) return
        scope.launch {
            actionStore.beginOperation(ref, "Pulling latest changes")
            try {
                when (val result = gitHostCalls.pullGitBranch(ref.environmentId, ref.threadId)) {
                    is CoreValueResult.Success -> {
                        val updated = result.value.updatedStatus
                        if (updated != null) {
                            _uiState.update { it.copy(status = updated, loadError = null) }
                        } else {
                            refreshQuietly()
                        }
                        val title = if (result.value.status == si.goat.mobile.core.GitPullOutcomeStatus.SKIPPED_UP_TO_DATE) {
                            "Already up to date"
                        } else {
                            "Pulled latest on ${result.value.refName}"
                        }
                        actionStore.showResult(ref, GitActionNotification(isError = false, title = title))
                        actionStore.bumpStatusRevision(ref)
                    }
                    is CoreValueResult.Failure -> {
                        actionStore.showError(ref, result.message)
                    }
                }
            } finally {
                actionStore.endOperation(ref)
            }
        }
    }

    fun runDirectAction(action: GitStackedAction) {
        val status = _uiState.value.status ?: return
        if (!status.capabilities.canWriteSourceControl) return
        scope.launch {
            actionStore.beginOperation(ref, "Running source control action")
            try {
                val request = GitStackedActionRequest(action = action)
                when (val result = gitHostCalls.runGitStackedAction(ref.environmentId, ref.threadId, request)) {
                    is CoreValueResult.Success -> {
                        val updated = result.value.updatedStatus
                        if (updated != null) {
                            _uiState.update { it.copy(status = updated, loadError = null) }
                        } else {
                            refreshQuietly()
                        }
                        actionStore.showResult(
                            ref,
                            GitActionNotification(
                                isError = false,
                                title = result.value.toastTitle,
                                description = result.value.toastDescription,
                                prUrl = result.value.prUrl,
                            ),
                        )
                        actionStore.bumpStatusRevision(ref)
                    }
                    is CoreValueResult.Failure -> {
                        actionStore.showError(ref, result.message)
                    }
                }
            } finally {
                actionStore.endOperation(ref)
            }
        }
    }

    fun linkPullRequest(reference: String, onAlert: (String, String) -> Unit) {
        val term = changeRequestTerminologyFor(_uiState.value.status?.sourceControlProviderKind)
        scope.launch {
            when (val result = gitHostCalls.linkThreadPullRequest(ref.environmentId, ref.threadId, reference)) {
                is CoreValueResult.Success -> _uiState.update { it.copy(status = result.value) }
                is CoreValueResult.Failure -> onAlert("Couldn't link this ${term.singular}", result.message)
            }
        }
    }

    fun unlinkPullRequest(pr: GitLinkedPullRequest, onAlert: (String, String) -> Unit) {
        val term = changeRequestTerminologyFor(_uiState.value.status?.sourceControlProviderKind)
        scope.launch {
            when (
                val result = gitHostCalls.unlinkThreadPullRequest(
                    ref.environmentId,
                    ref.threadId,
                    pr.host,
                    pr.repository,
                    pr.number,
                )
            ) {
                is CoreValueResult.Success -> _uiState.update { it.copy(status = result.value) }
                is CoreValueResult.Failure -> onAlert("Couldn't unlink this ${term.singular}", result.message)
            }
        }
    }

    fun toggleWatchPullRequest(pr: GitLinkedPullRequest, onAlert: (String, String) -> Unit) {
        scope.launch {
            when (
                val result = gitHostCalls.setThreadPullRequestWatching(
                    ref.environmentId,
                    ref.threadId,
                    pr.host,
                    pr.repository,
                    pr.number,
                    watching = !pr.isWatching,
                )
            ) {
                is CoreValueResult.Success -> _uiState.update { it.copy(status = result.value) }
                is CoreValueResult.Failure -> onAlert("Couldn't change watching", result.message)
            }
        }
    }

    private suspend fun refreshQuietly() {
        val refreshed = gitHostCalls.loadGitStatus(ref.environmentId, ref.threadId, refresh = true)
        if (refreshed is CoreValueResult.Success) {
            _uiState.update { it.copy(status = refreshed.value, loadError = null) }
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
        GitOverviewController(route.ref, coreClient, scope)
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
    var alertDialog by remember { mutableStateOf<Pair<String, String>?>(null) }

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

    val currentBranchLabel = status?.refName ?: status?.threadBranch ?: "Detached HEAD"
    val currentStatusSummary = gitStatusSummary(status)
    val terminology = changeRequestTerminologyFor(status?.sourceControlProviderKind)
    val menuItems = if (isRepo) buildGitMenuItems(status, busy, hasPrimaryRemote) else emptyList()

    val canOpenReview = navigator.canOpen(GoatRouteName.ThreadReview)
    val canOpenThreadPrs = navigator.canOpen(GoatRouteName.ThreadPullRequests)

    fun openExternalUrl(url: String?, shortLabel: String, singular: String) {
        if (url.isNullOrBlank()) {
            alertDialog = "No open $shortLabel" to "This branch does not have an open $singular."
            return
        }
        val opened = runCatching { uriHandler.openUri(url) }.isSuccess
        if (!opened) {
            alertDialog = "Unable to open $shortLabel" to "The $singular could not be opened."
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
                        contentDescription = "Repository options",
                        onClick = { optionsMenuOpen = true },
                    )
                    DropdownMenu(
                        expanded = optionsMenuOpen,
                        onDismissRequest = { optionsMenuOpen = false },
                    ) {
                        DropdownMenuItem(
                            text = { Text("Refresh repository status") },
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
                        "This connection cannot change source control."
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
                        label = item.label,
                        description = disabledReason ?: gitOverviewRowStatusDetail(item, status),
                        icon = gitMenuItemIcon(item.icon),
                        enabled = !effectiveDisabled,
                        onClick = {
                            if (effectiveDisabled) return@DomainListRow
                            when {
                                item.kind == GitMenuItemKind.OPEN_PR -> {
                                    val prUrl = status?.pr?.takeIf { it.state == "open" }?.url
                                    openExternalUrl(prUrl, terminology.shortLabel, terminology.singular)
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
                        label = "Pull latest",
                        description = pullState.description,
                        icon = PullIcon,
                        enabled = !pullState.disabled,
                        onClick = { controller.pullLatest() },
                    )
                }

                if (canOpenReview) {
                    if (hasRows) DomainRowDivider()
                    hasRows = true
                    DomainListRow(
                        label = "Review changes",
                        description = "Inspect changes, uncommitted edits, and turn diffs",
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
                    label = "Branches & worktrees",
                    description = if (canManageBranchRefs) {
                        "Switch branch, create branch, or move to a worktree"
                    } else {
                        "View branches and worktrees"
                    },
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
                    if (hasRows) DomainRowDivider()
                    hasRows = true
                    DomainListRow(
                        label = "Link ${terminology.singular}",
                        description = "Attach a ${terminology.singular} by URL or number",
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
                    onOpen = { pr ->
                        if (canOpenThreadPrs) {
                            navigator.push(GoatRoute.ThreadPullRequests(route.ref))
                        } else {
                            openExternalUrl(pr.url, terminology.shortLabel, terminology.singular)
                        }
                    },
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
                DomainSection(title = "Worktree") {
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
            title = title,
            message = message,
            onDismiss = { alertDialog = null },
        )
    }
}
