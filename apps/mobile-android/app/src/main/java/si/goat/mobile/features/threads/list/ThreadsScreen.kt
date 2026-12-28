package si.goat.mobile.features.threads.list

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.text.format.DateFormat
import android.view.HapticFeedbackConstants
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleStartEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.transport.FleetHubClient
import si.goat.mobile.core.transport.FleetPreferences
import si.goat.mobile.core.transport.FleetStatus
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.inbox.SplitDecisionInboxEntry
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.ThreadListActionCall
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.launched.JobListRow
import si.goat.mobile.features.threads.launched.LaunchedGroupLine
import si.goat.mobile.features.threads.launched.LaunchedSheetsHost
import si.goat.mobile.features.threads.launched.PastJobsLine
import si.goat.mobile.features.threads.newtask.rememberNewTaskFlow
import si.goat.mobile.core.storage.ThreadsFilterStore
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommand
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommandEffect
import si.goat.mobile.features.adaptive.keyboard.THREAD_JUMP_COMMANDS
import si.goat.mobile.features.adaptive.keyboard.threadJumpIndex
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.components.GoatListSectionHeader
import si.goat.mobile.designsystem.components.GoatUndoToast
import si.goat.mobile.designsystem.components.LocalGoatHaptics
import si.goat.mobile.designsystem.components.NoOpGoatHapticEngine
import si.goat.mobile.designsystem.components.fleet.rememberFleetSelectionStore
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.l10n.appCopy

/**
 * Defers background list mutations while `LazyListState.isScrollInProgress` is true, coalescing
 * rapid updates to the latest snapshot and flushing immediately once scrolling settles (or on an
 * explicit filter/search scope change).
 */
internal class ScrollDeferredListBuffer<T>(initialItems: List<T>) {
    var displayedItems: List<T> = initialItems
        private set
    private var pendingItems: List<T>? = null

    val hasPendingUpdate: Boolean
        get() = pendingItems != null

    fun resolve(
        items: List<T>,
        isScrollInProgress: Boolean,
        forceImmediate: Boolean = false,
    ): List<T> {
        if (isScrollInProgress && !forceImmediate && displayedItems.isNotEmpty()) {
            if (items !== displayedItems) {
                pendingItems = items
            }
            return displayedItems
        }
        pendingItems = null
        displayedItems = items
        return displayedItems
    }
}

private class ScopeKeyRef(var value: Any?)

@Composable
internal fun <T> rememberScrollDeferredItems(
    items: List<T>,
    listState: LazyListState,
    scopeKey: Any?,
): List<T> {
    val buffer = remember { ScrollDeferredListBuffer(items) }
    val lastScopeRef = remember { ScopeKeyRef(scopeKey) }
    val scopeChanged = lastScopeRef.value != scopeKey
    if (scopeChanged) {
        lastScopeRef.value = scopeKey
    }
    val scrolling = listState.isScrollInProgress
    return buffer.resolve(
        items = items,
        isScrollInProgress = scrolling,
        forceImmediate = scopeChanged,
    )
}

/**
 * Creates a shell-scoped [ThreadsViewModel] backed by device preferences for machine, project,
 * and shelf expansion, process-scoped Terminals state, and saveable search state across activity
 * recreation (RN features/home/home-list-options.ts:50-70, features/workspace/threadsTabFilter.ts:9-16,
 * features/threads/use-thread-list-v2-shelf-preferences.ts:6-44).
 */
