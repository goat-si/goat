package si.goat.mobile.navigation

import android.content.Context
import si.goat.mobile.designsystem.components.GoatDockField
import android.os.Handler
import android.os.Looper
import android.widget.Toast
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalOnBackPressedDispatcherOwner
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.merge
import kotlinx.coroutines.launch
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.features.bots.BotRosterSnapshot
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.transport.FleetKeyValueStore
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.inboxActionableBadgeCount
import si.goat.mobile.core.models.LibrarySectionId
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.pairing.pairing.ConnectHubIntent
import si.goat.mobile.features.artifacts.ArtifactNoticeOverlay
import si.goat.mobile.features.library.projects.IncomingShareIntentInbox
import si.goat.mobile.features.library.projects.ProvideQrApprovalLauncher
import si.goat.mobile.features.threads.newtask.addShare
import si.goat.mobile.features.threads.newtask.isEmpty
import si.goat.mobile.features.threads.newtask.rememberNewTaskFlow
import si.goat.mobile.features.voice.GlobalVoiceInputControl
import si.goat.mobile.features.adaptive.AdaptiveWorkspaceRoot
import si.goat.mobile.designsystem.components.GoatFloatingDockLayout
import si.goat.mobile.designsystem.components.isKeyboardOverWindow
import si.goat.mobile.features.bots.tab.BotsScreen
import si.goat.mobile.features.bots.tab.BotsSearchHeader
import si.goat.mobile.features.bots.tab.BotsTabHeaderTrailing
import si.goat.mobile.features.bots.tab.botsSearchAction
import si.goat.mobile.features.inbox.FailClosedInboxBiometricAuthorizer
import si.goat.mobile.features.inbox.InboxBiometricAuthorizer
import si.goat.mobile.features.inbox.InboxHistoryHeader
import si.goat.mobile.features.inbox.InboxScreen
import si.goat.mobile.features.inbox.InboxTabHeaderTitle
import si.goat.mobile.features.inbox.LocalInboxBiometricAuthorizer
import si.goat.mobile.features.library.memory.LibraryDestination
import si.goat.mobile.features.library.memory.LibrarySearchState
import si.goat.mobile.features.library.memory.LibrarySearchHeader
import si.goat.mobile.features.library.memory.LibraryTabHeaderTrailing
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.list.WorkspaceSearchHeader
import si.goat.mobile.features.settings.SettingsSuiteRoutes
import si.goat.mobile.features.threads.list.ThreadsScreen
import si.goat.mobile.features.threads.list.ThreadsTabFilter
import si.goat.mobile.features.threads.list.ThreadsTabHeaderTitle
import si.goat.mobile.features.threads.list.ThreadsTabHeaderTrailing
import si.goat.mobile.designsystem.theme.GoatTheme

/**
 * Bottom clearance the floating dock needs below a tab's list (RN WorkspaceFloatingDockClearanceContext,
 * WorkspaceRootScreen.android.tsx:183-209). Tab bodies apply it as list content padding.
 */
val LocalWorkspaceDockClearance = staticCompositionLocalOf { 0.dp }

/**
 * The workspace (RN `Home` with `WorkspaceRootScreen.android.tsx`) for every window size. Lane A10's
 * [AdaptiveWorkspaceRoot] draws the rail, list and detail column on wide windows and this shell's phone layout
 * (the navigation host with the tab header, retained tab panes and the floating dock) on compact ones. The
 * account menu sits over both. Navigation state lives in [navigation] (an activity ViewModel in the app), the tab
 * view models in [WorkspaceTabViewModelsHolder], so both survive rotation and a system dark-mode switch.
 */
@Composable
fun GoatWorkspaceApp(
    coreClient: GoatCoreClient,
    cutoverStateFlow: StateFlow<CutoverMigrationState> = remember {
        MutableStateFlow(CutoverMigrationState.NoLegacyData)
    },
    onRetryCutover: () -> Unit = {},
    isPreviewDemoActive: Boolean = false,
    onTogglePreviewDemo: (() -> Unit)? = null,
    biometricAuthorizer: InboxBiometricAuthorizer = remember { FailClosedInboxBiometricAuthorizer() },
    navigation: GoatNavigationState = remember { GoatNavigationState() },
    modifier: Modifier = Modifier,
) {
    WorkspaceFleetSelection { storage ->
        WorkspaceContent(
            coreClient, cutoverStateFlow, onRetryCutover, isPreviewDemoActive,
            onTogglePreviewDemo, biometricAuthorizer, navigation, modifier, storage,
        )
    }
}

