package si.goat.mobile.ui.workspace

import si.goat.mobile.features.voiceinput.GlobalVoiceInputControl
import si.goat.mobile.features.wave11f.wave11fServicesFor
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.FormatListBulleted
import androidx.compose.material.icons.outlined.DoneAll
import androidx.compose.material.icons.outlined.Folder
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material3.Scaffold
import androidx.compose.material3.VerticalDivider
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.Lifecycle
import si.goat.mobile.core.BotRosterSnapshot
import si.goat.mobile.core.GoatBotRosterClient
import si.goat.mobile.ui.components.fleet.LocalFleetSelectionStore
import si.goat.mobile.core.fleetMachines
import si.goat.mobile.ui.features.bots.BotsTabState
import si.goat.mobile.ui.features.bots.BotsTabHeaderTitle
import si.goat.mobile.ui.features.bots.BotsTabHeaderTrailing
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.Dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import si.goat.mobile.CutoverMigrationState
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.LibrarySectionId
import si.goat.mobile.core.WorkspaceSnapshot
import si.goat.mobile.features.artifacts.ArtifactNoticeOverlay
import si.goat.mobile.features.newtask.NewTaskListFilters
import si.goat.mobile.features.newtask.startNewTask
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatNavigatorEffects
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.features.bots.BotsScreen
import si.goat.mobile.ui.features.inbox.FailClosedInboxBiometricAuthorizer
import si.goat.mobile.ui.features.inbox.InboxBiometricAuthorizer
import si.goat.mobile.ui.features.inbox.InboxScreen
import si.goat.mobile.ui.features.inbox.InboxViewModel
import si.goat.mobile.ui.features.library.DEFAULT_NAVIGABLE_LIBRARY_SECTIONS
import si.goat.mobile.ui.features.library.LibraryScreen
import si.goat.mobile.ui.features.library.LibraryViewModel
import si.goat.mobile.ui.features.pairing.openAddEnvironment
import si.goat.mobile.ui.features.thread.ThreadDetailScreen
import si.goat.mobile.ui.features.thread.ThreadDraftStore
import si.goat.mobile.ui.features.threads.ThreadGroupingMode
import si.goat.mobile.ui.features.threads.ThreadsScreen
import si.goat.mobile.ui.features.threads.ThreadsViewModel
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens


internal enum class WorkspaceHeaderActionKind {
    TOGGLE_THREAD_GROUPING,
    MARK_ALL_INBOX_READ,
    NONE,
}

/**
 * Pure per-tab trailing header action mapping (Audit-N1 P0-4).
 *
 * The leading account avatar already opens Account & Connections (Pairing/Hosts), so no tab ever
 * duplicates a Pairing or Settings trigger in the trailing slot.
 */
internal fun resolveWorkspaceHeaderActionKind(
    selectedTab: WorkspaceTab,
    hasUnreadInboxDone: Boolean,
): WorkspaceHeaderActionKind = when (selectedTab) {
    WorkspaceTab.BOTS -> WorkspaceHeaderActionKind.NONE
    WorkspaceTab.THREADS -> WorkspaceHeaderActionKind.TOGGLE_THREAD_GROUPING
    WorkspaceTab.INBOX -> if (hasUnreadInboxDone) {
        WorkspaceHeaderActionKind.MARK_ALL_INBOX_READ
    } else {
        WorkspaceHeaderActionKind.NONE
    }
    WorkspaceTab.LIBRARY -> WorkspaceHeaderActionKind.NONE
}

internal fun isLibrarySectionNavigable(sectionId: LibrarySectionId): Boolean =
    sectionId in DEFAULT_NAVIGABLE_LIBRARY_SECTIONS

/**
 * Shell-scoped holder preserving tab ViewModels across tab switches, modal overlays, and adaptive
 * compact <-> expanded layout transitions (Audit-N1 P0-7).
 */
