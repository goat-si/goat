package si.goat.mobile.features.git

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.CallSplit
import androidx.compose.material.icons.rounded.CloudUpload
import androidx.compose.material.icons.rounded.Link
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.RateReview
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.designsystem.components.rememberBoundedClipboard
import si.goat.mobile.features.richcontent.RichContentWebLinks
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.prs.thread.LinkedPullRequestRow
import si.goat.mobile.features.prs.thread.ThreadPullRequestsStateHolder
import si.goat.mobile.features.prs.ui.rememberRetained
import si.goat.mobile.features.prs.ui.retainedKey
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.components.GoatHeaderCircleButton
import si.goat.mobile.designsystem.components.GoatSheetHeader
import si.goat.mobile.designsystem.theme.GoatTheme

data class GitOverviewUiState(
    val status: GitThreadStatusSnapshot? = null,
    val isRefreshing: Boolean = false,
    val loadError: String? = null,
    val isInitializing: Boolean = false,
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
    private val initCalls: GitInitPatchHostCalls? = null,
) {
    private val _uiState = MutableStateFlow(GitOverviewUiState())
    val uiState: StateFlow<GitOverviewUiState> = _uiState.asStateFlow()
    private var loadGeneration = 0L
    private var liveSubscriptionJob: Job? = null
    private var liveBaselineSeeded = false
    private var activeWorkspaceSubId: String? = null
    private var activeStatusSubId: String? = null
    private var lastAppliedStatus: VcsStatusChangedEvent? = null

    /** Whether this client can create a repository; previews cannot. */
    val canInitialize: Boolean get() = initCalls != null
    private var lastAppliedBranchesByCwd: Map<String, VcsBranchChangedEvent> = emptyMap()
    private var lastAppliedWorkspaceEvents: Map<String, WorkspaceChangedEvent> = emptyMap()

    fun setActiveWorkspaceSubId(subId: String?) {
        activeWorkspaceSubId = subId?.trim()?.takeIf { it.isNotEmpty() }
    }

    fun setActiveStatusSubId(subId: String?) {
        activeStatusSubId = subId?.trim()?.takeIf { it.isNotEmpty() }
        applyLiveStatus(GitLiveSubscriptionStore.vcsStatusByScopedCwd.value)
    }

    /** Shows the newest status pushed to this screen's own subscription. */
    private fun applyLiveStatus(events: Map<String, VcsStatusChangedEvent>) {
        val subId = activeStatusSubId ?: return
        val event = events.values.firstOrNull { it.subId == subId } ?: return
        val wire = event.statusJson ?: return
        if (event == lastAppliedStatus) return
        lastAppliedStatus = event
        _uiState.update { state ->
            val previous = state.status ?: return@update state
            state.copy(status = GitStatusParser.mergeInto(previous, wire), loadError = null)
        }
    }

    fun startLiveSubscriptions() {
        if (liveSubscriptionJob?.isActive == true) return
        if (!liveBaselineSeeded) {
            lastAppliedBranchesByCwd = GitLiveSubscriptionStore.branchesByCwd.value
            lastAppliedWorkspaceEvents = GitLiveSubscriptionStore.workspaceChangesBySubId.value
            liveBaselineSeeded = true
        }
        liveSubscriptionJob = scope.launch {
            launch {
                GitLiveSubscriptionStore.branchesByCwd.collect { byCwd ->
                    val previous = lastAppliedBranchesByCwd
                    lastAppliedBranchesByCwd = byCwd
                    val current = _uiState.value.status ?: return@collect
                    val cwd = current.cwd?.trim().takeUnless { it.isNullOrEmpty() } ?: return@collect
                    val event = byCwd[cwd] ?: return@collect
                    if (event == previous[cwd]) return@collect
                    _uiState.update { state ->
                        val st = state.status ?: return@update state
                        state.copy(status = st.copy(refName = event.refName, isRepo = event.isRepo))
                    }
                }
            }
            launch { GitLiveSubscriptionStore.vcsStatusByScopedCwd.collect(::applyLiveStatus) }
            launch {
                GitLiveSubscriptionStore.workspaceChangesBySubId.collect { bySub ->
                    val previous = lastAppliedWorkspaceEvents
                    lastAppliedWorkspaceEvents = bySub
                    // A pushed status already follows file changes; reloading too would refetch upstream on every save.
                    if (activeStatusSubId != null && lastAppliedStatus?.subId == activeStatusSubId) return@collect
                    val subId = activeWorkspaceSubId ?: return@collect
                    val event = bySub[subId] ?: return@collect
                    if (event == previous[subId]) return@collect
                    if ((event.overflow || event.directories.isNotEmpty()) && !_uiState.value.isRefreshing) {
                        load(refresh = true)
                    }
                }
            }
        }
    }

    fun stopLiveSubscriptions() {
        liveSubscriptionJob?.cancel()
        liveSubscriptionJob = null
    }

    fun load(refresh: Boolean = false) {
        val gen = ++loadGeneration
        scope.launch {
            _uiState.update { it.copy(isRefreshing = refresh) }
            try {
                when (val result = gitHostCalls.loadGitStatus(ref.environmentId, ref.threadId, refresh = refresh)) {
                    is CoreValueResult.Success -> if (gen == loadGeneration) {
                        actionStore.noteFolder(ref, result.value.cwd)
                        _uiState.update { it.copy(status = result.value, isRefreshing = false, loadError = null) }
                    }
                    is CoreValueResult.Failure -> if (gen == loadGeneration) {
                        _uiState.update { it.copy(isRefreshing = false, loadError = result.message) }
                        actionStore.showError(ref, result.message, title = GitText.Res(R.string.a8_git_action_failed))
                    }
                }
            } finally {
                if (gen == loadGeneration) _uiState.update { if (it.isRefreshing) it.copy(isRefreshing = false) else it }
            }
        }
    }

    /** Creates a repository in the thread's folder (`git_init`), then reads the status again. */
    fun initializeRepository() {
        val calls = initCalls ?: return
        val status = _uiState.value.status ?: return
        if (status.isRepo || !status.capabilities.canWriteSourceControl || _uiState.value.isInitializing) return
        _uiState.update { it.copy(isInitializing = true) }
        scope.launch {
            try {
                when (val result = calls.gitInit(ref.environmentId, ref.threadId)) {
                    is CoreValueResult.Success -> load(refresh = false)
                    is CoreValueResult.Failure ->
                        actionStore.showError(ref, result.message, title = GitText.Res(R.string.a8_git_action_failed))
                }
            } finally {
                _uiState.update { it.copy(isInitializing = false) }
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
                    _uiState.update { it.copy(status = updated.keepingFolderOf(it.status), loadError = null) }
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
                    _uiState.update { it.copy(status = updated.keepingFolderOf(it.status), loadError = null) }
                }
            }
        }
    }
}