@Composable
private fun WorkspaceContent(
    coreClient: GoatCoreClient,
    cutoverStateFlow: StateFlow<CutoverMigrationState>,
    onRetryCutover: () -> Unit,
    isPreviewDemoActive: Boolean,
    onTogglePreviewDemo: (() -> Unit)?,
    biometricAuthorizer: InboxBiometricAuthorizer,
    navigation: GoatNavigationState,
    modifier: Modifier,
    storage: FleetKeyValueStore,
) {
    val holder: WorkspaceTabViewModelsHolder = viewModel()
    val navigator = holder.navigator(navigation, coreClient, isPreviewDemoActive)
    val fleet = rememberWorkspaceFleet()
    val tabs = holder.models(coreClient, cutoverStateFlow, isPreviewDemoActive, navigator, storage, fleet.store)
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    DisposableEffect(holder, lifecycle) {
        holder.appIsActive = { lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED) }
        onDispose { holder.appIsActive = { false } }
    }
    LaunchedEffect(tabs.bots) { tabs.bots.observeFleet() }
    val botsVisible = navigator.selectedTab == WorkspaceTab.BOTS && navigator.stack.isEmpty()
    SideEffect { tabs.bots.updateVisibility(botsVisible) }
    val latestRetry by rememberUpdatedState(onRetryCutover)
    SideEffect {
        holder.retryCutover = { latestRetry() }
        holder.biometricAuthorizer = biometricAuthorizer
    }
    LaunchedEffect(tabs, isPreviewDemoActive) { tabs.updatePreviewDemoActive(isPreviewDemoActive) }

    val keyboard = LocalSoftwareKeyboardController.current
    val focusManager = LocalFocusManager.current
    DisposableEffect(navigator, keyboard, focusManager) {
        navigator.effects = GoatNavigatorEffects(dismissKeyboard = {
            focusManager.clearFocus()
            keyboard?.hide()
        })
        onDispose { navigator.effects = GoatNavigatorEffects.None }
    }
    // Links the activity received (cold start, onNewIntent) open once the registry exists (App.tsx:231-257).
    LaunchedEffect(navigator) {
        snapshotFlow { navigation.pendingLinkCount }.collect {
            navigation.takePendingLinks().forEach { navigator.open(it) }
        }
    }
    // Track last opened thread ID across the session (`S1-04`).
    val topThreadId = navigator.stack.asReversed()
        .firstNotNullOfOrNull { (it.route as? GoatRoute.Thread)?.threadRef?.threadId?.takeIf(String::isNotBlank) }
    SideEffect {
        if (topThreadId != null) holder.lastOpenedThreadId = topThreadId
    }
    // Hand off incoming Android ACTION_SEND / ACTION_SEND_MULTIPLE shares into a NewTaskDraft (`S1-03` / `P1-3`).
    val newTaskFlow = rememberNewTaskFlow(coreClient)
    val context = LocalContext.current
    val pendingShares by IncomingShareIntentInbox.pendingFlow.collectAsStateWithLifecycle()
    fun isDraftRouteOpen() = navigator.stack.any { (it.route as? GoatRoute.Thread)?.target is GoatThreadTarget.Draft }
    fun openShare() {
        // Asked again: another window may have taken it meanwhile. Nothing below suspends, so a share is taken once.
        val share = IncomingShareIntentInbox.pending().firstOrNull() ?: return
        // The open draft shows what waits (ParkedShareNotice).
        if (isDraftRouteOpen()) return
        val targetEnv = fleet.selection.selectedMachineId
            ?: coreClient.workspace.value.hosts.firstOrNull { it.isActive }?.id
            ?: coreClient.workspace.value.hosts.firstOrNull()?.id
        val draft = GoatThreadDraft(environmentId = targetEnv)
        val draftRoute = GoatRoute.Thread(GoatThreadTarget.Draft(draft))
        if (navigator.canDraw(draftRoute) && !navigator.asksUnsavedForm(::openShare)) {
            if (share.warnings.isNotEmpty()) Toast.makeText(context, share.warnings.joinToString(" "), Toast.LENGTH_LONG).show()
            val hasContent = !share.isEmpty && newTaskFlow.addShare(draft.requestId, share)
            // The draft is on disk before the share is dropped, so a kill in between loses neither.
            if (hasContent) newTaskFlow.store.flush()
            IncomingShareIntentInbox.consume(share.id)
            if (hasContent) navigator.navigate(draftRoute)
        }
    }
    // A share that had to wait for a form opens when the form is gone.
    LaunchedEffect(navigator, newTaskFlow, pendingShares.firstOrNull()?.id, isDraftRouteOpen(), navigator.unsavedForms.isEmpty()) { openShare() }
    // A push can name its machine by an id this phone learns only when that machine connects.
    if (navigator.awaitsMachine) LaunchedEffect(navigator, coreClient) {
        merge(coreClient.workspace.map { it.hosts }.distinctUntilChanged(), coreClient.newTaskCatalog).collect { navigator.followMachineIds() }
    }

    // A link can open its thread before the bots of that computer are known.
    navigator.linkedThread?.let { ref ->
        LaunchedEffect(navigator, coreClient, ref) {
            listOfNotNull(coreClient.workspace, (coreClient as? ThreadsListClient)?.threadsListMetadata).merge()
                .first { navigation.botChatOf(ref) != null }
            navigator.followBotChat()
        }
    }

    val librarySearch = remember(coreClient) { LibrarySearchState() }
    val threadsTabFilter by holder.threadsTabFilterState.filterFlow.collectAsStateWithLifecycle()
    val hooks = rememberLazyWorkspaceComposerHooks(
        navigator = navigator,
        coreClient = coreClient,
        selectedMachineId = fleet.selection.selectedMachineId,
        terminalsFilterOn = threadsTabFilter == ThreadsTabFilter.TERMINALS,
    )
    var menuOpen by rememberSaveable { mutableStateOf(false) }
    // What the phone dock covers at the bottom, for the dictation pill's floor (0 without a dock).
    var dockCovers by remember { mutableStateOf(0.dp) }
    val mainHandler = remember { Handler(Looper.getMainLooper()) }
    val openThread: (String) -> Unit = remember(navigator, coreClient, mainHandler) {
        { threadId: String ->
            // An id that several computers have opens nothing: it would be a guess.
            val ref = threadId.takeIf { it.isNotBlank() }?.let { placeThread(it, coreClient.workspace.value) }
            if (ref != null) {
                val route = GoatRoute.Thread(GoatThreadTarget.Existing(ref))
                if (Looper.myLooper() == Looper.getMainLooper()) {
                    navigator.selectDetail(route)
                } else {
                    mainHandler.post { navigator.selectDetail(route) }
                }
            }
        }
    }
    val onOpenAccount: () -> Unit = remember { { menuOpen = true } }
    val onDockCoversChange: (Dp) -> Unit = remember { { dockCovers = it } }
    val tabBody: @Composable (WorkspaceTab) -> Unit = remember(
        navigator, coreClient, tabs, cutoverStateFlow, onRetryCutover,
        isPreviewDemoActive, onTogglePreviewDemo, openThread, librarySearch,
    ) {
        { tab ->
            WorkspaceTabBody(
                tab, navigator, coreClient, tabs, cutoverStateFlow, onRetryCutover,
                isPreviewDemoActive, onTogglePreviewDemo, openThread, librarySearch,
            )
        }
    }
    val header: @Composable (WorkspaceTab) -> Unit = remember(
        coreClient, tabs, fleet, navigator, librarySearch, onOpenAccount,
    ) {
        { tab ->
            WorkspaceScopedTabHeader(tab, coreClient, tabs, fleet, navigator, librarySearch, onOpenAccount)
        }
    }
    val withHeader: @Composable (WorkspaceTab) -> Unit = remember(header, tabBody) {
        { tab ->
            Column(Modifier.fillMaxSize().background(GoatTheme.colors.screen)) {
                header(tab)
                Box(Modifier.weight(1f).fillMaxWidth()) { tabBody(tab) }
            }
        }
    }
    val homeContent: @Composable (WorkspaceTab) -> Unit = remember(withHeader) {
        { tab -> if (tab != WorkspaceTab.THREADS && tab != WorkspaceTab.BOTS) withHeader(tab) }
    }
    val compactContent: @Composable () -> Unit = remember(navigator, coreClient, hooks, header, tabBody, onDockCoversChange) {
        {
            GoatNavigationHost(navigator = navigator) {
                WorkspacePhoneHome(navigator, coreClient, hooks, header, tabBody, onDockCoversChange)
            }
        }
    }

    // One machine selection for the shell and every tab body (RN fleetModel.ts useFleetUiState).
    Box(modifier.fillMaxSize()) {
        CompositionLocalProvider(
            LocalWorkspaceFleet provides fleet,
            LocalInboxBiometricAuthorizer provides biometricAuthorizer,
        ) {
            // RN's app-root dictation control (App.tsx:479, GlobalVoiceInputControl.tsx:33-72, lane 11F): the edge
            // dictation pill shows while an unfocused composer's dictation is active, over phone and split layouts.
            GlobalVoiceInputControl(minBottomOffset = dictationPillFloor(dockCovers, dockShowing = navigator.stack.isEmpty())) {
                ProvideQrApprovalLauncher(coreClient) {
                    WorkspaceAdaptiveShell(
                        navigator = navigator,
                        coreClient = coreClient,
                        onStartNewTask = hooks.startNewTask,
                        sidebar = withHeader,
                        homeContent = homeContent,
                        compactContent = compactContent,
                        // The open account menu is modal: TalkBack reaches only the menu (AccountMenuPopover.tsx:226
                        // accessibilityViewIsModal; pass-6 N7-504).
                        modifier = if (menuOpen) Modifier.clearAndSetSemantics { } else Modifier,
                    )
                }
                // Inside, so a running dictation keeps its pill above the open menu.
                WorkspaceAccountMenu(menuOpen, { menuOpen = false }, navigator, coreClient, hooks)
            }
        }
        // Lane A12's save, restore, delete and share notices over the whole stack (RN Stack.tsx:587, pass-8 N9-303).
        ArtifactNoticeOverlay(Modifier.align(Alignment.BottomCenter))
    }
}

