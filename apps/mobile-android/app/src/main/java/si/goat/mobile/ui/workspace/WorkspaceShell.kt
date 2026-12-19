package si.goat.mobile.ui.workspace

import androidx.activity.compose.BackHandler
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
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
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
import si.goat.mobile.core.DiffScope
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.LibrarySectionId
import si.goat.mobile.core.WorkspaceSnapshot
import si.goat.mobile.features.diffviewer.DiffViewerScreen
import si.goat.mobile.features.pullrequests.PullRequestsScreen
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.features.bots.BotsScreen
import si.goat.mobile.ui.features.bots.BotsViewModel
import si.goat.mobile.ui.features.inbox.FailClosedInboxBiometricAuthorizer
import si.goat.mobile.ui.features.inbox.InboxBiometricAuthorizer
import si.goat.mobile.ui.features.inbox.InboxScreen
import si.goat.mobile.ui.features.inbox.InboxViewModel
import si.goat.mobile.ui.features.library.DEFAULT_NAVIGABLE_LIBRARY_SECTIONS
import si.goat.mobile.ui.features.library.LibraryScreen
import si.goat.mobile.ui.features.library.LibraryViewModel
import si.goat.mobile.ui.features.pairing.PairingScreen
import si.goat.mobile.ui.features.thread.ThreadDetailScreen
import si.goat.mobile.ui.features.thread.ThreadDraftStore
import si.goat.mobile.ui.features.threads.ThreadGroupingMode
import si.goat.mobile.ui.features.threads.ThreadsScreen
import si.goat.mobile.ui.features.threads.ThreadsViewModel
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

private enum class ActiveOverlay {
    NONE,
    PAIRING,
    THREAD,
    PULL_REQUESTS,
    DIFF,
}

