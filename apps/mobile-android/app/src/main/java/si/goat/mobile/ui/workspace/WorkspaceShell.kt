package si.goat.mobile.ui.workspace

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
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
import androidx.compose.material3.Scaffold
import androidx.compose.material3.VerticalDivider
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import si.goat.mobile.CutoverMigrationState
import si.goat.mobile.R
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.LibrarySectionId
import si.goat.mobile.core.WorkspaceSnapshot
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.features.bots.BotsScreen
import si.goat.mobile.ui.features.inbox.InboxScreen
import si.goat.mobile.ui.features.library.LibraryScreen
import si.goat.mobile.ui.features.pairing.PairingScreen
import si.goat.mobile.ui.features.thread.ThreadDetailScreen
import si.goat.mobile.ui.features.threads.ThreadsScreen
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

private enum class ActiveOverlay {
    NONE,
    PAIRING,
    THREAD,
}

@Composable
fun GoatWorkspaceApp(
    coreClient: GoatCoreClient,
    cutoverStateFlow: StateFlow<CutoverMigrationState> = remember {
        MutableStateFlow(CutoverMigrationState.NoLegacyData)
    },
    onRetryCutover: () -> Unit = {},
    isPreviewDemoActive: Boolean = false,
    onTogglePreviewDemo: (() -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val snapshot by coreClient.workspace.collectAsStateWithLifecycle()
    val cutoverState by cutoverStateFlow.collectAsStateWithLifecycle()
    val scope = rememberCoroutineScope()

    var selectedTab by rememberSaveable { mutableStateOf(WorkspaceTab.THREADS) }
    var activeOverlay by rememberSaveable { mutableStateOf(ActiveOverlay.NONE) }
    var selectedThreadId by rememberSaveable { mutableStateOf<String?>(null) }
    var activeLibrarySection by rememberSaveable { mutableStateOf<LibrarySectionId?>(null) }

    BackHandler(enabled = activeOverlay != ActiveOverlay.NONE) {
        activeOverlay = ActiveOverlay.NONE
    }

    BoxWithConstraints(
        modifier = modifier
            .fillMaxSize()
            .background(GoatTheme.colors.screen),
    ) {
        val windowLayout = WorkspaceWindowLayout.fromWidth(maxWidth)

        val openThread: (String) -> Unit = { threadId ->
            selectedThreadId = threadId
            if (!windowLayout.showsSplitDetailPane) {
                activeOverlay = ActiveOverlay.THREAD
            }
        }
        val createNewThread: () -> Unit = {
            scope.launch {
                val (_, createdId) = coreClient.createThread()
                openThread(createdId ?: "new-thread")
            }
        }

        if (activeOverlay == ActiveOverlay.PAIRING) {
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

        if (activeOverlay == ActiveOverlay.THREAD && !windowLayout.showsSplitDetailPane) {
            ThreadDetailScreen(
                threadId = selectedThreadId ?: "new-thread",
                coreClient = coreClient,
                onNavigateBack = { activeOverlay = ActiveOverlay.NONE },
            )
            return@BoxWithConstraints
        }

        val showTopCutoverAlert = cutoverState is CutoverMigrationState.Incomplete ||
            cutoverState is CutoverMigrationState.Failed

        if (windowLayout.usesNavigationRail) {
            AdaptiveRailWorkspace(
                windowLayout = windowLayout,
                snapshot = snapshot,
                coreClient = coreClient,
                cutoverState = cutoverState,
                cutoverStateFlow = cutoverStateFlow,
                showTopCutoverAlert = showTopCutoverAlert,
                onRetryCutover = onRetryCutover,
                selectedTab = selectedTab,
                selectedThreadId = selectedThreadId,
                activeLibrarySection = activeLibrarySection,
                isPreviewDemoActive = isPreviewDemoActive,
                onTogglePreviewDemo = onTogglePreviewDemo,
                onSelectTab = { tab ->
                    selectedTab = tab
                    activeLibrarySection = null
                },
                onOpenPairing = { activeOverlay = ActiveOverlay.PAIRING },
                onOpenThread = openThread,
                onCreateNewThread = createNewThread,
                onSelectLibrarySection = { activeLibrarySection = it },
            )
        } else {
            CompactBottomBarWorkspace(
                snapshot = snapshot,
                coreClient = coreClient,
                cutoverState = cutoverState,
                cutoverStateFlow = cutoverStateFlow,
                showTopCutoverAlert = showTopCutoverAlert,
                onRetryCutover = onRetryCutover,
                selectedTab = selectedTab,
                activeLibrarySection = activeLibrarySection,
                isPreviewDemoActive = isPreviewDemoActive,
                onTogglePreviewDemo = onTogglePreviewDemo,
                onSelectTab = { tab ->
                    selectedTab = tab
                    activeLibrarySection = null
                },
                onOpenPairing = { activeOverlay = ActiveOverlay.PAIRING },
                onOpenThread = openThread,
                onCreateNewThread = createNewThread,
                onSelectLibrarySection = { activeLibrarySection = it },
            )
        }
    }
}

@Composable
private fun CompactBottomBarWorkspace(
    snapshot: WorkspaceSnapshot,
    coreClient: GoatCoreClient,
    cutoverState: CutoverMigrationState,
    cutoverStateFlow: StateFlow<CutoverMigrationState>,
    showTopCutoverAlert: Boolean,
    onRetryCutover: () -> Unit,
    selectedTab: WorkspaceTab,
    activeLibrarySection: LibrarySectionId?,
    isPreviewDemoActive: Boolean,
    onTogglePreviewDemo: (() -> Unit)?,
    onSelectTab: (WorkspaceTab) -> Unit,
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
    onCreateNewThread: () -> Unit,
    onSelectLibrarySection: (LibrarySectionId) -> Unit,
) {
    val colors = GoatTheme.colors
    Scaffold(
        containerColor = colors.screen,
        topBar = {
            WorkspaceTabHeader(
                title = stringResource(selectedTab.labelRes),
                accountInitial = snapshot.accountInitial,
                onOpenAccount = onOpenPairing,
                trailingAction = {
                    WorkspaceHeaderIconButton(
                        iconRes = R.drawable.ic_goat_settings,
                        contentDescription = stringResource(R.string.action_pair_machine),
                        onClick = onOpenPairing,
                    )
                },
                subRow = if (showTopCutoverAlert) {
                    {
                        WorkspaceCutoverAlertSubRow(
                            cutoverState = cutoverState,
                            onRetry = onRetryCutover,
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
                cutoverStateFlow = cutoverStateFlow,
                onRetryCutover = onRetryCutover,
                activeLibrarySection = activeLibrarySection,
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
    cutoverState: CutoverMigrationState,
    cutoverStateFlow: StateFlow<CutoverMigrationState>,
    showTopCutoverAlert: Boolean,
    onRetryCutover: () -> Unit,
    selectedTab: WorkspaceTab,
    selectedThreadId: String?,
    activeLibrarySection: LibrarySectionId?,
    isPreviewDemoActive: Boolean,
    onTogglePreviewDemo: (() -> Unit)?,
    onSelectTab: (WorkspaceTab) -> Unit,
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
    onCreateNewThread: () -> Unit,
    onSelectLibrarySection: (LibrarySectionId) -> Unit,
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
                trailingAction = {
                    WorkspaceHeaderIconButton(
                        iconRes = R.drawable.ic_goat_settings,
                        contentDescription = stringResource(R.string.action_pair_machine),
                        onClick = onOpenPairing,
                    )
                },
                subRow = if (showTopCutoverAlert) {
                    {
                        WorkspaceCutoverAlertSubRow(
                            cutoverState = cutoverState,
                            onRetry = onRetryCutover,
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
                    cutoverStateFlow = cutoverStateFlow,
                    onRetryCutover = onRetryCutover,
                    activeLibrarySection = activeLibrarySection,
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
                    )
                } else {
                    SplitDetailEmptyPane(onStartThread = onCreateNewThread)
                }
            }
        }
    }
}

@Composable
private fun WorkspaceCutoverAlertSubRow(
    cutoverState: CutoverMigrationState,
    onRetry: () -> Unit,
) {
    val message = when (cutoverState) {
        is CutoverMigrationState.Incomplete ->
            "Cutover migration incomplete (${cutoverState.report.failures.size} key(s) pending)."
        is CutoverMigrationState.Failed ->
            "Cutover migration failed (${cutoverState.errorCategory})."
        else -> return
    }
    Box(modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp)) {
        GoatFeedbackBanner(
            message = message,
            isWarning = cutoverState is CutoverMigrationState.Incomplete,
            isDanger = cutoverState is CutoverMigrationState.Failed,
            actionLabel = "Retry",
            onAction = onRetry,
        )
    }
}

@Composable
private fun TabContentHost(
    selectedTab: WorkspaceTab,
    coreClient: GoatCoreClient,
    cutoverStateFlow: StateFlow<CutoverMigrationState>,
    onRetryCutover: () -> Unit,
    activeLibrarySection: LibrarySectionId?,
    isPreviewDemoActive: Boolean,
    onTogglePreviewDemo: (() -> Unit)?,
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
    onSelectLibrarySection: (LibrarySectionId) -> Unit,
) {
    when (selectedTab) {
        WorkspaceTab.BOTS -> BotsScreen(
            coreClient = coreClient,
            onOpenPairing = onOpenPairing,
            onOpenThread = onOpenThread,
            onSelectBot = { bot -> onOpenThread("bot:${bot.id}") },
        )

        WorkspaceTab.THREADS -> ThreadsScreen(
            coreClient = coreClient,
            onOpenPairing = onOpenPairing,
            onOpenThread = onOpenThread,
        )

        WorkspaceTab.INBOX -> InboxScreen(
            coreClient = coreClient,
            onOpenPairing = onOpenPairing,
            onOpenThread = onOpenThread,
        )

        WorkspaceTab.LIBRARY -> LibraryScreen(
            coreClient = coreClient,
            cutoverStateFlow = cutoverStateFlow,
            onRetryCutover = onRetryCutover,
            onOpenPairing = onOpenPairing,
            isPreviewDemoActive = isPreviewDemoActive,
            onTogglePreviewDemo = onTogglePreviewDemo,
            selectedSectionOverride = activeLibrarySection,
            onSelectSectionCallback = onSelectLibrarySection,
        )
    }
}