internal class WorkspaceTabViewModels(
    val threads: ThreadsViewModel,
    val inbox: InboxViewModel,
    val library: LibraryViewModel,
)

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
) = WorkspaceFleetSelection { fleetStorage ->
    val snapshot by coreClient.workspace.collectAsStateWithLifecycle()
    val cutoverState by cutoverStateFlow.collectAsStateWithLifecycle()
    val scope = rememberCoroutineScope()
    val draftStore = remember(coreClient) { ThreadDraftStore() }
    val latestRetryCutover by rememberUpdatedState(onRetryCutover)

    var selectedTab by rememberSaveable { mutableStateOf(WorkspaceTab.THREADS) }
    // The thread the split pane shows on wide windows, and the one the pull request diff reads.
    var selectedThreadId by rememberSaveable { mutableStateOf<String?>(null) }
    var workspaceNotice by remember(coreClient) { mutableStateOf<String?>(null) }


    // Hoist tab ViewModels at shell scope so tab switches, overlays, and width changes never
    // destroy search queries, filters, draft inbox answers, or undo banners (Audit-N1 P0-7).
    val tabVmScope = remember(coreClient, cutoverStateFlow, biometricAuthorizer) {
        CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    }
    DisposableEffect(tabVmScope) {
        onDispose { tabVmScope.cancel() }
    }
    val tabViewModels = remember(coreClient, cutoverStateFlow, biometricAuthorizer, tabVmScope) {
        WorkspaceTabViewModels(
            threads = ThreadsViewModel(
                coreClient = coreClient,
                scope = tabVmScope,
            ),
            inbox = InboxViewModel(
                coreClient = coreClient,
                scope = tabVmScope,
                biometricAuthorizer = biometricAuthorizer,
            ),
            library = LibraryViewModel(
                coreClient = coreClient,
                cutoverStateFlow = cutoverStateFlow,
                onRetryCutover = { latestRetryCutover() },
                isPreviewDemoActive = isPreviewDemoActive,
                scope = tabVmScope,
            ),
        )
    }

    LaunchedEffect(tabViewModels, isPreviewDemoActive) {
        tabViewModels.library.setPreviewDemoActive(isPreviewDemoActive)
    }

    val keyboard = LocalSoftwareKeyboardController.current
    val focusManager = LocalFocusManager.current
    val registry = remember(coreClient, draftStore, isPreviewDemoActive) {
        GoatDestinationRegistry().apply {
            // Hook for Wave 11F (N5-201): the host's browser and device stream sources register the two preview routes.
            registerWorkspaceDestinations(coreClient, draftStore, isPreviewDemoActive, wave11fServicesFor(coreClient).remoteBrowserSource, wave11fServicesFor(coreClient).devicePreviewSource) { selectedThreadId }
        }
    }
    val navigator = remember(navigation, registry) {
        GoatNavigator(
            state = navigation,
            registry = registry,
            effects = GoatNavigatorEffects(
                dismissKeyboard = {
                    focusManager.clearFocus()
                    keyboard?.hide()
                },
            ),
        )
    }

    val lifecycleOwner = LocalLifecycleOwner.current
    val threadsState by tabViewModels.threads.uiState.collectAsStateWithLifecycle()
    val inboxState by tabViewModels.inbox.uiState.collectAsStateWithLifecycle()

    // Hook for Wave 11F (N5-201): app-root dictation owner with the edge pill (RN App.tsx:447-482).
    GlobalVoiceInputControl {
    // RN draws the artifact notice over the whole stack (Stack.tsx:587).
    Box(modifier) {
    GoatNavigationHost(navigator = navigator, modifier = Modifier) {
        val botsNavigator = si.goat.mobile.navigation.LocalGoatNavigator.current
        val sharedFleet = requireNotNull(LocalFleetSelectionStore.current)
        val botsState = remember(coreClient, botsNavigator, sharedFleet) { BotsTabState(coreClient,
            fleetStorage, scope,
            onOpenPairing = { botsNavigator.openSettings(requireNotNull(si.goat.mobile.navigation.GoatRoute.settingsPageRoute(si.goat.mobile.navigation.GoatRouteName.SettingsEnvironmentNew))) },
            onOpenBot = { id, environment -> botsNavigator.selectDetail(si.goat.mobile.navigation.GoatRoute.GoatBot(id, environment)) },
            appIsActive = { lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED) },
            canOpenBot = { botsNavigator.canOpen(si.goat.mobile.navigation.GoatRouteName.GoatBot) },
            canPair = { botsNavigator.canOpen(si.goat.mobile.navigation.GoatRouteName.Settings) && botsNavigator.canOpen(si.goat.mobile.navigation.GoatRouteName.SettingsEnvironmentNew) },
            onOpenThread = { machine, thread -> botsNavigator.selectDetail(si.goat.mobile.navigation.GoatRoute.Thread(
                si.goat.mobile.navigation.GoatThreadTarget.Existing(si.goat.mobile.navigation.GoatThreadRef(machine, thread)))) },
            canOpenThread = { botsNavigator.canOpen(si.goat.mobile.navigation.GoatRouteName.Thread) }, fleet = sharedFleet) }
        LaunchedEffect(botsState) { botsState.observeFleet() }
        SideEffect { botsState.updateVisibility(selectedTab == WorkspaceTab.BOTS && navigation.stack.isEmpty()) }



        BoxWithConstraints(
            modifier = Modifier
                .fillMaxSize()
                .background(GoatTheme.colors.screen),
        ) {
            val windowLayout = WorkspaceWindowLayout.fromWidth(maxWidth)

            val openThread: (String) -> Unit = { threadId ->
                if (threadId.isNotBlank()) {
                    workspaceNotice = null
                    selectedThreadId = threadId
                    // Wide windows show the thread in the split pane beside the list (lane 12H owns that layout).
                    if (!windowLayout.showsSplitDetailPane) {
                        navigator.selectDetail(GoatRoute.Thread(GoatThreadTarget.Existing(threadRefFor(threadId, snapshot))))
                    }
                }
            }

            // Lane A9 hook (lane A1 owns this file): when the client attaches newTaskCatalog, New thread opens the
            // draft (or Choose project when no project can be chosen) and never creates a host thread first (RN
            // AdaptiveWorkspaceLayout.tsx:504-566). Clients whose catalog is not yet attached (LiveGoatCoreClient
            // today, N18-201) keep the legacy createThread path until the live lane flips supportsNewTaskCatalog.
            val createNewThread: () -> Unit = {
                if (coreClient.supportsNewTaskCatalog) {
                    navigator.startNewTask(
                        coreClient.newTaskCatalog.value,
                        NewTaskListFilters(machineName = threadsState.selectedMachine),
                        // The split pane's open thread is the current thread (RN AdaptiveWorkspaceLayout.tsx:504-512, pass 6 N7-208).
                        currentThread = selectedThreadId?.takeIf { windowLayout.showsSplitDetailPane }?.let { threadRefFor(it, snapshot) }
                            ?: (navigator.topRoute as? GoatRoute.Thread)?.threadRef,
                    )
                } else {
                    scope.launch {
                        val (result, createdId) = coreClient.createThread()
                        when (result) {
                            CoreActionResult.Accepted -> {
                                if (!createdId.isNullOrBlank()) {
                                    openThread(createdId)
                                } else {
                                    workspaceNotice = "Could not create thread: host returned no thread ID."
                                }
                            }
                            is CoreActionResult.QueuedOffline -> workspaceNotice = result.message
                            is CoreActionResult.Unavailable -> workspaceNotice = result.reason
                            is CoreActionResult.Rejected -> workspaceNotice = result.message
                        }
                    }
                }
            }

            val handleLibrarySection: (LibrarySectionId?) -> Unit = { section ->
                when (section) {
                    LibrarySectionId.PULL_REQUESTS -> navigator.navigate(GoatRoute.PullRequests)
                    LibrarySectionId.ARCHIVE -> {
                        tabViewModels.threads.openArchivedView()
                        selectedTab = WorkspaceTab.THREADS
                    }
                    else -> Unit
                }
            }

            val showTopCutoverAlert = cutoverState is CutoverMigrationState.Incomplete ||
                cutoverState is CutoverMigrationState.Failed

            val headerTrailingAction: (@Composable () -> Unit)? = if (selectedTab == WorkspaceTab.BOTS) {
                if (snapshot.hosts.isEmpty() && !botsState.canPair()) null else { { BotsTabHeaderTrailing { botsState.openNewBot(snapshot, (coreClient as? GoatBotRosterClient)?.botRoster?.value ?: BotRosterSnapshot()) } } }
            } else buildHeaderTrailingAction(
                selectedTab = selectedTab,
                threadsGroupingMode = threadsState.groupingMode,
                hasUnreadInboxDone = inboxState.hasUnreadDone,
                onToggleThreadsGrouping = tabViewModels.threads::toggleGroupingMode,
                onMarkAllInboxRead = tabViewModels.inbox::markAllRead,
            )

            if (windowLayout.usesNavigationRail) {
                AdaptiveRailWorkspace(
                    windowLayout = windowLayout,
                    snapshot = snapshot,
                    coreClient = coreClient,
                    tabViewModels = tabViewModels,
                    draftStore = draftStore,
                    cutoverState = cutoverState,
                    cutoverStateFlow = cutoverStateFlow,
                    showTopCutoverAlert = showTopCutoverAlert,
                    workspaceNotice = workspaceNotice,
                    onDismissWorkspaceNotice = { workspaceNotice = null },
                    onRetryCutover = onRetryCutover,
                    selectedTab = selectedTab,
                    selectedThreadId = selectedThreadId,
                    headerTrailingAction = headerTrailingAction,
                    botsState = botsState,
                    isPreviewDemoActive = isPreviewDemoActive,
                    onTogglePreviewDemo = onTogglePreviewDemo,
                    onSelectTab = { tab -> selectedTab = tab },
                    onOpenPairing = { navigator.openAddEnvironment() },
                    onOpenThread = openThread,
                    onCreateNewThread = createNewThread,
                    onSelectLibrarySection = handleLibrarySection,
                )
            } else {
                CompactBottomBarWorkspace(
                    snapshot = snapshot,
                    coreClient = coreClient,
                    tabViewModels = tabViewModels,
                    cutoverState = cutoverState,
                    cutoverStateFlow = cutoverStateFlow,
                    showTopCutoverAlert = showTopCutoverAlert,
                    workspaceNotice = workspaceNotice,
                    onDismissWorkspaceNotice = { workspaceNotice = null },
                    onRetryCutover = onRetryCutover,
                    selectedTab = selectedTab,
                    headerTrailingAction = headerTrailingAction,
                    botsState = botsState,
                    isPreviewDemoActive = isPreviewDemoActive,
                    onTogglePreviewDemo = onTogglePreviewDemo,
                    onSelectTab = { tab -> selectedTab = tab },
                    onOpenPairing = { navigator.openAddEnvironment() },
                    onOpenThread = openThread,
                    onCreateNewThread = createNewThread,
                    onSelectLibrarySection = handleLibrarySection,
                )
            }
        }
    }
    ArtifactNoticeOverlay(Modifier.align(Alignment.BottomCenter))
    }
    } // Hook for Wave 11F (N5-201): end GlobalVoiceInputControl
}