@Composable
private fun WorkspaceAdaptiveShell(
    navigator: GoatNavigator,
    coreClient: GoatCoreClient,
    onStartNewTask: (() -> Unit)?,
    sidebar: @Composable (WorkspaceTab) -> Unit,
    homeContent: @Composable (WorkspaceTab) -> Unit,
    compactContent: @Composable () -> Unit,
    modifier: Modifier = Modifier,
) {
    val inboxBadgeCount by remember(coreClient) {
        if (coreClient is InboxQueueClient) {
            coreClient.inboxQueue.map(::inboxActionableBadgeCount).distinctUntilChanged()
        } else {
            coreClient.workspace.map { it.needsYouCount }.distinctUntilChanged()
        }
    }.collectAsStateWithLifecycle(
        initialValue = if (coreClient is InboxQueueClient) {
            inboxActionableBadgeCount(coreClient.inboxQueue.value)
        } else {
            coreClient.workspace.value.needsYouCount
        },
    )
    AdaptiveWorkspaceRoot(
        navigator = navigator,
        coreClient = coreClient,
        inboxBadgeCount = inboxBadgeCount,
        onStartNewTask = onStartNewTask,
        sidebar = sidebar,
        homeContent = homeContent,
        compactContent = compactContent,
        modifier = modifier,
    )
}