@Composable
fun rememberThreadsViewModel(
    coreClient: GoatCoreClient,
    scope: CoroutineScope,
    fleetStore: si.goat.mobile.core.transport.FleetSelectionStore = rememberFleetSelectionStore(),
): ThreadsViewModel {
    val appContext = LocalContext.current.applicationContext
    var savedSearchOpen by rememberSaveable { mutableStateOf(false) }
    var savedSearchQuery by rememberSaveable { mutableStateOf("") }

    val viewModel = remember(coreClient, scope, appContext, fleetStore) {
        val filterStore = ThreadsFilterStore(
            FleetPreferences(appContext.getSharedPreferences(ThreadsFilterStore.PREFS_NAME, Context.MODE_PRIVATE)),
        )
        ThreadsViewModel(
            coreClient = coreClient,
            scope = scope,
            fleetSelectionStore = fleetStore,
            filterStore = filterStore,
            tabFilterState = ProcessThreadsTabFilter.state,
            initialSearchOpen = savedSearchOpen,
            initialSearchQuery = savedSearchQuery,
            computeDispatcher = Dispatchers.Default,
        )
    }

    val state by viewModel.uiState.collectAsStateWithLifecycle()
    LaunchedEffect(state.isSearchOpen, state.searchQuery) {
        savedSearchOpen = state.isSearchOpen
        savedSearchQuery = state.searchQuery
    }
    return viewModel
}

