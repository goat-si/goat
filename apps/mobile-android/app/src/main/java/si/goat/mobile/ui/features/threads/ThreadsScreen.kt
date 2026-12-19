package si.goat.mobile.ui.features.threads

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
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.FleetHubClient
import si.goat.mobile.core.FleetPreferences
import si.goat.mobile.ui.components.fleet.rememberFleetSelectionStore
import si.goat.mobile.core.FleetStatus
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.ThreadListActionCall
import si.goat.mobile.core.ThreadsFilterStore
import si.goat.mobile.core.ThreadsTerminalSummary
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatTerminalTarget
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.adaptive.keyboard.HardwareKeyboardCommand
import si.goat.mobile.ui.adaptive.keyboard.HardwareKeyboardCommandEffect
import si.goat.mobile.ui.adaptive.keyboard.THREAD_JUMP_COMMANDS
import si.goat.mobile.ui.adaptive.keyboard.threadJumpIndex
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatListSectionHeader
import si.goat.mobile.ui.components.GoatUndoToast
import si.goat.mobile.ui.components.LocalGoatHaptics
import si.goat.mobile.ui.components.NoOpGoatHapticEngine
import si.goat.mobile.ui.theme.GoatTheme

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
    fleetStore: si.goat.mobile.core.FleetSelectionStore = rememberFleetSelectionStore(),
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
) {
    val activeViewModel = viewModel ?: rememberLocalThreadsViewModel(coreClient)
    val state by activeViewModel.uiState.collectAsStateWithLifecycle()
    val colors = GoatTheme.colors
    val navigator = LocalGoatNavigator.current
    // RN ThreadsTabHeader.tsx:46-67 and threadKeyboardShortcuts.ts:17-43.
    if (navigator.stack.isEmpty() && si.goat.mobile.ui.workspace.LocalWorkspacePaneVisible.current) {
        if (!state.isSearchOpen) HardwareKeyboardCommandEffect(HardwareKeyboardCommand.FocusSearch) {
            activeViewModel.openSearch()
            true
        }
        if (!state.terminalsSelected) HardwareKeyboardCommandEffect(THREAD_JUMP_COMMANDS) { command ->
            if (navigator.stack.isNotEmpty()) return@HardwareKeyboardCommandEffect false
            val target = state.listItems.asSequence().filterIsInstance<ThreadListV2Entry.ThreadRow>()
                .elementAtOrNull(threadJumpIndex(command))?.thread
            if (target != null) {
                openThreadViaNavigatorOrCallback(navigator, target.environmentId, target.id, onOpenThread)
            }
            true
        }
    }
    val haptics = LocalGoatHaptics.current
    val hostView = LocalView.current
    val context = LocalContext.current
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
    val snoozePresets = remember(state.listItems.size, is24Hour) {
        resolveDefaultSnoozePresets(nowEpochMs = activeViewModel.currentClockEpochMs(), is24Hour = is24Hour)
    }

    val onSetHub: ((String) -> Unit)? = if (coreClient is FleetHubClient) {
        activeViewModel::setFleetHub
    } else {
        null
    }
    val onManageMachines: (() -> Unit)? = if (navigator.canOpen(GoatRouteName.SettingsEnvironments)) {
        { navigator.openEnvironmentsSettings() }
    } else {
        null
    }

    val hubEnvironments = state.fleetMachines.map { machine ->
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
    val preferredHubId = selectHubEnvironmentId(hubEnvironments, state.fleetHubId)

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

        ThreadsFilterRow(
            state = state,
            onSelectMachine = activeViewModel::selectMachine,
            onTogglePinMachine = activeViewModel::togglePinMachine,
            onSetFleetHub = onSetHub,
            onToggleTerminals = activeViewModel::toggleTerminals,
            onSelectProject = activeViewModel::selectProject,
            onResetFilters = activeViewModel::resetThreadFilters,
        )

        val savedDrafts = si.goat.mobile.features.newtask.rememberNewTaskPendingDrafts(coreClient)
        if (!state.terminalsSelected && savedDrafts.isNotEmpty() && state.listItems.isEmpty()) {
            si.goat.mobile.features.newtask.NewTaskPendingDraftSection(coreClient, savedDrafts)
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
                modifier = Modifier.weight(1f),
            )
        } else if (state.allThreads.isEmpty() && state.listItems.isEmpty()) {
            ThreadsCatalogEmptyBody(
                catalogInput = state.toCatalogEmptyInput(),
                projectCount = state.availableProjects.size,
                selectedMachineId = state.selectedMachineId,
                feedbackMessage = state.feedbackMessage,
                onDismissFeedback = activeViewModel::dismissFeedback,
                onRetry = activeViewModel::refresh,
                modifier = Modifier.weight(1f),
            )
        } else if (state.listItems.isEmpty()) {
            ThreadsFilteredEmptyBody(
                state = state,
                modifier = Modifier.weight(1f),
            )
        } else {

        // RN HomeScreen.tsx:1048-1055 & state/use-environment-pull-refresh.ts:38-42:
        // pull to refresh with light haptic impact on start.
        PullToRefreshBox(
            isRefreshing = state.isRefreshing,
            onRefresh = {
                if (haptics !== NoOpGoatHapticEngine) {
                    haptics.lightTap()
                } else {
                    hostView.performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP)
                }
                activeViewModel.pullRefresh()
            },
            modifier = Modifier
                .weight(1f)
                .fillMaxSize()
                .background(colors.screen),
        ) {
            LazyColumn(
                modifier = Modifier
                    .fillMaxSize()
                    .background(colors.screen),
                contentPadding = PaddingValues(
                    top = 4.dp,
                    bottom = si.goat.mobile.ui.workspace.LocalWorkspaceDockClearance.current +
                        if (state.rowActions.undoNotice != null) 156.dp else 16.dp,
                ),
            ) {
                if (state.feedbackMessage != null) {
                    item(key = "threads-feedback", contentType = "feedback") {
                        GoatFeedbackBanner(
                            message = state.feedbackMessage.orEmpty(),
                            isWarning = true,
                            onDismiss = activeViewModel::dismissFeedback,
                        )
                    }
                }

                if (savedDrafts.isNotEmpty()) {
                    item(key = "threads-pending-drafts", contentType = "pending-drafts") {
                        si.goat.mobile.features.newtask.NewTaskPendingDraftSection(coreClient, savedDrafts)
                    }
                }
                items(
                    items = state.listItems,
                    key = { entry -> entry.key },
                    contentType = { entry -> entry::class.simpleName ?: "entry" },
                ) { entry ->
                    when (entry) {
                        is ThreadListV2Entry.PriorityHeader -> ThreadListV2PriorityHeader(
                            entry = entry,
                            onMarkAllRead = activeViewModel::markAllPriorityRead,
                            onClearRead = activeViewModel::clearReadPriority,
                        )

                        is ThreadListV2Entry.ThreadsDivider -> GoatListSectionHeader(label = "Threads")

                        is ThreadListV2Entry.PendingRow -> ThreadListV2PendingRow(
                            entry = entry,
                            onSelectDraft = {
                                val draftRoute = GoatRoute.Thread(
                                    GoatThreadTarget.Draft(
                                        GoatThreadDraft(
                                            environmentId = entry.draft.environmentId,
                                            projectId = entry.draft.projectKey,
                                        ),
                                    ),
                                )
                                if (navigator.canDraw(draftRoute)) {
                                    navigator.selectDetail(draftRoute)
                                }
                            },
                            onDiscardDraft = if (ThreadListActionCall.DISCARD_DRAFT in state.availableActionCalls) {
                                { activeViewModel.discardPendingDraft(entry.draft.key) }
                            } else {
                                null
                            },
                            swipeRevealed = state.rowActions.revealedSwipeRowKey == entry.key,
                            onSwipeRevealedChange = { revealed ->
                                activeViewModel.setRevealedSwipeRow(if (revealed) entry.key else null)
                            },
                        )

                        is ThreadListV2Entry.ThreadRow -> {
                            val actionContext = ThreadRowActionContext(
                                entry = entry,
                                metadata = state.metadataByThreadId[entry.thread.id],
                                availableCalls = state.availableActionCalls,
                                snoozePresets = snoozePresets,
                                workingShelfEnabled = state.workingShelfEnabled,
                                canMoveUp = entry.canMoveUp,
                                canMoveDown = entry.canMoveDown,
                                canStartThreadOnBranch = canStartThreadOnBranch,
                            )
                            ThreadListV2Row(
                                entry = entry,
                                onOpenThread = {
                                    openThreadViaNavigatorOrCallback(
                                        navigator = navigator,
                                        environmentId = entry.thread.environmentId,
                                        threadId = entry.thread.id,
                                        fallback = onOpenThread,
                                    )
                                },
                                onOpenPullRequest = { route ->
                                    if (navigator.canOpen(route.name)) {
                                        navigator.navigate(route)
                                    }
                                },
                                onDismissWoke = if (state.hasPrioritySeam) {
                                    { activeViewModel.acknowledgeThreadWoke(entry.thread.id) }
                                } else {
                                    null
                                },
                                swipeModel = ThreadRowActionResolver.resolveSwipe(actionContext),
                                menuEntries = ThreadRowActionResolver.resolveMenu(actionContext),
                                swipeRevealed = state.rowActions.revealedSwipeRowKey == entry.key,
                                onSwipeRevealedChange = { revealed ->
                                    activeViewModel.setRevealedSwipeRow(if (revealed) entry.key else null)
                                },
                                menuExpanded = state.rowActions.openMenuRowKey == entry.key,
                                onMenuExpandedChange = { open ->
                                    activeViewModel.setOpenMenuRow(if (open) entry.key else null)
                                },
                                onRowAction = { action ->
                                    activeViewModel.performRowAction(
                                        action = action,
                                        entry = entry,
                                        onCopyText = copyToClipboard,
                                        onNewThreadOnBranch = { envId, branch ->
                                            val route = GoatRoute.Thread(
                                                GoatThreadTarget.Draft(
                                                    GoatThreadDraft(
                                                        environmentId = envId,
                                                        extras = mapOf("branch" to branch),
                                                    ),
                                                ),
                                            )
                                            if (navigator.canDraw(route)) {
                                                navigator.selectDetail(route)
                                            }
                                        },
                                        onOpenThread = { newId ->
                                            openThreadViaNavigatorOrCallback(
                                                navigator = navigator,
                                                environmentId = entry.thread.environmentId,
                                                threadId = newId,
                                                fallback = onOpenThread,
                                            )
                                        },
                                    )
                                },
                            )
                        }

                        is ThreadListV2Entry.LaunchGroupRow -> ThreadListV2LaunchGroupRow(
                            entry = entry,
                            onToggle = activeViewModel::toggleLaunchGroup,
                        )

                        is ThreadListV2Entry.LaunchMoreRow -> ThreadListV2LaunchMoreRow(
                            entry = entry,
                            onShowMore = activeViewModel::showMoreLaunchChildren,
                        )

                        is ThreadListV2Entry.ShelfHeader -> ThreadListV2ShelfHeader(
                            entry = entry,
                            onToggle = {
                                when (entry.kind) {
                                    ThreadListV2ShelfKind.WORKING -> activeViewModel.toggleWorkingShelf()
                                    ThreadListV2ShelfKind.SNOOZED -> activeViewModel.toggleSnoozedShelf()
                                    ThreadListV2ShelfKind.SETTLED -> activeViewModel.toggleSettledShelf()
                                }
                            },
                        )
                    }
                }

                if (state.paging.isVisible) {
                    item(key = "threads-paging-footer", contentType = "paging-footer") {
                        ThreadListV2ShowMoreFooter(
                            paging = state.paging,
                            onLoadMore = activeViewModel::loadMore,
                            onShowLess = activeViewModel::showLess,
                        )
                    }
                }
            }
        }
        }
        }

        // RN features/home/ThreadUndoNotice.tsx:73-99 — floating bottom undo toast clearing the FAB.
        state.rowActions.undoNotice?.let { notice ->
            GoatUndoToast(
                message = notice.message,
                onAction = activeViewModel::undoLastAction,
                onDismiss = activeViewModel::dismissUndoNotice,
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .padding(bottom = 80.dp),
            )
        }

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
                title = alert.title,
                message = alert.message,
                onDismiss = activeViewModel::dismissActionAlert,
            )
        }
    }
}

