package si.goat.mobile.features.prs.detail

import si.goat.mobile.features.prs.ui.ProvideForgeLinks
import si.goat.mobile.features.prs.data.PullRequestAnchorRequests
import si.goat.mobile.features.prs.data.PullRequestAnchor
import si.goat.mobile.features.prs.ui.pullRequestTranslator
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.compose.foundation.background
import si.goat.mobile.features.prs.ui.rememberRetained
import si.goat.mobile.features.prs.ui.retainedKey
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.OpenInNew
import androidx.compose.material.icons.rounded.AddComment
import androidx.compose.material.icons.rounded.RateReview
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.DisposableEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.prs.activity.PullRequestActivityTab
import si.goat.mobile.features.prs.activity.PullRequestGuideTab
import si.goat.mobile.features.prs.files.PullRequestFilesStateHolder
import si.goat.mobile.features.prs.files.rememberPullRequestFilesSection
import si.goat.mobile.features.prs.data.BindPullRequestDetailSubscription
import si.goat.mobile.features.prs.data.PullRequestAction
import si.goat.mobile.features.prs.data.PullRequestDetail
import si.goat.mobile.features.prs.data.PullRequestEditField
import si.goat.mobile.features.prs.data.PullRequestForgeActionKind
import si.goat.mobile.features.prs.data.PullRequestMergeMethod
import si.goat.mobile.features.prs.data.PullRequestReactionContent
import si.goat.mobile.features.prs.data.PullRequestReviewDraftStore
import si.goat.mobile.features.prs.data.PullRequestReviewMode
import si.goat.mobile.features.prs.data.PullRequestRoutes
import si.goat.mobile.features.prs.data.PullRequestTarget
import si.goat.mobile.features.prs.data.PullRequestUpdateMethod
import si.goat.mobile.features.prs.list.PullRequestEnvironmentFallbackResolver
import si.goat.mobile.features.prs.ui.PullRequestCardHeader
import si.goat.mobile.features.prs.ui.PullRequestCircleButton
import si.goat.mobile.features.prs.ui.PullRequestEmptyState
import si.goat.mobile.features.prs.ui.PullRequestMenuButton
import si.goat.mobile.features.prs.ui.PullRequestMenuItem
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.features.prs.sheets.rememberPullRequestReviewDrafts
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * Registers the PullRequest detail route (RN `Stack.tsx:718-724`, `PullRequestRouteScreen.tsx:1-790`).
 * Audits closed: U5-18 (Watch as agent task), U5-19 (Overview / optional Guide / Activity + pull to refresh),
 * U5-20 (header actions opening PullRequestReview in review or comment mode).
 */
internal fun GoatDestinationRegistry.registerPullRequestDetailDestinations(
    coreClient: GoatCoreClient,
    draftStore: ThreadDraftStore,
    reviewDrafts: PullRequestReviewDraftStore? = null,
) {
    register(GoatRouteName.PullRequest) { route ->
        val prRoute = route as GoatRoute.PullRequest
        ProvideForgeLinks(coreClient, prRoute.environmentId, prRoute.projectId) {
            PullRequestDetailRouteScreen(
                target = PullRequestTarget.of(prRoute),
                ownRoute = prRoute,
                coreClient = coreClient,
                draftStore = draftStore,
                reviewDrafts = reviewDrafts ?: rememberPullRequestReviewDrafts(),
            )
        }
    }
}

/**
 * Connected PullRequest detail route screen.
 * RN entry: `features/pull-requests/PullRequestRouteScreen.tsx:161-790`.
 */