/**
 * Threads tab body (RN features/home/HomeRouteScreen.tsx:379-450, HomeScreen.tsx:245-272,600-1108,
 * features/threads/threadListV2ListItems.ts, state/use-environment-pull-refresh.ts).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ThreadsScreen(
    coreClient: GoatCoreClient,
    onOpenPairing: (() -> Unit)?,
    onOpenThread: (String) -> Unit,
    viewModel: ThreadsViewModel? = null,
    modifier: Modifier = Modifier,
    onNewTerminal: (() -> Unit)? = null,
    immediateHubBanner: Boolean = false,
    scrollToTopNonce: Int = 0,
) {
    val tr = appCopy()
    val activeViewModel = viewModel ?: rememberLocalThreadsViewModel(coreClient)
    val state by activeViewModel.uiState.collectAsStateWithLifecycle()
    LifecycleStartEffect(activeViewModel) {
        activeViewModel.screenShown()
        onStopOrDispose { activeViewModel.screenHidden() }
    }
    val colors = GoatTheme.colors
    val navigator = LocalGoatNavigator.current
    // RN ThreadsTabHeader.tsx:46-67 and threadKeyboardShortcuts.ts:17-43.
    if (navigator.stack.isEmpty() && si.goat.mobile.navigation.LocalWorkspacePaneVisible.current) {
        if (!state.isSearchOpen) HardwareKeyboardCommandEffect(HardwareKeyboardCommand.FocusSearch) {
            activeViewModel.openSearch()
            true
        }
        if (!state.terminalsSelected) HardwareKeyboardCommandEffect(THREAD_JUMP_COMMANDS) { command ->
            if (navigator.stack.isNotEmpty()) return@HardwareKeyboardCommandEffect false
            val target = state.listItems.asSequence().filterIsInstance<ThreadListV2Entry.ThreadRow>()
                .elementAtOrNull(threadJumpIndex(command))
            if (target != null) {
                target.requestMessageJump()
                openThreadViaNavigatorOrCallback(navigator, target.thread.environmentId, target.thread.id, onOpenThread)
            }
            true
        }
    }
    val haptics = LocalGoatHaptics.current
    val hostView = LocalView.current
    val context = LocalContext.current
    remember(context) {
        ThreadProjectGroupingSetting.attach(context)
        ThreadListSettingsStore.attach(context)
    }
    val is24Hour = remember(context) { runCatching { DateFormat.is24HourFormat(context) }.getOrDefault(false) }
    val copyToClipboard: (String) -> Unit = remember(context, haptics) {
        { text ->
            val manager = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
            manager?.setPrimaryClip(ClipData.newPlainText("GOAT thread", text))
            haptics.lightTap()
        }
    }
    val canStartThreadOnBranch = remember(navigator) {
        navigator.canDraw(GoatRoute.Thread(GoatThreadTarget.Draft(GoatThreadDraft())))
    }
    val hostAccess by ThreadHostAccessStore.snapshot.collectAsStateWithLifecycle()
    val hostSnoozePresets by HostSnoozePresetsStore.presets.collectAsStateWithLifecycle()
    val snoozeMinuteBucket = activeViewModel.currentClockEpochMs() / 60_000L
    val snoozePresetsFor: (String) -> List<ResolvedSnoozePreset> = remember(is24Hour, snoozeMinuteBucket, hostAccess, hostSnoozePresets) {
        val now = activeViewModel.currentClockEpochMs()
        val resolved = HashMap<String, List<ResolvedSnoozePreset>>()
        return@remember { environmentId ->
            resolved.getOrPut(environmentId) {
                resolveSnoozePresets(hostSnoozePresets.snoozePresetsFor(environmentId, hostAccess), now, is24Hour = is24Hour)
            }
        }
    }

    val onSetHub: ((String) -> Unit)? = remember(coreClient, activeViewModel) {
        if (coreClient is FleetHubClient) activeViewModel::setFleetHub else null
    }
    val onManageMachines: (() -> Unit)? = remember(navigator) {
        if (navigator.canOpen(GoatRouteName.SettingsEnvironments)) {
            {
                navigator.openEnvironmentsSettings()
                Unit
            }
        } else {
            null
        }
    }

    val onOpenThreadByRef: (String, String) -> Unit = remember(navigator, onOpenThread) {
        { environmentId, threadId ->
            openThreadViaNavigatorOrCallback(
                navigator = navigator,
                environmentId = environmentId,
                threadId = threadId,
                fallback = onOpenThread,
            )
        }
    }
    val onOpenPullRequest: (GoatRoute) -> Unit = remember(navigator) {
        { route ->
            if (navigator.canOpen(route.name)) {
                navigator.navigate(route)
            }
        }
    }
    val newTasks = rememberNewTaskFlow(coreClient).store
    val onNewThreadOnBranch: (ThreadBranchDraft) -> Unit = remember(navigator, activeViewModel, newTasks) {
        { source ->
            val draft = GoatThreadDraft(
                environmentId = source.project.environmentId,
                projectId = source.project.projectId,
                defaultMachine = false,
            )
            val route = GoatRoute.Thread(GoatThreadTarget.Draft(draft))
            if (navigator.canDraw(route)) {
                activeViewModel.startThreadOnBranch(source, newTasks, draft.requestId)
                navigator.selectDetail(route)
            }
        }
    }
    val onDismissWokeById: ((String) -> Unit)? = remember(activeViewModel, state.hasPrioritySeam) {
        if (state.hasPrioritySeam) activeViewModel::acknowledgeThreadWoke else null
    }
    val onRevealSwipeByKey: (String, Boolean) -> Unit = remember(activeViewModel) {
        { rowKey, revealed -> activeViewModel.setRevealedSwipeRow(if (revealed) rowKey else null) }
    }
    val onMenuExpandedByKey: (String, Boolean) -> Unit = remember(activeViewModel) {
        { rowKey, open -> activeViewModel.setOpenMenuRow(if (open) rowKey else null) }
    }
    val organize = remember { ThreadsOrganizeState() }
    val manualUnread = rememberManualUnreadThreads(state.metadataByThreadId)
    val onSelectPendingDraft: (PendingThreadDraft) -> Unit = remember(navigator) {
        { draft ->
            val draftRoute = GoatRoute.Thread(
                GoatThreadTarget.Draft(
                    GoatThreadDraft(
                        environmentId = draft.environmentId,
                        projectId = draft.projectKey,
                    ),
                ),
            )
            if (navigator.canDraw(draftRoute)) {
                navigator.selectDetail(draftRoute)
            }
        }
    }
    val canDiscardDraft = ThreadListActionCall.DISCARD_DRAFT in state.availableActionCalls
    val onDiscardPendingDraftByKey: ((String) -> Unit)? = remember(activeViewModel, canDiscardDraft) {
        if (canDiscardDraft) activeViewModel::discardPendingDraft else null
    }
    val onToggleShelfByKind: (ThreadListV2ShelfKind) -> Unit = remember(activeViewModel) {
        { kind ->
            when (kind) {
                ThreadListV2ShelfKind.WORKING -> activeViewModel.toggleWorkingShelf()
                ThreadListV2ShelfKind.SNOOZED -> activeViewModel.toggleSnoozedShelf()
                ThreadListV2ShelfKind.SETTLED -> activeViewModel.toggleSettledShelf()
            }
        }
    }
    val onPullRefresh: () -> Unit = remember(haptics, hostView, activeViewModel) {
        {
            if (haptics !== NoOpGoatHapticEngine) {
                haptics.lightTap()
            } else {
                hostView.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
            }
            activeViewModel.pullRefresh()
        }
    }

    val hubEnvironments = remember(state.fleetMachines, state.isOffline, state.connectionState) {
        state.fleetMachines.map { machine ->
            val envState = when {
                state.isOffline -> "offline"
                machine.status == FleetStatus.ONLINE -> "connected"
                machine.status == FleetStatus.CONNECTING ||
                    state.connectionState is CoreConnectionState.Connecting ||
                    state.connectionState is CoreConnectionState.Reconnecting -> "reconnecting"
                machine.status == FleetStatus.OFFLINE -> "offline"
                else -> "error"
            }
            OfflineHubBannerEnvironment(
                environmentId = machine.id,
                label = machine.label,
                isOnline = machine.status == FleetStatus.ONLINE && !state.isOffline,
                isEnabled = machine.status != FleetStatus.SWITCHED_OFF,
                connectionState = envState,
            )
        }
    }
    val preferredHubId = remember(hubEnvironments, state.fleetHubId) {
        selectHubEnvironmentId(hubEnvironments, state.fleetHubId)
    }

    val groups = rememberThreadsGroupsMount(
        activeViewModel.groupsHub, state, hostAccess, { coreClient.workspace.value.bots },
    )
    // Read when a row acts, so a change of the groups or cards does not redraw every row.
    val currentGroups by rememberUpdatedState(groups)
    val currentMetadata by rememberUpdatedState(state.metadataByThreadId)
    val onRowActionForEntry: (ThreadListV2Entry.ThreadRow, ThreadRowAction) -> Unit = remember(
        activeViewModel,
        copyToClipboard,
        onNewThreadOnBranch,
        onOpenThreadByRef,
        hostAccess,
    ) {
        { rowEntry, action ->
            if (organize.handle(action, rowEntry, currentGroups, hostAccess)) {
                activeViewModel.setOpenMenuRow(null)
            } else {
                activeViewModel.performRowAction(
                    action = action,
                    entry = rowEntry,
                    onCopyText = copyToClipboard,
                    onNewThreadOnBranch = { _, branch ->
                        ThreadBranchDraft.of(rowEntry.thread, currentMetadata[rowEntry.thread.id], branch)?.let(onNewThreadOnBranch)
                    },
                    onOpenThread = { newId -> onOpenThreadByRef(rowEntry.thread.environmentId, newId) },
                )
            }
        }
    }

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen),
    ) {
        Column(
            modifier = Modifier
                .fillMaxSize()
                .background(colors.screen),
        ) {
            // RN HomeRouteScreen.tsx:379-396 — mounted on Android phones above HomeScreen.
            OfflineHubRecoveryBanner(
                catalogReady = !state.isLoadingConnections,
                environments = hubEnvironments,
                preferredHubId = preferredHubId,
                onSwitchToMachine = activeViewModel::selectMachine,
                onPromoteToHub = onSetHub,
                onManageMachines = onManageMachines,
                activeHubId = state.hubFailoverActiveHubId,
                failedOver = state.hubFailedOver,
                failbackProbeId = state.hubFailbackProbeId,
                immediate = immediateHubBanner,
            )

            val viewChoices = ThreadsViewChoices(
                state.threadOrder, activeViewModel::setThreadOrder, state.byProject, (activeViewModel::setByProject).takeIf { activeViewModel.canListByProject },
                isReady = state.shelfPreferencesLoaded,
            )
            ThreadsFilterRow(
                state = state,
                onSelectMachine = activeViewModel::selectMachine,
                onTogglePinMachine = activeViewModel::togglePinMachine,
                onSetFleetHub = onSetHub,
                onToggleTerminals = activeViewModel::toggleTerminals,
                onSelectProject = activeViewModel::selectProject,
                onResetFilters = activeViewModel::resetThreadFilters,
                view = viewChoices,
            )

            val shownGroups = groups.takeIf { !state.isSearchOpen }
            val savedDrafts = rememberFilteredNewTaskDrafts(coreClient, state)
            if (!state.terminalsSelected && state.listItems.isEmpty()) SplitDecisionInboxEntry(coreClient)
            if (!state.terminalsSelected && savedDrafts.isNotEmpty() && state.listItems.isEmpty() && !state.isProjectingInitial) {
                si.goat.mobile.features.threads.newtask.NewTaskPendingDraftSection(coreClient, savedDrafts)
            }
            if (state.terminalsSelected) {
                val resolvedNewTerminal = resolveNewTerminalAction(
                    navigator = navigator,
                    explicitOnNewTerminal = onNewTerminal,
                    defaultEnvironmentId = state.connectedTerminalMachines.firstOrNull()?.id
                        ?: state.selectedMachineId.orEmpty(),
                )
                val resolvedOpenTerminal = resolveOpenTerminalAction(navigator)
                val threadTitles = remember(state.allThreads) {
                    state.allThreads.associate { it.id to it.title }
                }
                ThreadsTerminalsView(
                    terminals = state.terminalRoster,
                    connectedMachines = state.connectedTerminalMachines,
                    threadTitles = threadTitles,
                    onNewTerminal = resolvedNewTerminal,
                    onOpenTerminal = resolvedOpenTerminal,
                    isRefreshing = state.isRefreshing,
                    onRefresh = onPullRefresh,
                    scrollToTopNonce = scrollToTopNonce,
                    modifier = Modifier.weight(1f),
                    close = rememberTerminalCloseActions(coreClient, activeViewModel.terminalCloser, state.terminalRoster),
                )
                TerminalCloseQuestions(activeViewModel.terminalCloser, state.connectedTerminalMachines)
            } else if (state.isProjectingInitial && state.listItems.isEmpty()) {
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxSize()
                        .background(colors.screen),
                )
            } else if (state.listItems.isEmpty()) {
                ThreadsEmptyWithGroups(shownGroups, onOpenThreadByRef, Modifier.weight(1f)) { messageModifier ->
                    if (state.allThreads.isEmpty()) {
                        val shown = state.withHostProtocol(hostAccess)
                        ThreadsCatalogEmptyBody(
                            catalogInput = shown.toCatalogEmptyInput(),
                            isHostOutdated = shown.isHostOutdated,
                            hostName = (shown.connectionState as? CoreConnectionState.Connected)?.environmentName,
                            projectCount = state.availableProjects.size,
                            selectedMachineId = state.selectedMachineId,
                            feedbackMessage = state.feedbackMessage,
                            onDismissFeedback = activeViewModel::dismissFeedback,
                            onRetry = activeViewModel::refresh,
                            modifier = messageModifier,
                        )
                    } else {
                        ThreadsFilteredEmptyBody(state = state, modifier = messageModifier)
                    }
                }
            } else {
                val listState = rememberLazyListState()
                // The image cache knows a face by its loader, so one loader per bot outlives the rows.
                val avatarLoaders = remember(coreClient) { HashMap<Pair<String, String?>, suspend (String) -> ByteArray?>() }
                LaunchedEffect(scrollToTopNonce) { if (scrollToTopNonce > 0) listState.animateScrollToItem(0) }
                // Pinned rows stand above the bots fold, so the fold header is not always the first entry.
                val botsFoldExpanded = remember(state.listItems) {
                    state.listItems.firstNotNullOfOrNull { it as? ThreadListV2Entry.BotsFoldHeader }?.expanded == true
                }
                val listScopeKey = remember(
                    state.selectedMachineId, state.selectedProjectKey, state.searchQuery,
                    state.workingShelfExpanded, state.snoozedShelfExpanded, state.settledShelfExpanded, botsFoldExpanded, state.threadOrder, state.byProject,
                ) {
                    listOf(
                        state.selectedMachineId, state.selectedProjectKey, state.searchQuery,
                        state.workingShelfExpanded, state.snoozedShelfExpanded, state.settledShelfExpanded, botsFoldExpanded, state.threadOrder, state.byProject,
                    )
                }

                // RN HomeScreen.tsx:1048-1055 & state/use-environment-pull-refresh.ts:38-42:
                // pull to refresh with light haptic impact on start.
                PullToRefreshBox(
                    isRefreshing = state.isRefreshing,
                    onRefresh = onPullRefresh,
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxSize()
                        .background(colors.screen),
                ) {
                    val displayedListItems = rememberScrollDeferredItems(
                        items = state.listItems,
                        listState = listState,
                        scopeKey = listScopeKey,
                    )
                    val (visibleActiveTickKeys, visibleTickNowMs) = rememberVisibleActiveTickState(
                        listState = listState,
                        entries = displayedListItems,
                        clockEpochMs = activeViewModel::currentClockEpochMs,
                    )
                    val rowScope = ThreadsScreenRowScope(
                        state = state,
                        hostAccess = hostAccess,
                        manualUnread = manualUnread,
                        snoozePresetsFor = snoozePresetsFor,
                        canStartThreadOnBranch = canStartThreadOnBranch,
                        hostRpc = coreClient as? LiveViewHostRpc,
                        groups = groups,
                        canArrange = coreClient is ThreadsListActionsClient && ThreadListActionCall.MOVE in state.availableActionCalls,
                        onOpenThreadByRef = onOpenThreadByRef,
                        onOpenPullRequest = onOpenPullRequest,
                        onDismissWokeById = onDismissWokeById,
                        onRevealSwipeByKey = onRevealSwipeByKey,
                        onMenuExpandedByKey = onMenuExpandedByKey,
                        onRowActionForEntry = onRowActionForEntry,
                    )
                    LaunchedSheetsHost(activeViewModel.sheets, coreClient, rowScope)
                    LazyColumn(
                        state = listState,
                        modifier = Modifier
                            .fillMaxSize()
                            .background(colors.screen),
                        contentPadding = PaddingValues(
                            top = 4.dp,
                            bottom = si.goat.mobile.navigation.LocalWorkspaceDockClearance.current +
                                if (state.rowActions.undoNotice != null) 156.dp else 16.dp,
                        ),
                    ) {
                        if (state.feedbackMessage != null) {
                            item(key = "threads-feedback", contentType = ThreadsListItemContentType.FEEDBACK) {
                                GoatFeedbackBanner(
                                    message = tr.message(state.feedbackMessage.orEmpty()),
                                    isWarning = true,
                                    onDismiss = activeViewModel::dismissFeedback,
                                )
                            }
                        }

                        if (state.isSearchOpen && state.searchUnavailableHosts.isNotEmpty()) {
                            item(key = "threads-search-unavailable", contentType = ThreadsListItemContentType.FEEDBACK) {
                                ThreadsSearchUnavailableNotice(state.searchUnavailableHosts)
                            }
                        }

                        item(key = "threads-decisions", contentType = ThreadsListItemContentType.DECISIONS) {
                            SplitDecisionInboxEntry(coreClient)
                        }
                        if (savedDrafts.isNotEmpty()) {
                            item(key = "threads-pending-drafts", contentType = ThreadsListItemContentType.PENDING_DRAFTS) {
                                si.goat.mobile.features.threads.newtask.NewTaskPendingDraftSection(coreClient, savedDrafts)
                            }
                        }
                        fun entryItems(entries: List<ThreadListV2Entry>) = items(
                            items = entries,
                            key = { entry -> entry.key },
                            contentType = ::threadListV2ContentType,
                        ) { entry ->
                            when (entry) {
                                is ThreadListV2Entry.BotsFoldHeader -> ThreadListV2BotsFoldHeader(
                                    entry = entry,
                                    onToggle = activeViewModel::toggleBotsFold,
                                    modifier = Modifier.padding(top = 12.dp),
                                )

                                is ThreadListV2Entry.BotsFoldRow -> ThreadListV2BotsFoldRow(
                                    entry = entry,
                                    onOpenThread = { onOpenThreadByRef(entry.thread.environmentId, entry.thread.id) },
                                    loadAvatarImage = entry.bot?.let { bot ->
                                        avatarLoaders.getOrPut(bot.id to bot.rosterEnvironmentId) {
                                            { url -> coreClient.goatBotFull(bot.id, bot.rosterEnvironmentId).loadAvatarImage(url) }
                                        }
                                    },
                                )

                                is ThreadListV2Entry.PinnedHeader -> GoatListSectionHeader(
                                    label = stringResource(R.string.threads_pinned),
                                )

                                is ThreadListV2Entry.PriorityHeader -> ThreadListV2PriorityHeader(
                                    entry = entry,
                                    onMarkAllRead = {
                                        ManualUnreadThreads.clear(entry.rowThreadIds)
                                        activeViewModel.markAllPriorityRead()
                                    },
                                    onClearRead = activeViewModel::clearReadPriority,
                                    view = viewChoices,
                                )

                                // Only a line: the shelf below is the one called Threads.
                                is ThreadListV2Entry.ThreadsDivider -> GoatListSectionHeader(label = "")

                                is ThreadListV2Entry.PendingRow -> {
                                    val onSelectThisDraft = remember(entry.draft, onSelectPendingDraft) {
                                        { onSelectPendingDraft(entry.draft) }
                                    }
                                    val onDiscardThisDraft = remember(entry.draft.key, onDiscardPendingDraftByKey) {
                                        onDiscardPendingDraftByKey?.let { discard -> { discard(entry.draft.key) } }
                                    }
                                    val onPendingSwipeChange = remember(entry.key, onRevealSwipeByKey) {
                                        { revealed: Boolean -> onRevealSwipeByKey(entry.key, revealed) }
                                    }
                                    ThreadListV2PendingRow(
                                        entry = entry,
                                        onSelectDraft = onSelectThisDraft,
                                        onDiscardDraft = onDiscardThisDraft,
                                        swipeRevealed = state.rowActions.revealedSwipeRowKey == entry.key,
                                        onSwipeRevealedChange = onPendingSwipeChange,
                                        unsentCount = state.unsentDraftCount,
                                    )
                                }

                                is ThreadListV2Entry.ThreadRow -> ThreadsScreenRow(
                                    listEntry = entry,
                                    scope = rowScope,
                                    liveTickNowMs = if (entry.key in visibleActiveTickKeys) visibleTickNowMs else null,
                                )

                                is ThreadListV2Entry.LaunchGroupRow -> LaunchedGroupLine(entry.parts, { activeViewModel.sheets.openThreads(entry.coordinatorId) })

                                is ThreadListV2Entry.JobRow -> JobListRow(entry.item.job, entry.parts, { activeViewModel.sheets.openJob(entry.item) })

                                is ThreadListV2Entry.PastJobsRow -> PastJobsLine(entry.count, { activeViewModel.sheets.openPast(entry.computers) })

                                is ThreadListV2Entry.ProjectHeader -> ProjectSectionHeader(entry, { activeViewModel.toggleProject(entry) })

                                is ThreadListV2Entry.ProjectMoreRow -> ThreadListV2ShowMoreFooter(
                                    paging = entry.paging,
                                    onLoadMore = { activeViewModel.showMoreOfProject(entry) },
                                    onShowLess = { activeViewModel.showLessOfProject(entry.sectionKey) },
                                )

                                is ThreadListV2Entry.ShelfHeader -> {
                                    val onToggleThisShelf = remember(entry.kind, onToggleShelfByKind) {
                                        { onToggleShelfByKind(entry.kind) }
                                    }
                                    ThreadListV2ShelfHeader(
                                        entry = entry,
                                        onToggle = onToggleThisShelf,
                                    )
                                }
                            }
                        }

                        // The line of the ended jobs stands below everything else, also below Show more.
                        val end = displayedListItems.size - if (displayedListItems.lastOrNull() is ThreadListV2Entry.PastJobsRow) 1 else 0
                        val groupsAt = if (shownGroups == null) 0 else threadGroupsIndex(displayedListItems)
                        // Show more ends the Threads shelf, and Snoozed stands below it.
                        val snoozedAt = displayedListItems.indexOfFirst { it is ThreadListV2Entry.ShelfHeader && it.kind == ThreadListV2ShelfKind.SNOOZED }
                        val pagingAt = if (snoozedAt >= 0) snoozedAt else end
                        entryItems(displayedListItems.subList(0, groupsAt))
                        shownGroups?.run { sections(onOpenThreadByRef) }
                        entryItems(displayedListItems.subList(groupsAt, pagingAt))

                        if (state.paging.isVisible) {
                            item(key = "threads-paging-footer", contentType = ThreadsListItemContentType.PAGING_FOOTER) {
                                ThreadListV2ShowMoreFooter(
                                    paging = state.paging,
                                    onLoadMore = activeViewModel::loadMore,
                                    onShowLess = activeViewModel::showLess,
                                )
                            }
                        }
                        entryItems(displayedListItems.subList(pagingAt, end))

                        // The bots' work is not a thread of the list: without one the list still says so (RN HomeScreen.tsx:992-1016).
                        val onlyBots = displayedListItems.subList(0, end).all { it is ThreadListV2Entry.BotsFoldHeader || it is ThreadListV2Entry.BotsFoldRow }
                        if (onlyBots && savedDrafts.isEmpty() && !state.paging.isVisible) {
                            item(key = "threads-empty-message", contentType = ThreadsListItemContentType.EMPTY_MESSAGE) {
                                Box(Modifier.fillParentMaxHeight(EMPTY_MESSAGE_HEIGHT)) { ThreadsFilteredEmptyBody(state = state) }
                            }
                        }

                        entryItems(displayedListItems.subList(end, displayedListItems.size))
                    }
                }
            }
        }

        // RN features/home/ThreadUndoNotice.tsx:73-99 — floating bottom undo toast clearing the FAB.
        state.rowActions.undoNotice?.let { notice ->
            GoatUndoToast(
                message = tr.message(notice.message),
                onAction = activeViewModel::undoLastAction,
                onDismiss = activeViewModel::dismissUndoNotice,
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .padding(bottom = 80.dp),
            )
        }

        ThreadsOrganizeSheets(organize, state, groups, hostAccess, coreClient, activeViewModel)

        state.rowActions.renameDialog?.let { dialog ->
            RenameThreadDialog(
                initialTitle = dialog.originalTitle,
                externalError = dialog.errorMessage,
                onDismiss = activeViewModel::dismissRename,
                onConfirm = activeViewModel::submitRename,
            )
        }

        state.rowActions.deleteDialog?.let { dialog ->
            DeleteThreadConfirmDialog(
                message = dialog.message,
                onDismiss = activeViewModel::dismissDelete,
                onConfirm = activeViewModel::confirmDelete,
            )
        }

        state.rowActions.customSnoozeDialog?.let { dialog ->
            CustomSnoozeDialog(
                nowEpochMs = activeViewModel.currentClockEpochMs(),
                initialMode = dialog.initialMode,
                onDismiss = activeViewModel::dismissCustomSnooze,
                onSnooze = activeViewModel::submitCustomSnooze,
            )
        }

        state.rowActions.alert?.let { alert ->
            ThreadsActionAlertDialog(
                title = tr(alert.title),
                message = tr.message(alert.message),
                onDismiss = activeViewModel::dismissActionAlert,
            )
        }
    }
}

@Composable
private fun rememberLocalThreadsViewModel(coreClient: GoatCoreClient): ThreadsViewModel {
    val vmScope = remember(coreClient) {
        CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    }
    DisposableEffect(vmScope) {
        onDispose { vmScope.cancel() }
    }
    return rememberThreadsViewModel(coreClient = coreClient, scope = vmScope)
}