@Composable
internal fun rememberLazyWorkspaceComposerHooks(
    navigator: GoatNavigator,
    coreClient: GoatCoreClient,
    selectedMachineId: String?,
    terminalsFilterOn: Boolean = false,
): WorkspaceComposerHooks {
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val canStart = navigator.canOpen(GoatRouteName.Thread) && (!coreClient.supportsNewTaskCatalog ||
        (navigator.canDraw(GoatRoute.Thread(GoatThreadTarget.Draft(GoatThreadDraft()))) &&
            navigator.canOpen(GoatRouteName.NewTaskProject)))
    return remember(navigator, coreClient, selectedMachineId, terminalsFilterOn, canStart, scope, context) {
        WorkspaceComposerHooks(
            startNewTask = if (!canStart) null else ({
                val machineName = coreClient.workspace.value.hosts
                    .firstOrNull { it.id == selectedMachineId }
                    ?.name
                scope.launch {
                    startWorkspaceThread(navigator, coreClient, machineName) { message ->
                        navigator.state.dockDraft.keep()
                        Toast.makeText(context, message, Toast.LENGTH_LONG).show()
                    }
                }
            }),
            openTerminalLauncher = newTerminalLauncher(navigator, selectedMachineId),
            terminalsFilterOn = terminalsFilterOn,
            selectedMachineId = selectedMachineId,
        )
    }
}

private data class ThreadsHeaderTitleSlice(
    val connectionState: CoreConnectionState,
    val isOffline: Boolean,
    val isLoading: Boolean,
    val hasMachines: Boolean,
)