/** RN thread routes name the machine; the native list rows pass only the thread id. */
private fun threadRefFor(threadId: String, snapshot: WorkspaceSnapshot): GoatThreadRef =
    GoatThreadRef(
        environmentId = snapshot.threads.firstOrNull { it.id == threadId }?.environmentId.orEmpty(),
        threadId = threadId,
    )

internal fun buildHeaderTrailingAction(
    selectedTab: WorkspaceTab,
    threadsGroupingMode: ThreadGroupingMode,
    hasUnreadInboxDone: Boolean,
    onToggleThreadsGrouping: () -> Unit,
    onMarkAllInboxRead: () -> Unit,
): (@Composable () -> Unit)? = when (resolveWorkspaceHeaderActionKind(selectedTab, hasUnreadInboxDone)) {
    WorkspaceHeaderActionKind.TOGGLE_THREAD_GROUPING -> {
        {
            val showingProjects = threadsGroupingMode == ThreadGroupingMode.BY_PROJECT
            WorkspaceHeaderIconButton(
                imageVector = if (showingProjects) {
                    Icons.AutoMirrored.Outlined.FormatListBulleted
                } else {
                    Icons.Outlined.Folder
                },
                contentDescription = if (showingProjects) "Switch to flat list" else "Group by project",
                onClick = onToggleThreadsGrouping,
            )
        }
    }
    WorkspaceHeaderActionKind.MARK_ALL_INBOX_READ -> {
        {
            WorkspaceHeaderIconButton(
                imageVector = Icons.Outlined.DoneAll,
                contentDescription = "Mark all read",
                onClick = onMarkAllInboxRead,
            )
        }
    }
    WorkspaceHeaderActionKind.NONE -> null
}