@Composable
fun PullRequestDetailRouteScreen(
    target: PullRequestTarget,
    coreClient: GoatCoreClient,
    draftStore: ThreadDraftStore,
    reviewDrafts: PullRequestReviewDraftStore? = null,
    /** The route as it is on the stack, with the address it was opened by. */
    ownRoute: GoatRoute.PullRequest = PullRequestRoutes.pullRequest(target),
) {
    val navigator = LocalGoatNavigator.current
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    // The shell builds a new thread draft store when the activity is recreated, so it is not part of the key:
    // the retained view model takes the current one instead.
    val viewModel = rememberRetained(retainedKey("PullRequestDetailViewModel", coreClient, target)) { retainedScope ->
        PullRequestDetailViewModel(
            target = target,
            coreClient = coreClient,
            draftStore = draftStore,
            scope = retainedScope,
        )
    }
    SideEffect { viewModel.attachDraftStore(draftStore) }
    val state by viewModel.state.collectAsStateWithLifecycle()
    val catalog by coreClient.newTaskCatalog.collectAsStateWithLifecycle()
    val activeTarget = state.target
    LaunchedEffect(target, activeTarget, state.detail, state.environment, catalog, navigator.stack) {
        if (navigator.stack.lastOrNull()?.route != ownRoute) return@LaunchedEffect
        val fallbackTarget = when {
            activeTarget != target && (state.detail != null || state.environment?.connected != false) -> activeTarget
            catalog.attached -> PullRequestEnvironmentFallbackResolver.resolveFallbackTarget(
                target = target,
                catalog = catalog,
                mayAnswer = { coreClient.mayMovePullRequest(target.environmentId, it) },
                prEnvironments = listOfNotNull(state.environment),
            )
            else -> null
        }
        if (fallbackTarget != null && fallbackTarget != target) {
            val replacement = PullRequestRoutes.pullRequest(fallbackTarget)
            if (navigator.canDraw(replacement)) {
                PullRequestAnchorRequests.move(ownRoute, replacement)
                navigator.replace(replacement)
            }
        }
    }
    val anchorRequests by PullRequestAnchorRequests.pending.collectAsStateWithLifecycle()
    val linkAnchor = anchorRequests[ownRoute]
    LaunchedEffect(linkAnchor, navigator.topRoute == ownRoute) {
        if (navigator.topRoute != ownRoute) return@LaunchedEffect
        when (linkAnchor) {
            is PullRequestAnchor.Code -> {
                PullRequestAnchorRequests.done(ownRoute)
                val files = PullRequestRoutes.files(activeTarget, linkAnchor.commit)
                if (navigator.canDraw(files)) navigator.push(files)
            }
            PullRequestAnchor.Checks -> {
                viewModel.selectTab(PullRequestDetailTab.OVERVIEW)
                PullRequestAnchorRequests.done(ownRoute)
            }
            PullRequestAnchor.Commits, is PullRequestAnchor.Timeline -> viewModel.selectTab(PullRequestDetailTab.ACTIVITY)
            null -> Unit
        }
    }
    // A place that never loaded is forgotten with the screen, so a later visit does not jump there.
    DisposableEffect(ownRoute) { onDispose { PullRequestAnchorRequests.done(ownRoute) } }
    val detailHost = remember(state.detail?.url) { changeRequestHost(state.detail?.url) }
    BindPullRequestDetailSubscription(
        coreClient = coreClient,
        target = activeTarget,
        cwd = state.detail?.workspaceRoot,
        host = detailHost,
        onActiveChanged = { active ->
            if (active) {
                viewModel.startLiveChecksPolling()
                viewModel.startLiveSubscriptions()
            } else {
                viewModel.stopLiveChecksPolling()
                viewModel.stopLiveSubscriptions()
            }
        },
    )
    val draftState = reviewDrafts?.state?.collectAsStateWithLifecycle()?.value
    val pendingReviewCount = draftState?.drafts?.get(PullRequestReviewDraftStore.key(activeTarget))?.comments?.size ?: 0

    val reviewRoute = remember(activeTarget) { PullRequestRoutes.review(activeTarget, PullRequestReviewMode.REVIEW) }
    val commentRoute = remember(activeTarget) { PullRequestRoutes.review(activeTarget, PullRequestReviewMode.COMMENT) }
    val editTitleRoute = remember(activeTarget) { PullRequestRoutes.edit(activeTarget, PullRequestEditField.TITLE) }
    val editBodyRoute = remember(activeTarget) { PullRequestRoutes.edit(activeTarget, PullRequestEditField.BODY) }
    val reviewersRoute = remember(activeTarget) { PullRequestRoutes.reviewers(activeTarget) }
    val labelsRoute = remember(activeTarget) { PullRequestRoutes.labels(activeTarget) }
    val canDrawReview = navigator.canDraw(reviewRoute)
    val canDrawEdit = navigator.canDraw(editTitleRoute)
    val canDrawReviewers = navigator.canDraw(reviewersRoute)
    val canDrawLabels = navigator.canDraw(labelsRoute)
    val canDrawThread = navigator.canOpen(GoatRouteName.Thread)
    // New-thread agent tasks open a draft; that destination belongs to lane A3 and may not be registered.
    val newThreadRoute = remember(activeTarget) {
        GoatRoute.Thread(GoatThreadTarget.Draft(GoatThreadDraft(environmentId = activeTarget.environmentId, projectId = activeTarget.projectId)))
    }
    val canStartNewThread = navigator.canDraw(newThreadRoute)
    LaunchedEffect(viewModel, canStartNewThread) { viewModel.setCanStartNewThread(canStartNewThread) }

    val openThreadTarget: (GoatThreadTarget?) -> Unit = { threadTarget ->
        if (threadTarget != null) {
            val route = GoatRoute.Thread(threadTarget)
            if (navigator.canDraw(route)) navigator.push(route)
        }
    }

    val filesSection = rememberPullRequestFilesSection(activeTarget, coreClient, state.refreshGeneration)

    val forgeControls = rememberRetained(retainedKey("PullRequestForgeStateHolder", coreClient, target)) { retainedScope ->
        ForgeControls(pullRequestForgeCallsFor(coreClient)?.let { PullRequestForgeStateHolder(it, retainedScope, viewModel::refresh) })
    }.holder
    // Forge calls name the pull request's own host, which a route opened from a link may not carry.
    LaunchedEffect(forgeControls, activeTarget, detailHost) {
        forgeControls?.attach(activeTarget.ref.let { it.copy(host = it.host ?: detailHost) })
    }

    val locale = forgeLocale()
    PullRequestDetailScreen(
        state = state,
        forgeControls = forgeControls,
        onForgeAction = { kind -> viewModel.forgeActions.request(kind, locale) },
        onConfirmForgeAction = { viewModel.forgeActions.confirm(locale) },
        filesSection = filesSection,
        pendingReviewCommentCount = pendingReviewCount,
        canDrawReview = canDrawReview,
        canDrawEdit = canDrawEdit,
        canDrawReviewers = canDrawReviewers,
        canDrawLabels = canDrawLabels,
        canDrawThread = canDrawThread,
        canDrawLayer = { number -> navigator.canDraw(PullRequestRoutes.pullRequest(activeTarget.copy(number = number))) },
        onBack = { navigator.goBack() },
        onSelectTab = viewModel::selectTab,
        onRefresh = viewModel::refresh,
        onHeaderAction = { actionId ->
            when (actionId) {
                PullRequestHeaderActionId.SUBMIT_REVIEW -> if (canDrawReview) navigator.navigate(reviewRoute)
                PullRequestHeaderActionId.ADD_COMMENT -> if (canDrawReview) navigator.navigate(commentRoute)
                PullRequestHeaderActionId.EDIT_TITLE -> if (canDrawEdit) navigator.navigate(editTitleRoute)
                PullRequestHeaderActionId.EDIT_DESCRIPTION -> if (canDrawEdit) navigator.navigate(editBodyRoute)
                PullRequestHeaderActionId.MAINTAINER_EDITS -> viewModel.toggleMaintainerEdits()
                PullRequestHeaderActionId.OPEN_ON_PROVIDER -> state.detail?.url?.let { openExternalUrl(context, it) }
                PullRequestHeaderActionId.COPY_LINK -> state.detail?.let { copyToClipboard(context, it.url) }
                PullRequestHeaderActionId.SHARE -> state.detail?.let { sharePullRequestLink(context, it) }
                PullRequestHeaderActionId.CLOSE_OR_REOPEN -> when (state.stateAction) {
                    PullRequestAction.CLOSE -> viewModel.requestConfirmClose()
                    PullRequestAction.REOPEN -> viewModel.requestConfirmReopen()
                    else -> Unit
                }
                PullRequestHeaderActionId.DELETE_BRANCH -> viewModel.requestConfirmDeleteBranch()
            }
        },
        onSelectStatusAction = { action ->
            when (action) {
                PullRequestAction.CLOSE -> viewModel.requestConfirmClose()
                PullRequestAction.REVERT -> viewModel.requestConfirmRevert()
                else -> viewModel.performAction(action)
            }
        },
        onCopyBranch = { branch -> copyToClipboard(context, branch) },
        onOpenLayer = { number ->
            val route = PullRequestRoutes.pullRequest(activeTarget.copy(number = number))
            if (navigator.canDraw(route)) navigator.push(route)
        },
        onOpenReviewers = { if (canDrawReviewers) navigator.navigate(reviewersRoute) },
        onOpenLabels = { if (canDrawLabels) navigator.navigate(labelsRoute) },
        onOpenReview = { if (canDrawReview) navigator.navigate(reviewRoute) },
        onSelectAgentEvent = { eventId -> openThreadTarget(viewModel.selectAgentEvent(eventId)) },
        onApproveWorkflows = viewModel::requestConfirmApproveWorkflows,
        onUpdateBranch = { method -> viewModel.performAction(PullRequestAction.UPDATE_BRANCH, method) },
        onSelectMergeMethod = viewModel::selectMergeMethod,
        onPerformImmediateAction = { action -> viewModel.performAction(action) },
        onConfirmMerge = viewModel::requestConfirmMerge,
        onRetryStack = viewModel::retryStackLookup,
        onTaskToggle = viewModel::toggleDescriptionTask,
        onToggleReaction = viewModel::toggleReaction,
        onOpenUrl = { url -> openExternalUrl(context, url) },
        onConfirmDialog = viewModel::confirmPendingAction,
        onDismissConfirmDialog = viewModel::dismissConfirmation,
        onDismissAlert = viewModel::dismissAlert,
        activityTabContent = { detail, mod, header ->
            PullRequestActivityTab(
                target = activeTarget,
                detail = detail,
                environment = state.environment,
                coreClient = coreClient,
                refreshGeneration = state.refreshGeneration,
                modifier = mod,
                header = header,
                linkAnchor = linkAnchor,
                onLinkShown = { PullRequestAnchorRequests.done(ownRoute) },
            )
        },
        guideTabContent = { detail, mod, header ->
            PullRequestGuideTab(
                target = activeTarget,
                detail = detail,
                environment = state.environment,
                coreClient = coreClient,
                refreshGeneration = state.refreshGeneration,
                modifier = mod,
                header = header,
            )
        },
    )
}

