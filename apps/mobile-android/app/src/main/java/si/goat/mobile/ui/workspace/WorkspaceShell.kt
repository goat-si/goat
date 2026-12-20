package si.goat.mobile.ui.workspace

import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalOnBackPressedDispatcherOwner
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.asPaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.CutoverMigrationState
import androidx.lifecycle.Lifecycle
import si.goat.mobile.core.BotRosterSnapshot
import si.goat.mobile.core.FleetKeyValueStore
import si.goat.mobile.core.GoatBotRosterClient
import si.goat.mobile.ui.features.bots.BotsTabHeaderTrailing
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.InboxQueueClient
import si.goat.mobile.core.InboxQueueSnapshot
import si.goat.mobile.core.pairing.ConnectHubIntent
import si.goat.mobile.core.LibrarySectionId
import si.goat.mobile.core.WorkspaceSnapshot
import si.goat.mobile.features.artifacts.ArtifactNoticeOverlay
import si.goat.mobile.features.cloudprojects.ProvideQrApprovalLauncher
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatNavigatorEffects
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.open
import si.goat.mobile.ui.features.bots.BotsScreen
import si.goat.mobile.ui.features.inbox.FailClosedInboxBiometricAuthorizer
import si.goat.mobile.ui.features.inbox.InboxBiometricAuthorizer
import si.goat.mobile.ui.features.inbox.InboxHistoryHeader
import si.goat.mobile.ui.features.inbox.InboxScreen
import si.goat.mobile.ui.features.inbox.InboxTabHeaderTitle
import si.goat.mobile.ui.features.library.LibraryScreen
import si.goat.mobile.ui.features.library.LibraryDestination
import si.goat.mobile.ui.features.library.LibrarySearchState
import si.goat.mobile.ui.features.library.LibraryTabHeaderTrailing
import si.goat.mobile.features.voiceinput.GlobalVoiceInputControl
import si.goat.mobile.ui.adaptive.AdaptiveWorkspaceRoot
import si.goat.mobile.ui.components.GoatFloatingDockLayout
import si.goat.mobile.ui.features.threads.ThreadsInlineSearchRow
import si.goat.mobile.ui.features.threads.ThreadsScreen
import si.goat.mobile.ui.features.threads.ThreadsTabHeaderTitle
import si.goat.mobile.ui.features.threads.ThreadsTabHeaderTrailing
import si.goat.mobile.ui.theme.GoatTheme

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
    LaunchedEffect(tabs, isPreviewDemoActive) { tabs.library.setPreviewDemoActive(isPreviewDemoActive) }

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

    val snapshot by coreClient.workspace.collectAsStateWithLifecycle()
    val threadsState by tabs.threads.uiState.collectAsStateWithLifecycle()
    val emptyInboxQueue = remember { MutableStateFlow(InboxQueueSnapshot()) }
    val inboxQueue by ((coreClient as? InboxQueueClient)?.inboxQueue ?: emptyInboxQueue).collectAsStateWithLifecycle()
    val inboxCount = if (coreClient is InboxQueueClient) inboxQueue.items.size else snapshot.needsYouCount
    val librarySearch = remember(coreClient) { LibrarySearchState() }
    val hooks = rememberWorkspaceComposerHooks(navigator, coreClient, fleet.selection.selectedMachineId, threadsState.selectedMachineLabel)
    var menuOpen by rememberSaveable { mutableStateOf(false) }
    // What the phone dock covers at the bottom, for the dictation pill's floor (0 without a dock).
    var dockCovers by remember { mutableStateOf(0.dp) }
    val openThread: (String) -> Unit = { threadId ->
        if (threadId.isNotBlank()) {
            navigator.selectDetail(GoatRoute.Thread(GoatThreadTarget.Existing(threadRefFor(threadId, snapshot))))
        }
    }
    val tabBody: @Composable (WorkspaceTab) -> Unit = { tab ->
        WorkspaceTabBody(tab, navigator, coreClient, tabs, cutoverStateFlow, onRetryCutover, isPreviewDemoActive, onTogglePreviewDemo, openThread, librarySearch)
    }
    val header: @Composable (WorkspaceTab) -> Unit = { tab ->
        val slotTrailing = WorkspaceTabHeaderSlots.trailing(tab, tabs)
        val slotTitle = WorkspaceTabHeaderSlots.title(tab, tabs)
        WorkspaceTabHeader(
            title = stringResource(tab.labelRes),
            accountInitial = snapshot.accountInitial,
            onOpenAccount = { menuOpen = true },
            trailingAction = slotTrailing ?: when (tab) {
                WorkspaceTab.BOTS -> if (snapshot.hosts.isNotEmpty() || tabs.bots.canPair()) {
                    {
                        BotsTabHeaderTrailing {
                            val roster = (coreClient as? GoatBotRosterClient)?.botRoster?.value ?: BotRosterSnapshot()
                            tabs.bots.openNewBot(snapshot, roster)
                        }
                    }
                } else {
                    null
                }
                WorkspaceTab.THREADS -> {
                    {
                        ThreadsTabHeaderTrailing(
                            isSearchOpen = threadsState.isSearchOpen,
                            onOpenSearch = tabs.threads::openSearch,
                            onCancelSearch = tabs.threads::cancelSearch,
                        )
                    }
                }
                WorkspaceTab.INBOX -> {
                    { InboxHistoryHeader(navigator) }
                }
                WorkspaceTab.LIBRARY -> {
                    { LibraryTabHeaderTrailing(librarySearch) }
                }
            },
            subRow = if (tab == WorkspaceTab.THREADS && threadsState.isSearchOpen) {
                {
                    ThreadsInlineSearchRow(
                        query = threadsState.searchQuery,
                        onQueryChange = tabs.threads::updateSearchQuery,
                        onClear = { tabs.threads.updateSearchQuery("") },
                        onCancelSearch = tabs.threads::cancelSearch,
                    )
                }
            } else {
                null
            },
            titleSlot = slotTitle ?: when (tab) {
                WorkspaceTab.BOTS -> botsMachinePillTitle(snapshot, fleet, navigator) { tabs.bots.openFleet(snapshot) }
                WorkspaceTab.THREADS -> {
                    {
                        ThreadsTabHeaderTitle(
                            connectionState = threadsState.connectionState,
                            isOffline = threadsState.isOffline,
                            isLoading = threadsState.isLoading,
                            hasMachines = threadsState.fleetMachines.isNotEmpty(),
                        )
                    }
                }
                WorkspaceTab.INBOX -> {
                    { InboxTabHeaderTitle(count = inboxCount) }
                }
                WorkspaceTab.LIBRARY -> null
            },
        )
    }
    val withHeader: @Composable (WorkspaceTab) -> Unit = { tab ->
        Column(Modifier.fillMaxSize().background(GoatTheme.colors.screen)) {
            header(tab)
            Box(Modifier.weight(1f).fillMaxWidth()) { tabBody(tab) }
        }
    }

    // One machine selection for the shell and every tab body (RN fleetModel.ts useFleetUiState).
    Box(modifier.fillMaxSize()) {
        CompositionLocalProvider(LocalWorkspaceFleet provides fleet) {
            // RN's app-root dictation control (App.tsx:479, GlobalVoiceInputControl.tsx:33-72, lane 11F): the edge
            // dictation pill shows while an unfocused composer's dictation is active, over phone and split layouts.
            GlobalVoiceInputControl(minBottomOffset = dictationPillFloor(dockCovers, dockShowing = navigator.stack.isEmpty())) {
                ProvideQrApprovalLauncher(coreClient) {
                    AdaptiveWorkspaceRoot(
                        navigator = navigator,
                        coreClient = coreClient,
                        inboxBadgeCount = snapshot.needsYouCount,
                        onStartNewTask = hooks.startNewTask,
                        sidebar = withHeader,
                        homeContent = { tab -> if (tab != WorkspaceTab.THREADS && tab != WorkspaceTab.BOTS) withHeader(tab) },
                        compactContent = {
                            GoatNavigationHost(navigator = navigator) {
                                WorkspacePhoneHome(navigator, snapshot, hooks, header, tabBody) { dockCovers = it }
                            }
                        },
                        // The open account menu is modal: TalkBack reaches only the menu (AccountMenuPopover.tsx:226
                        // accessibilityViewIsModal; pass-6 N7-504).
                        modifier = if (menuOpen) Modifier.clearAndSetSemantics { } else Modifier,
                    )
                }
            }
            WorkspaceAccountMenu(menuOpen, { menuOpen = false }, navigator, snapshot, hooks)
        }
        // Lane A12's save, restore, delete and share notices over the whole stack (RN Stack.tsx:587, pass-8 N9-303).
        ArtifactNoticeOverlay(Modifier.align(Alignment.BottomCenter))
    }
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
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun WorkspacePhoneHome(
    navigator: GoatNavigator,
    snapshot: WorkspaceSnapshot,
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
            DockComposer.MESSAGE_GOAT -> navigator.selectDetail(GoatRoute.GoatBot())
            DockComposer.NEW_THREAD -> hooks.startNewTask?.invoke()
            DockComposer.NEW_TERMINAL -> hooks.openTerminalLauncher?.invoke()
            null -> Unit
        }
    }
    val visited = remember { LinkedHashSet<WorkspaceTab>() }.apply { add(selectedTab) }
    val imeVisible = WindowInsets.isImeVisible
    // Lane A4's floating dock layout lists scroll under; it removes the dock while the keyboard is up
    // (WorkspaceMuseDock.tsx:143) and reports what the dock covers.
    GoatFloatingDockLayout(
        modifier = Modifier.fillMaxSize().background(GoatTheme.colors.screen),
        dock = {
            WorkspaceMuseDock(
                selectedTab = selectedTab.takeUnless { navigator.isSettingsOpen },
                needsYouCount = snapshot.needsYouCount,
                composer = composer,
                onComposer = onComposer,
                onSelectTab = { navigator.selectTab(it) },
            )
        },
    ) { dockPadding ->
        val covers = if (imeVisible) 0.dp else dockPadding.calculateBottomPadding()
        SideEffect { onDockCovers(covers) }
        // Each tab draws its header inside its retained pane, as RN's tab screens do (BotsTabScreen.tsx:757,
        // ThreadsTabHeader.tsx:40): a header's own Back handler (Threads search, ThreadsTabHeader.tsx:68-78) then
        // goes through that tab's dispatcher, ahead of the return to Bots, and its state is kept per tab.
        CompositionLocalProvider(
            LocalWorkspaceDockClearance provides workspaceDockClearance(dockPadding.calculateBottomPadding(), imeVisible),
        ) {
            WorkspaceTabPanes(selected = selectedTab, visited = visited, backRouter = router) { tab ->
                Column(Modifier.fillMaxSize()) {
                    header(tab)
                    Box(Modifier.weight(1f).fillMaxWidth()) { tabBody(tab) }
                }
            }
        }
    }
}

