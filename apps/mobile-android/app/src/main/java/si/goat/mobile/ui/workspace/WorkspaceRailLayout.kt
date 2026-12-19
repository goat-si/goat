package si.goat.mobile.ui.workspace

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.material3.VerticalDivider
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.CutoverMigrationState
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.LibrarySectionId
import si.goat.mobile.core.WorkspaceSnapshot
import si.goat.mobile.core.fleetMachines
import si.goat.mobile.ui.features.bots.BotsTabState
import si.goat.mobile.ui.features.bots.BotsTabHeaderTitle
import si.goat.mobile.features.pullrequests.thread.threadPullRequestsRef
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.features.thread.ThreadDetailScreen
import si.goat.mobile.ui.features.thread.ThreadDraftStore
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

// Medium and expanded windows: navigation rail, list, and on expanded the split thread pane (lane 12H owns this layout).
@Composable
internal fun AdaptiveRailWorkspace(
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
                titleSlot = if (selectedTab == WorkspaceTab.BOTS) {{
                    val machines = snapshot.fleetMachines()
                    BotsTabHeaderTitle(machines.find { it.id == botsState.fleetState.selectedMachineId }?.label,
                        machines.count { it.status == si.goat.mobile.core.FleetStatus.ONLINE }, machines.size,
                        machines.sumOf { it.waitingCount }, botsState.fleetState.selectedMachineId != null,
                        if (machines.isEmpty() && !botsState.canPair()) null else { { botsState.openFleet(snapshot) } })
                }} else if (selectedTab == WorkspaceTab.INBOX) {{
                    val empty = androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf(si.goat.mobile.core.InboxQueueSnapshot()) }
                    val queue = ((coreClient as? si.goat.mobile.core.InboxQueueClient)?.inboxQueue?.collectAsStateWithLifecycle() ?: empty).value
                    si.goat.mobile.ui.features.inbox.InboxTabHeaderTitle(queue.items.count { !it.routedToAgent })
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
            if (windowLayout.showsSplitDetailPane && selectedTab == WorkspaceTab.THREADS) {
                si.goat.mobile.ui.features.inbox.SplitDecisionInboxEntry(coreClient)
            }
            Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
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
                    // Lane A7 hook (N7-302): the PRs pill opens ThreadPullRequests, as WorkspaceDestinations does
                    // for the compact Thread route; hidden while the thread's machine is unknown.
                    val navigator = LocalGoatNavigator.current
                    val threadRef = threadPullRequestsRef(activeId, snapshot)
                    ThreadDetailScreen(
                        threadId = activeId,
                        coreClient = coreClient,
                        onNavigateBack = null,
                        draftStore = draftStore,
                        isPreviewDemoActive = isPreviewDemoActive,
                        onOpenPullRequests = threadRef?.let { GoatRoute.ThreadPullRequests(it) }
                            ?.takeIf { navigator.canDraw(it) }
                            ?.let { sheet -> { navigator.navigate(sheet) } },
                    )
                } else {
                    SplitDetailEmptyPane(onStartThread = onCreateNewThread)
                }
            }
        }
    }
}