private fun openThreadViaNavigatorOrCallback(
    navigator: GoatNavigator,
    environmentId: String,
    threadId: String,
    fallback: (String) -> Unit,
) {
    val route = GoatRoute.Thread(
        GoatThreadTarget.Existing(GoatThreadRef(environmentId = environmentId, threadId = threadId)),
    )
    if (navigator.canDraw(route)) {
        navigator.selectDetail(route)
    } else {
        fallback(threadId)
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

private fun resolveNewTerminalAction(
    navigator: GoatNavigator,
    explicitOnNewTerminal: (() -> Unit)?,
    defaultEnvironmentId: String,
): (() -> Unit)? {
    if (explicitOnNewTerminal != null) return explicitOnNewTerminal
    val route = GoatRoute.ThreadTerminal(
        ref = GoatThreadRef(environmentId = defaultEnvironmentId, threadId = ""),
        terminal = GoatTerminalTarget.New,
    )
    return if (navigator.canDraw(route)) {
        { navigator.navigate(route) }
    } else {
        null
    }
}

private fun resolveOpenTerminalAction(
    navigator: GoatNavigator,
): ((ThreadsTerminalSummary) -> Unit)? {
    if (!navigator.canOpen(GoatRouteName.ThreadTerminal)) return null
    return { summary ->
        val route = GoatRoute.ThreadTerminal(
            ref = GoatThreadRef(environmentId = summary.environmentId, threadId = summary.threadId),
            terminal = GoatTerminalTarget.Existing(terminalId = summary.sessionId),
        )
        if (navigator.canDraw(route)) {
            navigator.navigate(route)
        }
    }
}

private fun GoatNavigator.openEnvironmentsSettings(): Boolean {
    val page = GoatRoute.settingsPageRoute(GoatRouteName.SettingsEnvironments) ?: return false
    return if (canOpen(GoatRouteName.Settings)) openSettings(page) else navigate(page)
}