/** RN AccountMenuPopover over the whole workspace (AccountMenuPopover.tsx:109-355). */
@Composable
private fun WorkspaceAccountMenu(
    open: Boolean,
    onClose: () -> Unit,
    navigator: GoatNavigator,
    snapshot: WorkspaceSnapshot,
    hooks: WorkspaceComposerHooks,
) {
    var pickingMachine by rememberSaveable { mutableStateOf(false) }
    val close = {
        pickingMachine = false
        onClose()
    }
    // A push while the menu is open (a detail already open included) moves focus away: close, as RN does on blur
    // (AccountMenuPopover.tsx:120-127; pass-13 N14-305). Opening the menu over an open page keeps it.
    val topKey = navigator.stack.lastOrNull()?.key
    var openedOver by remember { mutableStateOf(topKey) }
    LaunchedEffect(open) { if (open) openedOver = topKey }
    LaunchedEffect(topKey) { if (open && topKey != openedOver) close() }
    if (!open) return
    // Composed after the navigation host, so Back reaches the menu first; it closes the whole menu (:222).
    BackHandler { close() }
    val hosts = snapshot.hosts
    val openPrCount = snapshot.librarySections
        .firstOrNull { it.id == LibrarySectionId.PULL_REQUESTS }
        ?.itemCount
        ?: 0
    AccountMenuPopover(
        rows = accountMenuRows(navigator::canOpen, hosts.size),
        status = machineStatus(hosts),
        hosts = hosts,
        mediaStudioBadge = mediaStudioBadge(hosts, hooks.selectedMachineId),
        pairedHostsBadge = hosts.size,
        pickingMachine = pickingMachine,
        onPickingMachineChange = { pickingMachine = it },
        onClose = close,
        onRow = { row ->
            val mediaTarget = mediaStudioTarget(hosts, hooks.selectedMachineId)
            if (row == AccountMenuRow.MEDIA_STUDIO && mediaTarget == null) {
                pickingMachine = true
            } else {
                close()
                openAccountMenuRow(navigator, row, mediaTarget)
            }
        },
        onPickMachine = { host ->
            close()
            navigator.navigate(GoatRoute.MediaStudio(host.id))
        },
        pullRequestsBadge = openPrCount,
    )
}