@Composable
private fun WorkspaceScopedTabHeader(
    tab: WorkspaceTab,
    coreClient: GoatCoreClient,
    tabs: WorkspaceTabViewModels,
    fleet: WorkspaceFleet,
    navigator: GoatNavigator,
    librarySearch: LibrarySearchState,
    onOpenAccount: () -> Unit,
) {
    val accountInitial by remember(coreClient) {
        coreClient.workspace.map { it.accountInitial }.distinctUntilChanged()
    }.collectAsStateWithLifecycle(initialValue = coreClient.workspace.value.accountInitial)
    val slotTrailing = WorkspaceTabHeaderSlots.trailing(tab, tabs)
    val slotTitle = WorkspaceTabHeaderSlots.title(tab, tabs)
    val threadsSearchOpen = if (tab == WorkspaceTab.THREADS) {
        val threadsVm = tabs.threads
        remember(threadsVm) {
            threadsVm.uiState.map { it.isSearchOpen }.distinctUntilChanged()
        }.collectAsStateWithLifecycle(initialValue = threadsVm.uiState.value.isSearchOpen).value
    } else {
        false
    }
    val librarySearchOpen = librarySearch.snapshot.collectAsStateWithLifecycle().value.searchOpen
    WorkspaceTabHeader(
        title = stringResource(tab.labelRes),
        accountInitial = accountInitial,
        onOpenAccount = onOpenAccount,
        trailingAction = slotTrailing ?: when (tab) {
            WorkspaceTab.BOTS -> {
                { BotsScopedHeaderTrailing(coreClient, tabs) }
            }
            WorkspaceTab.THREADS -> {
                {
                    ThreadsTabHeaderTrailing(onOpenSearch = tabs.threads::openSearch)
                }
            }
            WorkspaceTab.INBOX -> {
                { InboxHistoryHeader(navigator) }
            }
            WorkspaceTab.LIBRARY -> {
                { LibraryTabHeaderTrailing(librarySearch) }
            }
        },
        search = if (tab == WorkspaceTab.THREADS && threadsSearchOpen) {
            {
                val threadsVm = tabs.threads
                val searchQuery by remember(threadsVm) {
                    threadsVm.uiState.map { it.searchQuery }.distinctUntilChanged()
                }.collectAsStateWithLifecycle(initialValue = threadsVm.uiState.value.searchQuery)
                WorkspaceSearchHeader(
                    query = searchQuery,
                    onQueryChange = threadsVm::updateSearchQuery,
                    onClear = { threadsVm.updateSearchQuery("") },
                    onCancelSearch = threadsVm::cancelSearch,
                )
            }
        } else if (tab == WorkspaceTab.BOTS && tabs.bots.searchOpen) {
            { BotsSearchHeader(tabs.bots) }
        } else if (tab == WorkspaceTab.LIBRARY && librarySearchOpen) {
            { LibrarySearchHeader(librarySearch) }
        } else {
            null
        },
        titleSlot = slotTitle ?: when (tab) {
            WorkspaceTab.BOTS -> {
                { BotsScopedHeaderTitle(coreClient, tabs, fleet, navigator) }
            }
            WorkspaceTab.THREADS -> {
                {
                    val threadsVm = tabs.threads
                    val slice by remember(threadsVm) {
                        threadsVm.uiState.map { state ->
                            ThreadsHeaderTitleSlice(
                                connectionState = state.connectionState,
                                isOffline = state.isOffline,
                                isLoading = state.isLoading,
                                hasMachines = state.fleetMachines.isNotEmpty(),
                            )
                        }.distinctUntilChanged()
                    }.collectAsStateWithLifecycle(
                        initialValue = with(threadsVm.uiState.value) {
                            ThreadsHeaderTitleSlice(
                                connectionState = connectionState,
                                isOffline = isOffline,
                                isLoading = isLoading,
                                hasMachines = fleetMachines.isNotEmpty(),
                            )
                        },
                    )
                    ThreadsTabHeaderTitle(
                        connectionState = slice.connectionState,
                        isOffline = slice.isOffline,
                        isLoading = slice.isLoading,
                        hasMachines = slice.hasMachines,
                    )
                }
            }
            WorkspaceTab.INBOX -> {
                { InboxScopedHeaderTitle(coreClient) }
            }
            WorkspaceTab.LIBRARY -> null
        },
    )
}

@Composable
private fun BotsScopedHeaderTrailing(
    coreClient: GoatCoreClient,
    tabs: WorkspaceTabViewModels,
) {
    val hasHosts by remember(coreClient) {
        coreClient.workspace.map { it.hosts.isNotEmpty() }.distinctUntilChanged()
    }.collectAsStateWithLifecycle(initialValue = coreClient.workspace.value.hosts.isNotEmpty())
    if (hasHosts || tabs.bots.canPair()) {
        val apps by tabs.bots.connectApps.state.collectAsStateWithLifecycle()
        val bots = tabs.bots
        BotsTabHeaderTrailing(
            onSearch = botsSearchAction(coreClient, bots),
            showReauthDot = apps.view.showReauthDot,
            onConnectApps = if (hasHosts) ({ bots.connectAppsOpen = true }) else null,
        ) {
            val roster = (coreClient as? GoatBotRosterClient)?.botRoster?.value ?: BotRosterSnapshot()
            tabs.bots.openNewBot(coreClient.workspace.value, roster)
        }
    }
}

