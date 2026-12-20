package si.goat.mobile.ui.workspace

import android.os.Handler
import android.os.Looper
import android.widget.Toast
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalOnBackPressedDispatcherOwner
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.isImeVisible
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
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import si.goat.mobile.CutoverMigrationState
import si.goat.mobile.core.AttachmentKind
import si.goat.mobile.core.BotRosterSnapshot
import si.goat.mobile.core.ComposerAttachment
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.FleetKeyValueStore
import si.goat.mobile.core.GoatBotRosterClient
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.HostScopedThreadId
import si.goat.mobile.core.InboxQueueClient
import si.goat.mobile.core.LibrarySectionId
import si.goat.mobile.core.WorkspaceSnapshot
import si.goat.mobile.core.pairing.ConnectHubIntent
import si.goat.mobile.features.artifacts.ArtifactNoticeOverlay
import si.goat.mobile.features.cloudprojects.IncomingShareIntentInbox
import si.goat.mobile.features.cloudprojects.ProvideQrApprovalLauncher
import si.goat.mobile.features.newtask.rememberNewTaskFlow
import si.goat.mobile.features.voiceinput.GlobalVoiceInputControl
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatNavigatorEffects
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.open
import si.goat.mobile.ui.adaptive.AdaptiveWorkspaceRoot
import si.goat.mobile.ui.components.GoatFloatingDockLayout
import si.goat.mobile.ui.features.bots.BotsScreen
import si.goat.mobile.ui.features.bots.BotsTabHeaderTrailing
import si.goat.mobile.ui.features.inbox.FailClosedInboxBiometricAuthorizer
import si.goat.mobile.ui.features.inbox.InboxBiometricAuthorizer
import si.goat.mobile.ui.features.inbox.InboxHistoryHeader
import si.goat.mobile.ui.features.inbox.InboxScreen
import si.goat.mobile.ui.features.inbox.InboxTabHeaderTitle
import si.goat.mobile.ui.features.inbox.LocalInboxBiometricAuthorizer
import si.goat.mobile.ui.features.library.LibraryDestination
import si.goat.mobile.ui.features.library.LibrarySearchState
import si.goat.mobile.ui.features.library.LibraryTabHeaderTrailing
import si.goat.mobile.ui.features.threads.ThreadsInlineSearchRow
import si.goat.mobile.ui.features.threads.ThreadsScreen
import si.goat.mobile.ui.features.threads.ThreadsTabFilter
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
    val pendingShares by IncomingShareIntentInbox.pendingFlow.collectAsStateWithLifecycle()
    val isDraftRouteOpen = navigator.stack.any { (it.route as? GoatRoute.Thread)?.target is GoatThreadTarget.Draft }
    LaunchedEffect(navigator, newTaskFlow, pendingShares.firstOrNull()?.id, isDraftRouteOpen) {
        val share = pendingShares.firstOrNull() ?: return@LaunchedEffect
        if (isDraftRouteOpen) return@LaunchedEffect
        val targetEnv = fleet.selection.selectedMachineId
            ?: coreClient.workspace.value.hosts.firstOrNull { it.isActive }?.id
            ?: coreClient.workspace.value.hosts.firstOrNull()?.id
        val draft = GoatThreadDraft(environmentId = targetEnv)
        val draftRoute = GoatRoute.Thread(GoatThreadTarget.Draft(draft))
        if (navigator.canDraw(draftRoute)) {
            val mappedAttachments = share.attachments.mapIndexed { idx, att ->
                val isImg = att.mimeType?.startsWith("image/", ignoreCase = true) == true
                ComposerAttachment(
                    id = "share-${share.id}-$idx",
                    name = att.name,
                    kind = if (isImg) AttachmentKind.IMAGE else AttachmentKind.FILE,
                    sizeLabel = formatIncomingShareSize(att.sizeBytes),
                    uriString = att.uri,
                    mimeType = att.mimeType,
                    sizeBytes = att.sizeBytes,
                )
            }
            newTaskFlow.store.update(draft.requestId) { state ->
                val mergedText = when {
                    share.text.isBlank() -> state.text
                    state.text.isBlank() -> share.text
                    else -> "${state.text}\n${share.text}"
                }
                state.copy(
                    text = mergedText,
                    attachments = state.attachments + mappedAttachments,
                )
            }
            IncomingShareIntentInbox.consume(share.id)
            navigator.navigate(draftRoute)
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
            if (threadId.isNotBlank()) {
                val route = GoatRoute.Thread(
                    GoatThreadTarget.Existing(threadRefFor(threadId, coreClient.workspace.value)),
                )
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
            }
            WorkspaceAccountMenu(menuOpen, { menuOpen = false }, navigator, coreClient, hooks)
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
            coreClient.inboxQueue.map { it.items.size }.distinctUntilChanged()
        } else {
            coreClient.workspace.map { it.needsYouCount }.distinctUntilChanged()
        }
    }.collectAsStateWithLifecycle(
        initialValue = if (coreClient is InboxQueueClient) {
            coreClient.inboxQueue.value.items.size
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
private fun rememberLazyWorkspaceComposerHooks(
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
    val canOpenTerminal = navigator.canOpen(GoatRouteName.ThreadTerminal)
    return remember(navigator, coreClient, selectedMachineId, terminalsFilterOn, canStart, canOpenTerminal, scope, context) {
        WorkspaceComposerHooks(
            startNewTask = if (!canStart) null else ({
                val machineName = coreClient.workspace.value.hosts
                    .firstOrNull { it.id == selectedMachineId }
                    ?.name
                scope.launch {
                    startWorkspaceThread(navigator, coreClient, machineName) { message ->
                        Toast.makeText(context, message, Toast.LENGTH_LONG).show()
                    }
                }
            }),
            openTerminalLauncher = if (!canOpenTerminal) null else ({
                val ws = coreClient.workspace.value
                val targetRef = navigator.stack.asReversed()
                    .firstNotNullOfOrNull { (it.route as? GoatRoute.Thread)?.threadRef?.takeIf { r -> r.threadId.isNotBlank() } }
                    ?: ws.threads.firstOrNull { selectedMachineId == null || it.environmentId == selectedMachineId }
                        ?.let { threadRefFor(it.id, ws) }
                    ?: ws.threads.firstOrNull()?.let { threadRefFor(it.id, ws) }
                if (targetRef != null && targetRef.threadId.isNotBlank()) {
                    navigator.navigate(GoatRoute.ThreadTerminal(targetRef))
                } else {
                    Toast.makeText(context, "Open or start a thread before opening a terminal.", Toast.LENGTH_SHORT).show()
                }
            }),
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
                    ThreadsTabHeaderTrailing(
                        isSearchOpen = threadsSearchOpen,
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
        subRow = if (tab == WorkspaceTab.THREADS && threadsSearchOpen) {
            {
                val threadsVm = tabs.threads
                val searchQuery by remember(threadsVm) {
                    threadsVm.uiState.map { it.searchQuery }.distinctUntilChanged()
                }.collectAsStateWithLifecycle(initialValue = threadsVm.uiState.value.searchQuery)
                ThreadsInlineSearchRow(
                    query = searchQuery,
                    onQueryChange = threadsVm::updateSearchQuery,
                    onClear = { threadsVm.updateSearchQuery("") },
                    onCancelSearch = threadsVm::cancelSearch,
                )
            }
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
        BotsTabHeaderTrailing {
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
        si.goat.mobile.ui.components.GoatHeaderTitle(stringResource(WorkspaceTab.BOTS.labelRes))
    }
}

@Composable
private fun InboxScopedHeaderTitle(coreClient: GoatCoreClient) {
    val inboxCount by remember(coreClient) {
        if (coreClient is InboxQueueClient) {
            coreClient.inboxQueue.map { it.items.size }.distinctUntilChanged()
        } else {
            coreClient.workspace.map { it.needsYouCount }.distinctUntilChanged()
        }
    }.collectAsStateWithLifecycle(
        initialValue = if (coreClient is InboxQueueClient) {
            coreClient.inboxQueue.value.items.size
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
@OptIn(ExperimentalLayoutApi::class)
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
            WorkspaceScopedPhoneDock(
                coreClient = coreClient,
                selectedTab = selectedTab.takeUnless { navigator.isSettingsOpen },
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

@Composable
private fun WorkspaceScopedPhoneDock(
    coreClient: GoatCoreClient,
    selectedTab: WorkspaceTab?,
    composer: DockComposer?,
    onComposer: () -> Unit,
    onSelectTab: (WorkspaceTab) -> Unit,
) {
    val needsYouCount by remember(coreClient) {
        if (coreClient is InboxQueueClient) {
            coreClient.inboxQueue.map { it.items.size }.distinctUntilChanged()
        } else {
            coreClient.workspace.map { it.needsYouCount }.distinctUntilChanged()
        }
    }.collectAsStateWithLifecycle(
        initialValue = if (coreClient is InboxQueueClient) {
            coreClient.inboxQueue.value.items.size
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
    )
}

/** RN AccountMenuPopover over the whole workspace (AccountMenuPopover.tsx:109-355). */
@Composable
private fun WorkspaceAccountMenu(
    open: Boolean,
    onClose: () -> Unit,
    navigator: GoatNavigator,
    coreClient: GoatCoreClient,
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
    val snapshot by coreClient.workspace.collectAsStateWithLifecycle()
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

/** RN thread routes name the machine; preserve environmentId even for archived/remote threads (`S1-04`). */
internal fun threadRefFor(threadId: String, snapshot: WorkspaceSnapshot): GoatThreadRef {
    val matched = snapshot.threads.firstOrNull { it.id == threadId }
    val parsed = HostScopedThreadId.parse(threadId)
    val resolvedEnv = matched?.environmentId?.takeIf { it.isNotBlank() }
        ?: parsed.environmentId.takeIf { it.isNotBlank() }
        ?: (snapshot.connectionState as? CoreConnectionState.Connected)?.environmentId?.takeIf { it.isNotBlank() }
        ?: snapshot.hosts.firstOrNull { it.isActive }?.id
        ?: ""
    val resolvedTid = if (parsed.environmentId.isNotBlank() && parsed.threadId.isNotBlank()) {
        parsed.threadId
    } else {
        threadId
    }
    return GoatThreadRef(
        environmentId = resolvedEnv,
        threadId = resolvedTid,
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

private fun formatIncomingShareSize(sizeBytes: Long): String = when {
    sizeBytes <= 0L -> ""
    sizeBytes < 1_024L -> "$sizeBytes B"
    sizeBytes < 1_024L * 1_024L -> "${sizeBytes / 1_024L} KB"
    else -> "${"%.1f".format(sizeBytes / (1_024.0 * 1_024.0))} MB"
}