/** RN account menu row actions (AccountMenuPopover.tsx:206-212, 294-346). */
private fun openAccountMenuRow(navigator: GoatNavigator, row: AccountMenuRow, mediaTarget: String?) {
    fun page(name: GoatRouteName) = openSettingsPage(navigator, name)
    when (row) {
        AccountMenuRow.ACCOUNT -> page(GoatRouteName.SettingsAccount)
        AccountMenuRow.PAIRED_HOSTS -> page(GoatRouteName.SettingsEnvironments)
        AccountMenuRow.PULL_REQUESTS -> navigator.navigate(GoatRoute.PullRequests)
        AccountMenuRow.MEDIA_STUDIO -> mediaTarget?.let { navigator.navigate(GoatRoute.MediaStudio(it)) }
        AccountMenuRow.USAGE -> page(GoatRouteName.SettingsUsage)
        // Android pushes the Settings list on the current stack (AccountMenuPopover.tsx:206-212).
        AccountMenuRow.SETTINGS -> navigator.navigate(GoatRoute.Settings)
        AccountMenuRow.PAIR_MACHINE -> page(GoatRouteName.SettingsEnvironmentNew)
    }
}

/** RN thread routes name the machine; the native list rows pass only the thread id. */
internal fun threadRefFor(threadId: String, snapshot: WorkspaceSnapshot): GoatThreadRef =
    GoatThreadRef(
        environmentId = snapshot.threads.firstOrNull { it.id == threadId }?.environmentId.orEmpty(),
        threadId = threadId,
    )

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
