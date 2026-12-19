package si.goat.mobile.features.pullrequests.list

import androidx.activity.compose.BackHandler
import si.goat.mobile.features.pullrequests.ui.rememberRetained
import si.goat.mobile.features.pullrequests.ui.retainedKey
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.FilterList
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.launch
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.pullrequests.data.ChangeRequestTerminology
import si.goat.mobile.features.pullrequests.data.PullRequestAction
import si.goat.mobile.features.pullrequests.data.PullRequestFilterOptionKind
import si.goat.mobile.features.pullrequests.data.PullRequestInvolvement
import si.goat.mobile.features.pullrequests.data.PullRequestRoutes
import si.goat.mobile.features.pullrequests.data.PullRequestTarget
import si.goat.mobile.features.pullrequests.ui.PullRequestCardHeader
import si.goat.mobile.features.pullrequests.ui.PullRequestCircleButton
import si.goat.mobile.features.pullrequests.ui.PullRequestEmptyState
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.components.GoatSearchField
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.adaptive.LocalAdaptiveWorkspace

/**
 * Route entry for `GoatRoute.PullRequests` (RN `Stack.tsx:713-717`,
 * `features/pull-requests/PullRequestsRouteScreen.tsx:9-26`).
 * Opened as a card titled `"Pull requests"` from the account menu; Back returns to the prior tab.
 */
@Composable
fun PullRequestsRouteScreen(
    coreClient: GoatCoreClient,
    modifier: Modifier = Modifier,
    preferencesStore: PullRequestListPreferencesStore? = null,
) {
    val context = LocalContext.current
    val resolvedStore = remember(context, preferencesStore) {
        preferencesStore ?: PullRequestListStoreRegistry.forContext(context)
    }
    PullRequestsScreen(
        coreClient = coreClient,
        preferencesStore = resolvedStore,
        pushed = true,
        modifier = modifier,
    )
}