internal enum class WorkspaceHeaderActionKind {
    REFRESH_BOTS,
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
    WorkspaceTab.BOTS -> WorkspaceHeaderActionKind.REFRESH_BOTS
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
    val bots: BotsViewModel,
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
    modifier: Modifier = Modifier,
) {
    val snapshot by coreClient.workspace.collectAsStateWithLifecycle()
    val cutoverState by cutoverStateFlow.collectAsStateWithLifecycle()
    val scope = rememberCoroutineScope()
    val draftStore = remember(coreClient) { ThreadDraftStore() }
    val latestRetryCutover by rememberUpdatedState(onRetryCutover)

    var selectedTab by rememberSaveable { mutableStateOf(WorkspaceTab.THREADS) }
    var activeOverlay by rememberSaveable { mutableStateOf(ActiveOverlay.NONE) }
    var selectedThreadId by rememberSaveable { mutableStateOf<String?>(null) }
    var workspaceNotice by remember(coreClient) { mutableStateOf<String?>(null) }
    val openThreadDispatch = remember { mutableStateOf<(String) -> Unit>({}) }

    // Hoist all 4 tab ViewModels at shell scope so tab switches, overlays, and width changes never
    // destroy search queries, filters, draft inbox answers, or undo banners (Audit-N1 P0-7).
    val tabVmScope = remember(coreClient, cutoverStateFlow, biometricAuthorizer) {
        CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    }
    DisposableEffect(tabVmScope) {
        onDispose { tabVmScope.cancel() }
    }
    val tabViewModels = remember(coreClient, cutoverStateFlow, biometricAuthorizer, tabVmScope) {
        WorkspaceTabViewModels(
            bots = BotsViewModel(
                coreClient = coreClient,
                scope = tabVmScope,
                onOpenThread = { threadId -> openThreadDispatch.value(threadId) },
            ),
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

    LaunchedEffect(coreClient) {
        selectedThreadId = null
        workspaceNotice = null
        if (activeOverlay == ActiveOverlay.THREAD) {
            activeOverlay = ActiveOverlay.NONE
        }
    }

    val threadsState by tabViewModels.threads.uiState.collectAsStateWithLifecycle()
    val inboxState by tabViewModels.inbox.uiState.collectAsStateWithLifecycle()

    BoxWithConstraints(
        modifier = modifier
            .fillMaxSize()
            .background(GoatTheme.colors.screen),
    ) {
        val windowLayout = WorkspaceWindowLayout.fromWidth(maxWidth)

        // Normalize thread overlay across compact <-> expanded split transitions so BackHandler
        // never intercepts an invisible overlay.
        LaunchedEffect(windowLayout.showsSplitDetailPane) {
            if (windowLayout.showsSplitDetailPane && activeOverlay == ActiveOverlay.THREAD) {
                activeOverlay = ActiveOverlay.NONE
            }
        }

        val effectiveOverlay = when {
            activeOverlay == ActiveOverlay.PAIRING -> ActiveOverlay.PAIRING
            activeOverlay == ActiveOverlay.PULL_REQUESTS -> ActiveOverlay.PULL_REQUESTS
            activeOverlay == ActiveOverlay.DIFF -> ActiveOverlay.DIFF
            activeOverlay == ActiveOverlay.THREAD &&
                !windowLayout.showsSplitDetailPane &&
                !selectedThreadId.isNullOrBlank() -> ActiveOverlay.THREAD
            else -> ActiveOverlay.NONE
        }

        BackHandler(enabled = effectiveOverlay != ActiveOverlay.NONE) {
            activeOverlay = ActiveOverlay.NONE
        }

        val openThread: (String) -> Unit = { threadId ->
            if (threadId.isNotBlank()) {
                workspaceNotice = null
                selectedThreadId = threadId
                if (!windowLayout.showsSplitDetailPane) {
                    activeOverlay = ActiveOverlay.THREAD
                }
            }
        }
        openThreadDispatch.value = openThread

        val createNewThread: () -> Unit = {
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

        val handleLibrarySection: (LibrarySectionId?) -> Unit = { section ->
            when (section) {
                LibrarySectionId.PULL_REQUESTS -> activeOverlay = ActiveOverlay.PULL_REQUESTS
                LibrarySectionId.ARCHIVE -> {
                    tabViewModels.threads.openArchivedView()
                    selectedTab = WorkspaceTab.THREADS
                }
                else -> Unit
            }
        }

        if (effectiveOverlay == ActiveOverlay.PAIRING) {
            PairingScreen(
                coreClient = coreClient,
                cutoverStateFlow = cutoverStateFlow,
                onRetryCutover = onRetryCutover,
                onNavigateBack = { activeOverlay = ActiveOverlay.NONE },
                isPreviewDemoActive = isPreviewDemoActive,
                onTogglePreviewDemo = onTogglePreviewDemo,
            )
            return@BoxWithConstraints
        }

        if (effectiveOverlay == ActiveOverlay.THREAD) {
            ThreadDetailScreen(
                threadId = selectedThreadId!!,
                coreClient = coreClient,
                onNavigateBack = { activeOverlay = ActiveOverlay.NONE },
                draftStore = draftStore,
                isPreviewDemoActive = isPreviewDemoActive,
            )
            return@BoxWithConstraints
        }

        if (effectiveOverlay == ActiveOverlay.PULL_REQUESTS) {
            PullRequestsScreen(
                coreClient = coreClient,
                onNavigateBack = { activeOverlay = ActiveOverlay.NONE },
                onJumpToDiff = { activeOverlay = ActiveOverlay.DIFF },
            )
            return@BoxWithConstraints
        }

        if (effectiveOverlay == ActiveOverlay.DIFF) {
            DiffViewerScreen(
                threadId = selectedThreadId,
                coreClient = coreClient,
                initialScope = DiffScope.BRANCH_BASE,
                onNavigateBack = { activeOverlay = ActiveOverlay.NONE },
            )
            return@BoxWithConstraints
        }

        val showTopCutoverAlert = cutoverState is CutoverMigrationState.Incomplete ||
            cutoverState is CutoverMigrationState.Failed

        val headerTrailingAction: (@Composable () -> Unit)? = buildHeaderTrailingAction(
            selectedTab = selectedTab,
            threadsGroupingMode = threadsState.groupingMode,
            hasUnreadInboxDone = inboxState.hasUnreadDone,
            onRefreshBots = tabViewModels.bots::refresh,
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
                isPreviewDemoActive = isPreviewDemoActive,
                onTogglePreviewDemo = onTogglePreviewDemo,
                onSelectTab = { tab -> selectedTab = tab },
                onOpenPairing = { activeOverlay = ActiveOverlay.PAIRING },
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
                isPreviewDemoActive = isPreviewDemoActive,
                onTogglePreviewDemo = onTogglePreviewDemo,
                onSelectTab = { tab -> selectedTab = tab },
                onOpenPairing = { activeOverlay = ActiveOverlay.PAIRING },
                onOpenThread = openThread,
                onCreateNewThread = createNewThread,
                onSelectLibrarySection = handleLibrarySection,
            )
        }
    }
}

private fun buildHeaderTrailingAction(
    selectedTab: WorkspaceTab,
    threadsGroupingMode: ThreadGroupingMode,
    hasUnreadInboxDone: Boolean,
    onRefreshBots: () -> Unit,
    onToggleThreadsGrouping: () -> Unit,
    onMarkAllInboxRead: () -> Unit,
): (@Composable () -> Unit)? = when (resolveWorkspaceHeaderActionKind(selectedTab, hasUnreadInboxDone)) {
    WorkspaceHeaderActionKind.REFRESH_BOTS -> {
        {
            WorkspaceHeaderIconButton(
                imageVector = Icons.Rounded.Refresh,
                contentDescription = "Refresh bots",
                onClick = onRefreshBots,
            )
        }
    }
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
                cutoverStateFlow = cutoverStateFlow,
                onRetryCutover = onRetryCutover,
                isPreviewDemoActive = isPreviewDemoActive,
                onTogglePreviewDemo = onTogglePreviewDemo,
                onOpenPairing = onOpenPairing,
                onOpenThread = onOpenThread,
                onSelectLibrarySection = onSelectLibrarySection,
            )
        }
    }
}