@Composable
private fun BotsScopedHeaderTitle(
    coreClient: GoatCoreClient,
    tabs: WorkspaceTabViewModels,
    fleet: WorkspaceFleet,
    navigator: GoatNavigator,
) {
    val hostsSnapshot by remember(coreClient) {
        coreClient.workspace.distinctUntilChanged { a, b -> a.hosts == b.hosts }
    }.collectAsStateWithLifecycle(initialValue = coreClient.workspace.value)
    val pill = botsMachinePillTitle(hostsSnapshot, fleet, navigator) {
        tabs.bots.openFleet(coreClient.workspace.value)
    }
    if (pill != null) {
        pill()
    } else {
        si.goat.mobile.designsystem.components.GoatHeaderTitle(stringResource(WorkspaceTab.BOTS.labelRes))
    }
}

@Composable
private fun InboxScopedHeaderTitle(coreClient: GoatCoreClient) {
    val inboxCount by remember(coreClient) {
        if (coreClient is InboxQueueClient) {
            coreClient.inboxQueue.map(::inboxActionableBadgeCount).distinctUntilChanged()
        } else {
            coreClient.workspace.map { it.needsYouCount }.distinctUntilChanged()
        }
    }.collectAsStateWithLifecycle(
        initialValue = if (coreClient is InboxQueueClient) {
            inboxActionableBadgeCount(coreClient.inboxQueue.value)
        } else {
            coreClient.workspace.value.needsYouCount
        },
    )
    InboxTabHeaderTitle(count = inboxCount)
}

/** One tab's body, with RN's entry points: threads, bots, pairing and Library sections through the navigator. */
@Composable
private fun WorkspaceTabBody(
    tab: WorkspaceTab,
    navigator: GoatNavigator,
    coreClient: GoatCoreClient,
    tabs: WorkspaceTabViewModels,
    cutoverStateFlow: StateFlow<CutoverMigrationState>,
    onRetryCutover: () -> Unit,
    isPreviewDemoActive: Boolean,
    onTogglePreviewDemo: (() -> Unit)?,
    openThread: (String) -> Unit,
    librarySearch: LibrarySearchState,
) {
    // Entry points whose RN route has no registered screen are hidden (null), never a substitute (pass-3 N1-03).
    // RN's pairing entry is Add Environment over Settings (BotsTabScreen.tsx:768-770).
    val openPairing: ((ConnectHubIntent?) -> Unit)? = pairingEntryWithIntent(navigator)
    // Only sections with a registered RN destination are navigable; RN's Library has no Archive section
    // (LibraryTabScreen.tsx:383-385), so the old switch to the Threads archive filter is gone.
    val navigableLibrarySections = workspaceNavigableLibrarySections(navigator::canOpen)
    val onSelectLibrarySection: (LibrarySectionId?) -> Unit = { section ->
        if (section == LibrarySectionId.PULL_REQUESTS) navigator.navigate(GoatRoute.PullRequests)
    }
    TabContentHost(
        selectedTab = tab,
        coreClient = coreClient,
        tabViewModels = tabs,
        cutoverStateFlow = cutoverStateFlow,
        onRetryCutover = onRetryCutover,
        isPreviewDemoActive = isPreviewDemoActive,
        onTogglePreviewDemo = onTogglePreviewDemo,
        onOpenPairing = openPairing,
        onOpenThread = openThread,
        navigator = navigator,
        onSelectLibrarySection = onSelectLibrarySection,
        navigableLibrarySections = navigableLibrarySections,
        librarySearch = librarySearch,
    )
}