/**
 * Entry composable for `GoatRoute.GitOverview` — 1:1 port of RN Android `GitOverviewSheet.tsx`.
 */
@OptIn(ExperimentalMaterial3Api::class)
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
        GitOverviewController(route.ref, coreClient, scope, initCalls = gitInitPatchCallsFor(coreClient))
    }
    val uiState by controller.uiState.collectAsStateWithLifecycle()
    // RN useLinkedPullRequestLines + useLinkedPullRequestActions (GitOverviewSheet.tsx:122-127): the thread's linked
    // pull requests come from lane A7's thread links, the same store the thread PR sheet shows (pass 7 N8-501).
    val linkedPrs = rememberRetained(retainedKey("GitOverviewLinkedPullRequests", coreClient, route.ref)) { retainedScope ->
        ThreadPullRequestsStateHolder(ref = route.ref, coreClient = coreClient, scope = retainedScope)
    }
    val linkedPrState by linkedPrs.uiState.collectAsStateWithLifecycle()
    val actionSnapshot by GitActionStateStore.state.collectAsStateWithLifecycle()
    val statusRevision = actionSnapshot.statusRevisions[route.ref] ?: 0L

    LaunchedEffect(route.ref, statusRevision) {
        controller.load(refresh = statusRevision > 0L)
        // A git action can link or update pull requests; the linked list reloads with the status.
        linkedPrs.load()
    }

    val status = uiState.status
    BindGitLiveSubscriptions(
        coreClient = coreClient,
        environmentId = route.ref.environmentId,
        cwd = status?.cwd,
        threadId = route.ref.threadId,
        onActiveChanged = { active ->
            if (active) controller.startLiveSubscriptions() else controller.stopLiveSubscriptions()
        },
        onWorkspaceSubIdChanged = controller::setActiveWorkspaceSubId,
        onStatusSubIdChanged = controller::setActiveStatusSubId,
    )
    val showLocalWorkspace = status?.showLocalWorkspace ?: true
    LaunchedEffect(showLocalWorkspace) {
        if (!showLocalWorkspace) navigator.goBack()
    }
    if (!showLocalWorkspace) return

    val colors = GoatTheme.colors
    val uriHandler = LocalUriHandler.current
    val clipboard = rememberBoundedClipboard()

    var optionsMenuOpen by remember { mutableStateOf(false) }
    var linkDialogOpen by remember { mutableStateOf(false) }
    var alertDialog by remember { mutableStateOf<Pair<GitText, GitText>?>(null) }
    val extraCalls = remember(coreClient) { gitExtraCallsFor(coreClient) }
    val publisher = remember(route.ref, extraCalls) {
        extraCalls?.let { GitPublishController(route.ref, it, scope, onPublished = { controller.load(refresh = true) }) }
    }
    var publishOpen by remember { mutableStateOf(false) }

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

    // A folder without a repository has no branch to name, detached or not.
    val plainFolderName = if (isRepo) null else status?.cwd?.split('/', '\\')?.lastOrNull { it.isNotBlank() }
    val currentBranchLabel =
        plainFolderName ?: status?.refName ?: status?.threadBranch ?: stringResource(R.string.a8_git_detached_head)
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
        val opened = RichContentWebLinks.mayLeave(url) && runCatching { uriHandler.openUri(url) }.isSuccess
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
        // A new pull request always has a form to fill in; other actions only ask on the default branch.
        val hasForm = action == GitStackedAction.CREATE_PR && navigator.canOpen(GoatRouteName.GitConfirm)
        if (branchName != null && (hasForm || requiresDefaultBranchConfirmation(action, isDefaultRef))) {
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
        GoatSheetHeader(
            title = currentBranchLabel,
            subtitle = currentStatusSummary,
            onClose = { navigator.goBack() },
            trailing = {
                Box {
                    GoatHeaderCircleButton(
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
                                linkedPrs.load()
                            },
                        )
                    }
                }
            },
        )

        PullToRefreshBox(
            isRefreshing = uiState.isRefreshing,
            onRefresh = {
                if (!busy && !uiState.isRefreshing) {
                    controller.load(refresh = true)
                    linkedPrs.load()
                }
            },
            modifier = Modifier.fillMaxWidth(),
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 16.dp)
                    .padding(top = 8.dp, bottom = 24.dp),
                verticalArrangement = Arrangement.spacedBy(14.dp),
            ) {
            GitActionFailureCard(
                notification = notification,
                onDismiss = { GitActionStateStore.dismissNotification(route.ref) },
            )

            if (!isRepo && canWriteSourceControl && controller.canInitialize) {
                GitInitBannerCard(isBusy = uiState.isInitializing, onInitialize = controller::initializeRepository)
            }

            GitOverviewSectionCard {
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
                    if (hasRows) GitOverviewRowDivider()
                    hasRows = true
                    GitOverviewActionRow(
                        label = item.label.resolve(),
                        description = (disabledReason ?: gitOverviewRowStatusDetail(item, status))?.resolve(),
                        icon = gitMenuItemIcon(item.icon),
                        enabled = !effectiveDisabled,
                        showChevron = true,
                        onClick = {
                            if (effectiveDisabled) return@GitOverviewActionRow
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

                if (publisher != null && canPublishRepository(status)) {
                    if (hasRows) GitOverviewRowDivider()
                    hasRows = true
                    GitOverviewActionRow(
                        label = stringResource(R.string.b25_git_publish),
                        description = stringResource(
                            if (status?.pendingPublish != null) R.string.b25_git_publish_unfinished else R.string.b25_git_publish_hint,
                        ),
                        icon = Icons.Rounded.CloudUpload,
                        enabled = !busy,
                        showChevron = true,
                        onClick = {
                            publisher.load(status)
                            publishOpen = true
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
                    if (hasRows) GitOverviewRowDivider()
                    hasRows = true
                    GitOverviewActionRow(
                        label = stringResource(R.string.a8_git_pull_latest),
                        description = pullState.description.resolve(),
                        icon = PullIcon,
                        enabled = !pullState.disabled,
                        showChevron = true,
                        onClick = { controller.pullLatest() },
                    )
                }

                if (canOpenReview) {
                    if (hasRows) GitOverviewRowDivider()
                    hasRows = true
                    GitOverviewActionRow(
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

                if (hasRows) GitOverviewRowDivider()
                hasRows = true
                GitOverviewActionRow(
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

                // RN GitOverviewSheet.tsx:344-350 shows Link when useLinkedPullRequestActions can link; the same holder
                // performs the link, so its gate decides (a hidden row is better than a dialog that does nothing).
                if (linkedPrState.canLink) {
                    val singular = stringResource(terminology.singularRes)
                    if (hasRows) GitOverviewRowDivider()
                    hasRows = true
                    GitOverviewActionRow(
                        label = stringResource(R.string.a8_git_link_cr, singular),
                        description = stringResource(R.string.a8_git_link_cr_desc, singular),
                        icon = Icons.Rounded.Link,
                        enabled = !busy,
                        showChevron = true,
                        onClick = { linkDialogOpen = true },
                    )
                }
            }

            if (linkedPrState.lines.isNotEmpty()) {
                // RN ListSection "Linked {plural}" with LinkedPullRequestRow (GitOverviewSheet.tsx:354-366).
                GitOverviewSectionCard(title = stringResource(R.string.a8_git_linked_crs, linkedPrState.terminology.plural)) {
                    linkedPrState.lines.forEachIndexed { index, line ->
                        LinkedPullRequestRow(
                            line = line,
                            separator = index < linkedPrState.lines.lastIndex,
                            canOpen = true,
                            menuItems = linkedPrs.menuActionsFor(line.link),
                            onOpen = { openPullRequest(line.link.url, terminology.shortLabel, terminology.singular) },
                            onSelectMenu = { item ->
                                when (item.id) {
                                    ThreadPullRequestsStateHolder.ACTION_COPY -> clipboard.copy(line.link.url)
                                    ThreadPullRequestsStateHolder.ACTION_BROWSER ->
                                        openExternalUrl(line.link.url, terminology.shortLabel, terminology.singular)
                                    ThreadPullRequestsStateHolder.ACTION_WATCH -> linkedPrs.toggleWatch(line.link)
                                    ThreadPullRequestsStateHolder.ACTION_UNLINK -> linkedPrs.unlinkPullRequest(line.link)
                                }
                            },
                        )
                    }
                }
            }

            if (coreClient is LiveViewHostRpc) {
                GitWorktreesSection(route.ref, coreClient, statusRevision)
            } else if (!status?.worktreePath.isNullOrBlank()) {
                GitOverviewSectionCard(title = stringResource(R.string.a8_git_worktree)) {
                    GoatSelectionContainer {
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
    }

    if (linkDialogOpen) {
        GitLinkPullRequestDialog(
            terminology = terminology,
            onDismiss = { linkDialogOpen = false },
            onConfirm = { reference ->
                linkDialogOpen = false
                linkedPrs.linkPullRequest(reference)
            },
        )
    }

    if (publishOpen && publisher != null) {
        val publishState by publisher.uiState.collectAsStateWithLifecycle()
        GitPublishDialog(
            uiState = publishState,
            onRepository = publisher::updateRepository,
            onPrivate = publisher::updatePrivate,
            onPublish = publisher::publish,
            onOpen = { url -> openExternalUrl(url, terminology.shortLabel, terminology.singular) },
            onDismiss = { publishOpen = false },
        )
    }

    linkedPrState.alert?.let { alert ->
        GitSimpleAlertDialog(title = alert.title, message = alert.message, onDismiss = linkedPrs::dismissAlert)
    }

    alertDialog?.let { (title, message) ->
        GitSimpleAlertDialog(
            title = title.resolve(),
            message = message.resolve(),
            onDismiss = { alertDialog = null },
        )
    }
}