@Composable
private fun CompactBottomBarWorkspace(
    snapshot: WorkspaceSnapshot,
    coreClient: GoatCoreClient,
    tabViewModels: WorkspaceTabViewModels,
    cutoverState: CutoverMigrationState,
    cutoverStateFlow: StateFlow<CutoverMigrationState>,
    showTopCutoverAlert: Boolean,
    workspaceNotice: String?,
    onDismissWorkspaceNotice: () -> Unit,
    onRetryCutover: () -> Unit,
    selectedTab: WorkspaceTab,
    headerTrailingAction: (@Composable () -> Unit)?,
    botsState: BotsTabState,
    isPreviewDemoActive: Boolean,
    onTogglePreviewDemo: (() -> Unit)?,
    onSelectTab: (WorkspaceTab) -> Unit,
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
    onCreateNewThread: () -> Unit,
    onSelectLibrarySection: (LibrarySectionId?) -> Unit,
) {
    val colors = GoatTheme.colors
    Scaffold(
        containerColor = colors.screen,
        topBar = {
            WorkspaceTabHeader(
                title = stringResource(selectedTab.labelRes),
                accountInitial = snapshot.accountInitial,
                onOpenAccount = onOpenPairing,
                trailingAction = headerTrailingAction,
                titleSlot = if (selectedTab == WorkspaceTab.BOTS) {{
                    val machines = snapshot.fleetMachines()
                    BotsTabHeaderTitle(machines.find { it.id == botsState.fleetState.selectedMachineId }?.label,
                        machines.count { it.status == si.goat.mobile.core.FleetStatus.ONLINE }, machines.size,
                        machines.sumOf { it.waitingCount }, botsState.fleetState.selectedMachineId != null,
                        if (machines.isEmpty() && !botsState.canPair()) null else { { botsState.openFleet(snapshot) } })
                }} else null,
                subRow = if (showTopCutoverAlert || workspaceNotice != null) {
                    {
                        WorkspaceHeaderBanners(
                            cutoverState = if (showTopCutoverAlert) cutoverState else null,
                            workspaceNotice = workspaceNotice,
                            onRetryCutover = onRetryCutover,
                            onDismissNotice = onDismissWorkspaceNotice,
                        )
                    }
                } else {
                    null
                },
            )
        },
        bottomBar = {
            WorkspaceBottomNavBar(
                selectedTab = selectedTab,
                needsYouCount = snapshot.needsYouCount,
                onSelectTab = onSelectTab,
            )
        },
        floatingActionButton = {
            if (selectedTab == WorkspaceTab.BOTS || selectedTab == WorkspaceTab.THREADS) {
                NewThreadFab(onClick = onCreateNewThread)
            }
        },
    ) { innerPadding ->
        Box(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding),
        ) {
            TabContentHost(
                selectedTab = selectedTab,
                coreClient = coreClient,
                tabViewModels = tabViewModels,
                botsState = botsState,
                cutoverStateFlow = cutoverStateFlow,
                onRetryCutover = onRetryCutover,
                isPreviewDemoActive = isPreviewDemoActive,
                onTogglePreviewDemo = onTogglePreviewDemo,
                onOpenPairing = onOpenPairing,
                onOpenThread = onOpenThread,
                onSelectLibrarySection = onSelectLibrarySection,
                // Scaffold places its 56 dp FAB 16 dp above the reserved bottom bar.
                botsBottomClearance = 72.dp,
            )
        }
    }
}