@Composable
private fun AdaptiveRailWorkspace(
    windowLayout: WorkspaceWindowLayout,
    snapshot: WorkspaceSnapshot,
    coreClient: GoatCoreClient,
    tabViewModels: WorkspaceTabViewModels,
    draftStore: ThreadDraftStore,
    cutoverState: CutoverMigrationState,
    cutoverStateFlow: StateFlow<CutoverMigrationState>,
    showTopCutoverAlert: Boolean,
    workspaceNotice: String?,
    onDismissWorkspaceNotice: () -> Unit,
    onRetryCutover: () -> Unit,
    selectedTab: WorkspaceTab,
    selectedThreadId: String?,
    headerTrailingAction: (@Composable () -> Unit)?,
    isPreviewDemoActive: Boolean,
    onTogglePreviewDemo: (() -> Unit)?,
    onSelectTab: (WorkspaceTab) -> Unit,
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
    onCreateNewThread: () -> Unit,
    onSelectLibrarySection: (LibrarySectionId?) -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.navigationBars),
    ) {
        WorkspaceSideRail(
            usesWideRail = windowLayout.usesWideRail,
            selectedTab = selectedTab,
            needsYouCount = snapshot.needsYouCount,
            onSelectTab = onSelectTab,
            onCreateNewThread = onCreateNewThread,
        )

        VerticalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)

        Column(
            modifier = Modifier
                .weight(if (windowLayout.showsSplitDetailPane) 0.44f else 1f)
                .fillMaxHeight(),
        ) {
            WorkspaceTabHeader(
                title = stringResource(selectedTab.labelRes),
                accountInitial = snapshot.accountInitial,
                onOpenAccount = onOpenPairing,
                trailingAction = headerTrailingAction,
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
            Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
                TabContentHost(
                    selectedTab = selectedTab,
                    coreClient = coreClient,
                    tabViewModels = tabViewModels,
                    cutoverStateFlow = cutoverStateFlow,
                    onRetryCutover = onRetryCutover,
                    isPreviewDemoActive = isPreviewDemoActive,
                    onTogglePreviewDemo = onTogglePreviewDemo,
                    onOpenPairing = onOpenPairing,
                    onOpenThread = onOpenThread,
                    onSelectLibrarySection = onSelectLibrarySection,
                )
            }
        }

        if (windowLayout.showsSplitDetailPane) {
            VerticalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
            Box(
                modifier = Modifier
                    .weight(0.56f)
                    .fillMaxHeight(),
            ) {
                val activeId = selectedThreadId
                if (activeId != null) {
                    ThreadDetailScreen(
                        threadId = activeId,
                        coreClient = coreClient,
                        onNavigateBack = null,
                        draftStore = draftStore,
                        isPreviewDemoActive = isPreviewDemoActive,
                    )
                } else {
                    SplitDetailEmptyPane(onStartThread = onCreateNewThread)
                }
            }
        }
    }
}

@Composable
private fun WorkspaceHeaderBanners(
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
private fun TabContentHost(
    selectedTab: WorkspaceTab,
    coreClient: GoatCoreClient,
    tabViewModels: WorkspaceTabViewModels,
    cutoverStateFlow: StateFlow<CutoverMigrationState>,
    onRetryCutover: () -> Unit,
    isPreviewDemoActive: Boolean,
    onTogglePreviewDemo: (() -> Unit)?,
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
    onSelectLibrarySection: (LibrarySectionId?) -> Unit,
) {
    when (selectedTab) {
        WorkspaceTab.BOTS -> BotsScreen(
            coreClient = coreClient,
            onOpenPairing = onOpenPairing,
            onOpenThread = onOpenThread,
            onSelectBot = { bot -> onOpenThread("bot:${bot.id}") },
            viewModel = tabViewModels.bots,
        )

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