/** The phone layout (RN WorkspaceRootScreen.android.tsx:126-175): header, retained tab panes and the dock. */
@Composable
private fun WorkspacePhoneHome(
    navigator: GoatNavigator,
    coreClient: GoatCoreClient,
    hooks: WorkspaceComposerHooks,
    header: @Composable (WorkspaceTab) -> Unit,
    tabBody: @Composable (WorkspaceTab) -> Unit,
    onDockCovers: (Dp) -> Unit,
) {
    val selectedTab = navigator.selectedTab
    DisposableEffect(Unit) { onDispose { onDockCovers(0.dp) } }
    val router = remember { WorkspaceHomeBackRouter() }
    val homeBack = checkNotNull(LocalOnBackPressedDispatcherOwner.current)
    val lifecycleOwner = LocalLifecycleOwner.current
    DisposableEffect(homeBack, router) {
        homeBack.onBackPressedDispatcher.addCallback(lifecycleOwner, router)
        onDispose { router.remove() }
    }
    SideEffect {
        router.selectedTab = selectedTab
        router.onFallback = { navigator.selectTab(it) }
        router.refresh()
    }
    val composer = resolveDockComposer(
        tab = selectedTab,
        settingsOpen = navigator.isSettingsOpen,
        canMessageGoat = navigator.canDraw(GoatRoute.GoatBot()),
        canStartNewTask = hooks.startNewTask != null,
        terminalsFilterOn = hooks.terminalsFilterOn,
        canOpenTerminalLauncher = hooks.openTerminalLauncher != null,
    )
    val onComposer: () -> Unit = {
        when (composer) {
            DockComposer.MESSAGE_GOAT -> {
                val rosterSnap = (coreClient as? si.goat.mobile.features.bots.GoatBotRosterClient)?.botRoster?.value
                val ws = coreClient.workspace.value
                val mainEntry = rosterSnap?.entries?.firstOrNull { it.isMain }
                val (resolvedBotId, resolvedEnvId) = if (mainEntry != null && !rosterSnap.environmentId.isNullOrBlank()) {
                    mainEntry.id.takeIf { it.isNotBlank() } to rosterSnap.environmentId
                } else {
                    val mainSummary = ws.bots.firstOrNull { it.isMain && !it.rosterEnvironmentId.isNullOrBlank() }
                        ?: ws.bots.firstOrNull { it.isMain }
                    val env = mainSummary?.rosterEnvironmentId?.takeIf { it.isNotBlank() }
                        ?: rosterSnap?.environmentId?.takeIf { it.isNotBlank() }
                        ?: ws.hosts.firstOrNull { it.isActive && it.isOnline }?.id
                    mainSummary?.id?.takeIf { it.isNotBlank() } to env
                }
                navigator.selectDetail(GoatRoute.GoatBot(resolvedBotId, resolvedEnvId))
            }
            DockComposer.NEW_THREAD -> hooks.startNewTask?.invoke()
            DockComposer.NEW_TERMINAL -> hooks.openTerminalLauncher?.invoke()
            null -> Unit
        }
    }
    val dockDraft = navigator.state.dockDraft
    val context = LocalContext.current
    remember(context, dockDraft) { dockDraft.also { it.restore(context.getSharedPreferences("workspace_dock_draft", Context.MODE_PRIVATE)) } }
    LaunchedEffect(navigator.stack.isEmpty()) { if (navigator.stack.isEmpty()) dockDraft.keep() }
    val openDockMessage: (Boolean) -> Unit = { sends ->
        dockDraft.hand(selectedTab, sends)
        onComposer()
        if (selectedTab == WorkspaceTab.BOTS) navigator.stack.lastOrNull()?.let { dockDraft.pending?.page = it.key } ?: dockDraft.keep()
    }
    val visited = remember { LinkedHashSet<WorkspaceTab>() }.apply { add(selectedTab) }
    val keyboardUp = isKeyboardOverWindow()
    // Lane A4's floating dock layout lists scroll under; it removes the dock while the keyboard is up
    // (WorkspaceMuseDock.tsx:143) and reports what the dock covers.
    GoatFloatingDockLayout(
        modifier = Modifier.fillMaxSize().background(GoatTheme.colors.screen),
        overKeyboard = dockDraft.isFocused,
        dock = {
            WorkspaceScopedPhoneDock(
                keyboardUp = keyboardUp,
                field = if (composer == DockComposer.NEW_TERMINAL) null else {
                    GoatDockField(dockDraft[selectedTab], { dockDraft[selectedTab] = it }, { dockDraft.isFocused = it }) { openDockMessage(true) }
                },
                coreClient = coreClient,
                selectedTab = selectedTab.takeUnless { navigator.isSettingsOpen },
                composer = composer,
                onComposer = { openDockMessage(false) },
                onSelectTab = { navigator.selectTab(it) },
            )
        },
    ) { dockPadding ->
        val covers = if (keyboardUp) 0.dp else dockPadding.calculateBottomPadding()
        SideEffect { onDockCovers(covers) }
        // Each tab draws its header inside its retained pane, as RN's tab screens do (BotsTabScreen.tsx:757,
        // ThreadsTabHeader.tsx:40): a header's own Back handler (Threads search, ThreadsTabHeader.tsx:68-78) then
        // goes through that tab's dispatcher, ahead of the return to Bots, and its state is kept per tab.
        WorkspaceDockedContent(dockPadding = dockPadding, keyboardUp = keyboardUp) {
            WorkspaceTabPanes(selected = selectedTab, visited = visited, backRouter = router) { tab ->
                Column(Modifier.fillMaxSize()) {
                    header(tab)
                    Box(Modifier.weight(1f).fillMaxWidth()) { tabBody(tab) }
                }
            }
        }
    }
}