/**
 * Stateless PullRequest detail screen (used by route screen and headless Robolectric render tests).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun PullRequestDetailScreen(
    state: PullRequestDetailUiState,
    pendingReviewCommentCount: Int,
    canDrawReview: Boolean,
    canDrawEdit: Boolean,
    canDrawReviewers: Boolean,
    canDrawLabels: Boolean,
    canDrawThread: Boolean,
    canDrawLayer: (Int) -> Boolean,
    onBack: () -> Unit,
    onSelectTab: (PullRequestDetailTab) -> Unit,
    onRefresh: () -> Unit,
    onHeaderAction: (PullRequestHeaderActionId) -> Unit,
    onSelectStatusAction: (PullRequestAction) -> Unit,
    onCopyBranch: (String) -> Unit,
    onOpenLayer: (Int) -> Unit,
    onOpenReviewers: () -> Unit,
    onOpenLabels: () -> Unit,
    onOpenReview: () -> Unit,
    onSelectAgentEvent: (String) -> Unit,
    onApproveWorkflows: () -> Unit,
    onUpdateBranch: (PullRequestUpdateMethod) -> Unit,
    onSelectMergeMethod: (PullRequestMergeMethod) -> Unit,
    onPerformImmediateAction: (PullRequestAction) -> Unit,
    onConfirmMerge: (PullRequestAction, PullRequestMergeMethod?) -> Unit,
    onRetryStack: () -> Unit,
    onTaskToggle: (Int, Boolean) -> Unit,
    onToggleReaction: (PullRequestReactionContent, Boolean) -> Unit,
    onOpenUrl: (String) -> Unit,
    onConfirmDialog: () -> Unit,
    onDismissConfirmDialog: () -> Unit,
    onDismissAlert: () -> Unit,
    activityTabContent: @Composable (PullRequestDetail, Modifier, @Composable () -> Unit) -> Unit,
    guideTabContent: @Composable (PullRequestDetail, Modifier, @Composable () -> Unit) -> Unit,
    modifier: Modifier = Modifier,
    filesSection: PullRequestFilesStateHolder? = null,
    forgeControls: PullRequestForgeStateHolder? = null,
    onForgeAction: (PullRequestForgeActionKind) -> Unit = {},
    onConfirmForgeAction: () -> Unit = {},
) {
    val tr = pullRequestTranslator()
    val colors = GoatTheme.colors
    val overviewListState = rememberLazyListState()
    var filesJumpPending by remember(state.target) { mutableStateOf(false) }
    // RN openFiles (PullRequestRouteScreen.tsx:324-331): show Overview, then scroll to its changed files.
    val openFiles = {
        filesJumpPending = true
        if (state.selectedTab != PullRequestDetailTab.OVERVIEW) onSelectTab(PullRequestDetailTab.OVERVIEW)
    }
    val headerActions = remember(state, canDrawReview, canDrawEdit) {
        state.buildHeaderActions(canDrawReview = canDrawReview, canDrawEdit = canDrawEdit)
    }
    val inlineActions = remember(headerActions) { headerActions.filter { !it.overflowOnly }.take(2) }
    val overflowActions = remember(headerActions, inlineActions) {
        val inlineIds = inlineActions.map { it.id }.toSet()
        headerActions.filter { it.id !in inlineIds }
    }
    val forgePages = remember(state, forgeControls) { if (forgeControls == null) emptyList() else pullRequestForgePages(state) }
    val locale = forgeLocale()
    var descriptionExpanded by remember(state.target) { mutableStateOf(false) }

    Box(modifier = modifier.fillMaxSize().background(colors.screen)) {
        Column(Modifier.fillMaxSize()) {
            PullRequestCardHeader(
                title = tr(state.headerTitle),
                subtitle = state.headerSubtitle,
                onBack = onBack,
                allowSidebarToggle = true,
                actions = {
                    inlineActions.forEach { action ->
                        PullRequestCircleButton(
                            icon = headerActionIcon(action.id),
                            contentDescription = tr(action.title),
                            enabled = action.enabled,
                            onClick = { onHeaderAction(action.id) },
                        )
                    }
                    PullRequestMenuButton(
                        contentDescription = tr("More actions"),
                        items = overflowActions.map { action ->
                            PullRequestMenuItem(
                                id = action.id.name,
                                title = tr(action.title),
                                subtitle = action.subtitle?.let(tr),
                                enabled = action.enabled,
                                destructive = action.destructive,
                                checked = action.checked,
                            )
                        } + if (forgePages.isEmpty()) emptyList() else listOf(
                            PullRequestMenuItem(
                                id = FORGE_MENU_ID,
                                title = PullRequestForgeStrings.manage(locale),
                                subtitle = PullRequestForgeStrings.manageDetail(locale),
                            ),
                        ),
                        onSelect = { item ->
                            if (item.id == FORGE_MENU_ID) forgeControls?.openHome()
                            overflowActions.firstOrNull { it.id.name == item.id }?.let { onHeaderAction(it.id) }
                        },
                    )
                },
            )

            PullToRefreshBox(
                isRefreshing = state.isRefreshing,
                onRefresh = onRefresh,
                modifier = Modifier.weight(1f).fillMaxWidth(),
            ) {
                val pr = state.detail
                when {
                    state.isLoading && pr == null -> {
                        LazyColumn(
                            modifier = Modifier.fillMaxSize(),
                            contentPadding = PaddingValues(16.dp),
                        ) {
                            item { PullRequestOverviewLoading() }
                        }
                    }
                    pr == null -> {
                        LazyColumn(modifier = Modifier.fillMaxSize()) {
                            item {
                                PullRequestEmptyState(
                                    title = tr("Couldn't load this ${state.terminology.singular}"),
                                    detail = state.errorMessage ?: stringResource(R.string.artifacts_try_again_moment),
                                    actionLabel = if (!state.isUnavailable) stringResource(R.string.action_retry) else null,
                                    onAction = if (!state.isUnavailable) onRefresh else null,
                                )
                            }
                        }
                    }
                    else -> {
                        Column(Modifier.fillMaxSize()) {
                            when (state.selectedTab) {
                                PullRequestDetailTab.OVERVIEW -> {
                                    OverviewTabContent(
                                        state = state,
                                        pr = pr,
                                        descriptionExpanded = descriptionExpanded,
                                        onDescriptionExpandedChange = { descriptionExpanded = it },
                                        canDrawReviewers = canDrawReviewers,
                                        canDrawLabels = canDrawLabels,
                                        canDrawThread = canDrawThread,
                                        canDrawLayer = canDrawLayer,
                                        listState = overviewListState,
                                        filesSection = filesSection,
                                        filesJumpPending = filesJumpPending,
                                        onFilesJumpHandled = { filesJumpPending = false },
                                        onSelectTab = onSelectTab,
                                        onSelectStatusAction = onSelectStatusAction,
                                        onCopyBranch = onCopyBranch,
                                        onOpenLayer = onOpenLayer,
                                        onOpenReviewers = onOpenReviewers,
                                        onOpenLabels = onOpenLabels,
                                        onSelectAgentEvent = onSelectAgentEvent,
                                        onApproveWorkflows = onApproveWorkflows,
                                        onUpdateBranch = onUpdateBranch,
                                        onSelectMergeMethod = onSelectMergeMethod,
                                        onPerformImmediateAction = onPerformImmediateAction,
                                        onConfirmMerge = onConfirmMerge,
                                        onRetryStack = onRetryStack,
                                        onTaskToggle = onTaskToggle,
                                        onToggleReaction = onToggleReaction,
                                        onOpenUrl = onOpenUrl,
                                        onOpenCheckLog = forgeControls?.let { holder -> { check -> holder.openCheckLog(check) } },
                                        onForgeAction = onForgeAction,
                                    )
                                }
                                // The header is each tab list's first row, so it scrolls away as on Overview (N7-304).
                                PullRequestDetailTab.GUIDE -> guideTabContent(pr, Modifier.weight(1f).fillMaxWidth()) {
                                    DetailTabHeader(
                                        state = state,
                                        pr = pr,
                                        onSelectTab = onSelectTab,
                                        onSelectStatusAction = onSelectStatusAction,
                                        onCopyBranch = onCopyBranch,
                                    )
                                }
                                PullRequestDetailTab.ACTIVITY -> activityTabContent(pr, Modifier.weight(1f).fillMaxWidth()) {
                                    DetailTabHeader(
                                        state = state,
                                        pr = pr,
                                        onSelectTab = onSelectTab,
                                        onSelectStatusAction = onSelectStatusAction,
                                        onCopyBranch = onCopyBranch,
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }

        if (state.detail != null) {
            PullRequestActionToolbar(
                state = state,
                pendingReviewCommentCount = pendingReviewCommentCount,
                canDrawReview = canDrawReview,
                canDrawThread = canDrawThread,
                onOpenReview = onOpenReview,
                onSelectAgentEvent = onSelectAgentEvent,
                onOpenFiles = openFiles,
                modifier = Modifier.align(Alignment.BottomCenter),
            )
        }
    }

    val managed = state.detail
    if (forgeControls != null && managed != null) {
        PullRequestForgeSheet(
            holder = forgeControls,
            pr = managed,
            pages = forgePages,
            onOpenUrl = onOpenUrl,
            allowed = remember(state.detail, state.permissions) { state.forgeActions },
        )
    }

    state.pendingForgeAction?.let { pending ->
        PullRequestForgeConfirmDialog(pending, onConfirm = onConfirmForgeAction, onDismiss = onDismissConfirmDialog)
    }

    state.pendingConfirmation?.let { confirm ->
        AlertDialog(
            onDismissRequest = onDismissConfirmDialog,
            containerColor = colors.card,
            title = { Text(tr(confirm.title), style = MaterialTheme.typography.titleLarge, color = colors.foreground) },
            text = { Text(tr.message(confirm.message), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted) },
            dismissButton = {
                TextButton(onClick = onDismissConfirmDialog) {
                    Text(stringResource(R.string.action_cancel), style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted)
                }
            },
            confirmButton = {
                TextButton(onClick = onConfirmDialog) {
                    Text(
                        text = tr(confirm.confirmLabel),
                        style = MaterialTheme.typography.labelLarge,
                        color = if (confirm.destructive) colors.danger else colors.foreground,
                    )
                }
            },
        )
    }

    state.alert?.let { alert ->
        AlertDialog(
            onDismissRequest = onDismissAlert,
            containerColor = colors.card,
            title = { Text(tr(alert.title), style = MaterialTheme.typography.titleLarge, color = colors.foreground) },
            text = { Text(tr.phrase(alert.message), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted) },
            confirmButton = {
                TextButton(onClick = onDismissAlert) {
                    Text(stringResource(R.string.action_ok), style = MaterialTheme.typography.labelLarge, color = colors.foreground)
                }
            },
        )
    }
}

private fun headerActionIcon(id: PullRequestHeaderActionId): ImageVector = when (id) {
    PullRequestHeaderActionId.SUBMIT_REVIEW -> Icons.Rounded.RateReview
    PullRequestHeaderActionId.ADD_COMMENT -> Icons.Rounded.AddComment
    else -> Icons.AutoMirrored.Rounded.OpenInNew
}

/** Retained with the route; null inside when this client reaches no real host. */
private class ForgeControls(val holder: PullRequestForgeStateHolder?)

private const val FORGE_MENU_ID = "FORGE_CONTROLS"