/**
 * Port of `apps/mobile/src/features/pull-requests/PullRequestsScreen.tsx:86-473` (Android variant).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PullRequestsScreen(
    coreClient: GoatCoreClient,
    preferencesStore: PullRequestListPreferencesStore,
    modifier: Modifier = Modifier,
    pushed: Boolean = true,
    sidebar: Boolean = false,
    selectedPullRequestKey: String? = null,
    externalHolder: PullRequestListStateHolder? = null,
) {
    val navigator = LocalGoatNavigator.current
    val context = LocalContext.current
    val keyboard = LocalSoftwareKeyboardController.current
    val scope = rememberCoroutineScope()

    val holder = rememberRetained(retainedKey("PullRequestListStateHolder", coreClient, preferencesStore, externalHolder)) { retainedScope ->
        externalHolder ?: PullRequestListStateHolder(
            coreClient = coreClient,
            preferencesStore = preferencesStore,
            scope = retainedScope,
        )
    }
    LaunchedEffect(holder) { holder.start() }

    val uiState by holder.uiState.collectAsState()
    val listState = rememberLazyListState()

    var headerFilterExpanded by remember { mutableStateOf(false) }
    var nameDialogTarget by remember { mutableStateOf<SavedViewNameDialogState?>(null) }
    var validationErrorMessage by remember { mutableStateOf<String?>(null) }
    var confirmClearUnreadable by remember { mutableStateOf(false) }
    var pendingRowAction by remember { mutableStateOf<PendingRowStateAction?>(null) }

    BackHandler(enabled = uiState.searchOpen) {
        keyboard?.hide()
        holder.closeSearch()
    }

    LaunchedEffect(listState, uiState.entries) {
        snapshotFlow {
            val visibleKeys = listState.layoutInfo.visibleItemsInfo.mapNotNull { it.key as? String }.toSet()
            uiState.entries.filter { PullRequestListLogic.scopedPullRequestListKey(it) in visibleKeys }
        }
            .distinctUntilChanged()
            .collect { visible ->
                if (visible.isNotEmpty()) holder.onVisibleEntriesChanged(visible)
            }
    }

    val openFilterSearch: (PullRequestFilterOptionKind) -> Unit = { kind ->
        val suggestions = if (kind == PullRequestFilterOptionKind.LABELS) uiState.knownLabels else uiState.knownAuthors
        val route = PullRequestRoutes.filterSearch(
            kind = kind,
            environmentId = uiState.selectedEnvironmentId,
            environmentIds = uiState.targetEnvironmentIds,
            suggestions = suggestions,
            labelColors = uiState.labelColors,
        )
        if (navigator.canDraw(route)) navigator.push(route)
    }

    val canOpenFilterSearch = navigator.canDraw(
        remember {
            PullRequestRoutes.filterSearch(PullRequestFilterOptionKind.LABELS, null, emptyList(), emptyList())
        },
    )

    val headerFilterMenu = remember(
        uiState.environments,
        uiState.selectedEnvironmentId,
        uiState.menuControls,
        uiState.knownAuthors,
        uiState.knownLabels,
        uiState.labelColors,
        uiState.projects,
        canOpenFilterSearch,
    ) {
        buildPullRequestHeaderFilterMenu(
            environments = uiState.environments,
            environmentId = uiState.selectedEnvironmentId,
            value = uiState.menuControls,
            authors = uiState.knownAuthors,
            labels = uiState.knownLabels,
            labelColors = uiState.labelColors,
            projects = uiState.projects,
            canOpenFilterSearch = canOpenFilterSearch,
            onEnvironmentChange = { env ->
                holder.setEnvironmentId(env)
                scope.launch { listState.scrollToItem(0) }
            },
            onChange = { next ->
                holder.updateControls(next)
                scope.launch { listState.scrollToItem(0) }
            },
            onReset = { includeEnv ->
                holder.resetFilters(includeEnvironment = includeEnv)
                scope.launch { listState.scrollToItem(0) }
            },
            onSearch = openFilterSearch,
        )
    }

    BoxWithConstraints(
        modifier = modifier
            .fillMaxSize()
            .background(if (sidebar) GoatTheme.colors.navSurface else GoatTheme.colors.screen),
    ) {
        // The adaptive root's own split decision (RN layout.usesSplitView); the old width-only layout is gone.
        val inSplitView = sidebar || LocalAdaptiveWorkspace.current?.usesSplitView == true

        val openPullRequest: (EnvironmentPullRequestListEntry) -> Unit = { item ->
            keyboard?.hide()
            val target = PullRequestTarget(
                environmentId = item.environmentId,
                projectId = item.entry.projectId,
                repository = item.entry.repository,
                number = item.entry.number,
                host = item.entry.host,
            )
            val route = PullRequestRoutes.pullRequest(target)
            if (navigator.canDraw(route)) {
                if (inSplitView) navigator.selectDetail(route) else navigator.push(route)
            }
        }

        val handleRowQuickAction: (EnvironmentPullRequestListEntry, String) -> Unit = { item, actionId ->
            val entry = item.entry
            when (actionId) {
                PullRequestListActions.ACTION_OPEN -> openPullRequest(item)
                PullRequestListActions.ACTION_REQUEST_REVIEW -> {
                    scope.launch {
                        if (holder.verifyRequestReviewAvailable(item)) {
                            val target = PullRequestTarget(
                                environmentId = item.environmentId,
                                projectId = entry.projectId,
                                repository = entry.repository,
                                number = entry.number,
                                host = entry.host,
                            )
                            val prRoute = PullRequestRoutes.pullRequest(target)
                            val reviewersRoute = PullRequestRoutes.reviewers(target)
                            if (inSplitView && navigator.canDraw(prRoute) && navigator.canDraw(reviewersRoute)) {
                                navigator.selectDetail(prRoute, sheet = reviewersRoute)
                            } else {
                                if (navigator.canDraw(prRoute)) navigator.push(prRoute)
                                if (navigator.canDraw(reviewersRoute)) navigator.navigate(reviewersRoute)
                            }
                        }
                    }
                }
                PullRequestListActions.ACTION_COPY -> copyPullRequestUrl(context, entry.url)
                PullRequestListActions.ACTION_SHARE -> sharePullRequestUrl(context, entry.url, entry.title)
                PullRequestListActions.ACTION_PROVIDER -> openExternalPullRequestUrl(context, entry.url)
                PullRequestListActions.ACTION_CLOSE,
                PullRequestListActions.ACTION_REOPEN,
                PullRequestListActions.ACTION_READY,
                PullRequestListActions.ACTION_DRAFT,
                -> {
                    val action = when (actionId) {
                        PullRequestListActions.ACTION_CLOSE -> PullRequestAction.CLOSE
                        PullRequestListActions.ACTION_REOPEN -> PullRequestAction.REOPEN
                        PullRequestListActions.ACTION_READY -> PullRequestAction.READY
                        else -> PullRequestAction.DRAFT
                    }
                    val terminology = ChangeRequestTerminology.forProvider(entry.provider)
                    pendingRowAction = PendingRowStateAction(
                        item = item,
                        action = action,
                        label = PullRequestListActions.actionLabel(action, terminology),
                    )
                }
            }
        }

        Column(modifier = Modifier.fillMaxSize().imePadding()) {
            PullRequestCardHeader(
                title = "Pull requests",
                onBack = if (pushed) {
                    {
                        if (uiState.searchOpen) {
                            keyboard?.hide()
                            holder.closeSearch()
                        } else {
                            navigator.goBack()
                        }
                    }
                } else {
                    null
                },
                actions = {
                    PullRequestCircleButton(
                        icon = if (uiState.searchOpen) Icons.Rounded.Close else Icons.Rounded.Search,
                        contentDescription = if (uiState.searchOpen) "Cancel search" else "Search pull requests",
                        onClick = {
                            if (uiState.searchOpen) {
                                keyboard?.hide()
                                holder.closeSearch()
                            } else {
                                holder.openSearch()
                            }
                        },
                    )
                    Box {
                        val filterLabel = if (headerFilterMenu.activeCount > 0) {
                            "Filters, ${headerFilterMenu.activeCount} active"
                        } else {
                            "Filters"
                        }
                        PullRequestCircleButton(
                            icon = Icons.Rounded.FilterList,
                            contentDescription = filterLabel,
                            onClick = { headerFilterExpanded = true },
                        )
                        if (headerFilterMenu.customized) {
                            Box(
                                modifier = Modifier
                                    .align(Alignment.TopEnd)
                                    .offset(x = (-8).dp, y = 8.dp)
                                    .size(8.dp)
                                    .clip(CircleShape)
                                    .background(GoatTheme.colors.focus),
                            )
                        }
                        PullRequestNestedMenu(
                            expanded = headerFilterExpanded,
                            title = "Filters",
                            nodes = headerFilterMenu.nodes,
                            onDismiss = { headerFilterExpanded = false },
                            onSelect = headerFilterMenu.onSelect,
                        )
                    }
                },
            )

            if (uiState.searchOpen) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(GoatTheme.colors.screen)
                        .padding(horizontal = 16.dp, vertical = 8.dp),
                ) {
                    GoatSearchField(
                        query = uiState.typedQuery,
                        placeholder = "Search pull requests",
                        onQueryChange = holder::updateQuery,
                    )
                }
            }

            val bottomInset = WindowInsets.navigationBars.asPaddingValues().calculateBottomPadding()
            PullToRefreshBox(
                isRefreshing = uiState.refreshing,
                onRefresh = holder::refresh,
                modifier = Modifier.weight(1f).fillMaxWidth(),
            ) {
                LazyColumn(
                    state = listState,
                    modifier = Modifier.fillMaxSize(),
                    contentPadding = PaddingValues(bottom = bottomInset + 16.dp),
                ) {
                    item(key = "header-filters") {
                        PullRequestListFiltersBar(
                            uiState = uiState,
                            sidebar = sidebar,
                            canOpenFilterSearch = canOpenFilterSearch,
                            onEnvironmentChange = { env ->
                                holder.setEnvironmentId(env)
                                scope.launch { listState.scrollToItem(0) }
                            },
                            onChange = { next ->
                                holder.updateControls(next)
                                scope.launch { listState.scrollToItem(0) }
                            },
                            onReset = { includeEnv ->
                                holder.resetFilters(includeEnvironment = includeEnv)
                                scope.launch { listState.scrollToItem(0) }
                            },
                            onSearch = openFilterSearch,
                            onApplySavedView = { view ->
                                scope.launch {
                                    if (holder.applySavedView(view)) listState.scrollToItem(0)
                                }
                            },
                            onRequestSaveView = {
                                val defaultName = if (uiState.controls.involvement == PullRequestInvolvement.REVIEWING) {
                                    "PRs Requesting My Review"
                                } else {
                                    ""
                                }
                                nameDialogTarget = SavedViewNameDialogState(editing = null, initialValue = defaultName)
                            },
                            onRequestRenameView = { view ->
                                nameDialogTarget = SavedViewNameDialogState(editing = view, initialValue = view.name)
                            },
                            onUpdateSavedView = { view -> scope.launch { holder.updateSavedView(view) } },
                            onDeleteSavedView = { view -> scope.launch { holder.deleteSavedView(view) } },
                            onRequestClearUnreadableViews = { confirmClearUnreadable = true },
                        )
                    }

                    if (uiState.errorMessages.isNotEmpty()) {
                        item(key = "header-errors") { PullRequestListErrorsBanner(uiState.errorMessages) }
                    }

                    if (uiState.isPending && uiState.entries.isEmpty()) {
                        item(key = "loading-empty") {
                            Box(
                                modifier = Modifier.fillMaxWidth().padding(vertical = 48.dp),
                                contentAlignment = Alignment.Center,
                            ) {
                                CircularProgressIndicator(
                                    color = GoatTheme.colors.foreground,
                                    strokeWidth = 2.dp,
                                    modifier = Modifier.size(24.dp),
                                )
                            }
                        }
                    } else if (uiState.entries.isEmpty()) {
                        uiState.emptyState?.let { empty ->
                            item(key = "empty-state") {
                                PullRequestEmptyState(title = empty.title, detail = empty.detail)
                            }
                        }
                    } else {
                        items(
                            items = uiState.entries,
                            key = { PullRequestListLogic.scopedPullRequestListKey(it) },
                        ) { item ->
                            val target = PullRequestTarget(
                                environmentId = item.environmentId,
                                projectId = item.entry.projectId,
                                repository = item.entry.repository,
                                number = item.entry.number,
                                host = item.entry.host,
                            )
                            val quickActions = holder.quickActionsFor(
                                item = item,
                                canOpenDetail = navigator.canDraw(PullRequestRoutes.pullRequest(target)),
                                canOpenReviewers = navigator.canDraw(PullRequestRoutes.reviewers(target)),
                            )
                            val rowKey = PullRequestListLogic.scopedPullRequestListKey(item)
                            PullRequestListRow(
                                item = item,
                                selected = selectedPullRequestKey == rowKey,
                                sidebar = sidebar,
                                busy = uiState.busyRowKey == rowKey,
                                quickActions = quickActions,
                                onSelect = openPullRequest,
                                onAction = handleRowQuickAction,
                            )
                        }

                        if (uiState.loadingMore || uiState.loadMoreError != null || uiState.hasMore) {
                            item(key = "footer-pagination") {
                                PullRequestListPaginationFooter(
                                    loadingMore = uiState.loadingMore,
                                    loadMoreError = uiState.loadMoreError,
                                    hasMore = uiState.hasMore,
                                    onLoadMore = { retry -> holder.loadMore(retry = retry) },
                                )
                            }
                        }
                    }
                }
            }
        }
    }

    nameDialogTarget?.let { dialog ->
        PullRequestSavedViewNameDialog(
            title = if (dialog.editing != null) "Rename PR view" else "Save PR view",
            initialValue = dialog.initialValue,
            onDismiss = { nameDialogTarget = null },
            onConfirm = { entered ->
                nameDialogTarget = null
                scope.launch {
                    val error = if (dialog.editing != null) {
                        holder.renameSavedView(dialog.editing, entered)
                    } else {
                        holder.saveCurrentView(entered)
                    }
                    if (error != null) validationErrorMessage = error
                }
            },
        )
    }

    validationErrorMessage?.let { message ->
        PullRequestAlertDialog("Could not save view", message) { validationErrorMessage = null }
    }

    if (confirmClearUnreadable) {
        PullRequestConfirmDialog(
            title = "Clear saved views?",
            message = "This removes the unreadable saved views.",
            confirmText = "Clear saved views",
            destructive = true,
            onDismiss = { confirmClearUnreadable = false },
            onConfirm = {
                confirmClearUnreadable = false
                scope.launch { holder.clearUnreadableSavedViews() }
            },
        )
    }

    pendingRowAction?.let { pending ->
        PullRequestConfirmDialog(
            title = "${pending.label}?",
            message = "#${pending.item.entry.number} · ${pending.item.entry.title}",
            confirmText = pending.label,
            destructive = pending.action == PullRequestAction.CLOSE,
            onDismiss = { pendingRowAction = null },
            onConfirm = {
                pendingRowAction = null
                holder.performStateAction(pending.item, pending.action)
            },
        )
    }

    uiState.actionError?.let { (title, message) ->
        PullRequestAlertDialog(title, message, holder::dismissActionError)
    }

    uiState.savedViewAlert?.let { (title, message) ->
        PullRequestAlertDialog(title, message, holder::dismissSavedViewAlert)
    }
}