/**
 * The tab panes inside [GoatFloatingDockLayout]: [dockPadding] is what it reported, the dock's height or, while the
 * keyboard is up, the keyboard. The layout marks that keyboard consumed, so an imePadding() inside a tab adds nothing:
 * the panes take it here and end at the keyboard's top ([workspaceBottomSpace]). Lists read
 * [LocalWorkspaceDockClearance] for the room they leave at their end.
 */
@Composable
internal fun WorkspaceDockedContent(dockPadding: PaddingValues, keyboardUp: Boolean, content: @Composable () -> Unit) {
    val space = workspaceBottomSpace(dockPadding.calculateBottomPadding(), keyboardUp)
    CompositionLocalProvider(LocalWorkspaceDockClearance provides space.listClearance) {
        Box(Modifier.fillMaxSize().padding(bottom = space.keyboardInset)) { content() }
    }
}

@Composable
private fun WorkspaceScopedPhoneDock(
    keyboardUp: Boolean,
    field: GoatDockField?,
    coreClient: GoatCoreClient,
    selectedTab: WorkspaceTab?,
    composer: DockComposer?,
    onComposer: () -> Unit,
    onSelectTab: (WorkspaceTab) -> Unit,
) {
    val needsYouCount by remember(coreClient) {
        if (coreClient is InboxQueueClient) {
            coreClient.inboxQueue.map(::inboxActionableBadgeCount).distinctUntilChanged()
        } else {
            coreClient.workspace.map { it.needsYouCount }.distinctUntilChanged()
        }
    }.collectAsStateWithLifecycle(
        initialValue = if (coreClient is InboxQueueClient) {
            inboxActionableBadgeCount(coreClient.inboxQueue.value)
        } else {
            coreClient.workspace.value.needsYouCount
        },
    )
    WorkspaceMuseDock(
        selectedTab = selectedTab,
        needsYouCount = needsYouCount,
        composer = composer,
        onComposer = onComposer,
        onSelectTab = onSelectTab,
        keyboardUp = keyboardUp,
        field = field,
    )
}

@Composable
internal fun TabContentHost(
    selectedTab: WorkspaceTab,
    coreClient: GoatCoreClient,
    tabViewModels: WorkspaceTabViewModels,
    cutoverStateFlow: StateFlow<CutoverMigrationState>,
    onRetryCutover: () -> Unit,
    isPreviewDemoActive: Boolean,
    onTogglePreviewDemo: (() -> Unit)?,
    onOpenPairing: ((intent: ConnectHubIntent?) -> Unit)?,
    onOpenThread: (String) -> Unit,
    navigator: GoatNavigator,
    onSelectLibrarySection: (LibrarySectionId?) -> Unit,
    navigableLibrarySections: Set<LibrarySectionId>,
    librarySearch: LibrarySearchState = remember { LibrarySearchState() },
) {
    // Tab Pair buttons pass no intent (BotsTabScreen.tsx:939, InboxTabScreen.tsx:917, LibraryTabScreen.tsx:305).
    val pairNoIntent: (() -> Unit)? = onOpenPairing?.let { open -> { open(null) } }
    when (selectedTab) {
        WorkspaceTab.BOTS -> BotsScreen(
            coreClient = coreClient,
            onOpenPairing = { pairNoIntent?.invoke() },
            state = tabViewModels.bots,
            onManageMachines = if (navigator.canOpen(GoatRouteName.SettingsEnvironments) &&
                navigator.canOpen(GoatRouteName.Settings)
            ) {
                { openSettingsPage(navigator, GoatRouteName.SettingsEnvironments) }
            } else null,
            bottomClearance = LocalWorkspaceDockClearance.current,
            onOpenSettings = { route -> openSettingsPage(navigator, SettingsSuiteRoutes.nameOf(route)) },
        )

        WorkspaceTab.THREADS -> ThreadsScreen(
            coreClient = coreClient,
            onOpenPairing = pairNoIntent,
            onOpenThread = onOpenThread,
            viewModel = tabViewModels.threads,
        )

        WorkspaceTab.INBOX -> InboxScreen(
            coreClient = coreClient,
            onOpenPairing = { pairNoIntent?.invoke() },
            onOpenThread = onOpenThread,
            viewModel = tabViewModels.inbox,
        )

        WorkspaceTab.LIBRARY -> LibraryDestination(coreClient, librarySearch)
    }
}