@Composable
internal fun WorkspaceHeaderBanners(
    cutoverState: CutoverMigrationState?,
    workspaceNotice: String?,
    onRetryCutover: () -> Unit,
    onDismissNotice: () -> Unit,
) {
    Column(
        modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        when (cutoverState) {
            is CutoverMigrationState.Incomplete -> GoatFeedbackBanner(
                message = "Cutover migration incomplete (${cutoverState.report.failures.size} key(s) pending).",
                isWarning = true,
                actionLabel = "Retry",
                onAction = onRetryCutover,
            )
            is CutoverMigrationState.Failed -> GoatFeedbackBanner(
                message = "Cutover migration failed (${cutoverState.errorCategory}).",
                isDanger = true,
                actionLabel = "Retry",
                onAction = onRetryCutover,
            )
            else -> Unit
        }
        if (workspaceNotice != null) {
            GoatFeedbackBanner(
                message = workspaceNotice,
                isWarning = true,
                onDismiss = onDismissNotice,
            )
        }
    }
}

@Composable
internal fun TabContentHost(
    selectedTab: WorkspaceTab,
    coreClient: GoatCoreClient,
    tabViewModels: WorkspaceTabViewModels,
    botsState: BotsTabState,
    cutoverStateFlow: StateFlow<CutoverMigrationState>,
    onRetryCutover: () -> Unit,
    isPreviewDemoActive: Boolean,
    onTogglePreviewDemo: (() -> Unit)?,
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
    onSelectLibrarySection: (LibrarySectionId?) -> Unit,
    botsBottomClearance: Dp = 0.dp,
) {
    when (selectedTab) {
        WorkspaceTab.BOTS -> {
            val navigator = si.goat.mobile.navigation.LocalGoatNavigator.current
            val management = si.goat.mobile.navigation.GoatRoute.settingsPageRoute(si.goat.mobile.navigation.GoatRouteName.SettingsEnvironments)
            val manage: (() -> Unit)? = if (management != null && navigator.canOpen(si.goat.mobile.navigation.GoatRouteName.Settings) && navigator.canOpen(si.goat.mobile.navigation.GoatRouteName.SettingsEnvironments)) ({ navigator.openSettings(management) }) else null
            BotsScreen(
            coreClient = coreClient,
            state = botsState,
            onOpenPairing = if (botsState.canPair()) ({ navigator.openSettings(requireNotNull(si.goat.mobile.navigation.GoatRoute.settingsPageRoute(si.goat.mobile.navigation.GoatRouteName.SettingsEnvironmentNew))) }) else null,
            onManageMachines = manage,
            bottomClearance = botsBottomClearance,
        )
        }

        WorkspaceTab.THREADS -> ThreadsScreen(
            coreClient = coreClient,
            onOpenPairing = onOpenPairing,
            onOpenThread = onOpenThread,
            viewModel = tabViewModels.threads,
        )

        WorkspaceTab.INBOX -> InboxScreen(
            coreClient = coreClient,
            onOpenPairing = onOpenPairing,
            onOpenThread = onOpenThread,
            viewModel = tabViewModels.inbox,
        )

        WorkspaceTab.LIBRARY -> LibraryScreen(
            coreClient = coreClient,
            cutoverStateFlow = cutoverStateFlow,
            onRetryCutover = onRetryCutover,
            onOpenPairing = onOpenPairing,
            isPreviewDemoActive = isPreviewDemoActive,
            onTogglePreviewDemo = onTogglePreviewDemo,
            onSelectSectionCallback = onSelectLibrarySection,
            navigableSections = DEFAULT_NAVIGABLE_LIBRARY_SECTIONS,
            viewModel = tabViewModels.library,
        )
    }
}
