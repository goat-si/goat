package si.goat.mobile.ui.workspace

import si.goat.mobile.features.voiceinput.GlobalVoiceInputControl
import si.goat.mobile.features.wave11f.wave11fServicesFor
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Schedule
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.Text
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
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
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
import si.goat.mobile.core.BotSummary
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.LibrarySectionId
import si.goat.mobile.core.PenChannel
import si.goat.mobile.core.WorkspaceSnapshot
import si.goat.mobile.features.artifacts.ArtifactNoticeOverlay
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatNavigatorEffects
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.ui.components.GoatFeedbackBanner
import si.goat.mobile.ui.components.GoatFloatingDockLayout
import si.goat.mobile.ui.components.GoatHeaderCircleButton
import si.goat.mobile.ui.components.GoatHeaderTitle
import si.goat.mobile.ui.features.bots.BotsScreen
import si.goat.mobile.ui.features.bots.BotsViewModel
import si.goat.mobile.ui.features.inbox.FailClosedInboxBiometricAuthorizer
import si.goat.mobile.ui.features.inbox.InboxBiometricAuthorizer
import si.goat.mobile.ui.features.inbox.InboxScreen
import si.goat.mobile.ui.features.inbox.InboxViewModel
import si.goat.mobile.ui.features.library.DEFAULT_NAVIGABLE_LIBRARY_SECTIONS
import si.goat.mobile.ui.features.library.LibraryScreen
import si.goat.mobile.ui.features.library.LibraryViewModel
import si.goat.mobile.ui.features.pairing.openAddEnvironment
import si.goat.mobile.ui.features.thread.ThreadDraftStore
import si.goat.mobile.ui.features.threads.ThreadsScreen
import si.goat.mobile.ui.features.threads.ThreadsViewModel
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatType

internal enum class WorkspaceHeaderActionKind {
    REFRESH_BOTS,
    TOGGLE_THREAD_GROUPING,
    MARK_ALL_INBOX_READ,
    NONE,
}

/**
 * Pure per-tab trailing header action mapping (Audit-N1 P0-4).
 *
 * The leading account avatar opens the Account popover (never duplicated in the trailing slot).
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
    navigation: GoatNavigationState = remember { GoatNavigationState() },
    modifier: Modifier = Modifier,
) {
    val snapshot by coreClient.workspace.collectAsStateWithLifecycle()
    val cutoverState by cutoverStateFlow.collectAsStateWithLifecycle()
    val scope = rememberCoroutineScope()
    val draftStore = remember(coreClient) { ThreadDraftStore() }
    val latestRetryCutover by rememberUpdatedState(onRetryCutover)

    var selectedTab by rememberSaveable { mutableStateOf(WorkspaceTab.THREADS) }
    // The thread the split pane shows on wide windows, and the one the pull request diff reads.
    var selectedThreadId by rememberSaveable { mutableStateOf<String?>(null) }
    var workspaceNotice by remember(coreClient) { mutableStateOf<String?>(null) }
    var accountMenuOpen by rememberSaveable { mutableStateOf(false) }
    var botsMachineMenuOpen by remember { mutableStateOf(false) }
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
    LaunchedEffect(selectedTab) {
        botsMachineMenuOpen = false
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

    val threadsState by tabViewModels.threads.uiState.collectAsStateWithLifecycle()
    val botsState by tabViewModels.bots.uiState.collectAsStateWithLifecycle()

    val openSettingsPage: (GoatRouteName) -> Boolean = { pageName ->
        val page = GoatRoute.settingsPageRoute(pageName)
        when {
            page != null && navigator.canOpen(GoatRouteName.Settings) && navigator.canDraw(page) ->
                navigator.openSettings(page)
            page != null && navigator.canDraw(page) -> navigator.navigate(page)
            else -> false
        }
    }

    // Hook for Wave 11F (N5-201): app-root dictation owner with the edge pill (RN App.tsx:447-482).
    GlobalVoiceInputControl {
    // RN draws the artifact notice over the whole stack (Stack.tsx:587).
    Box(modifier) {
    GoatNavigationHost(navigator = navigator, modifier = Modifier) {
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
            openThreadDispatch.value = openThread

            val selectBot: (BotSummary) -> Unit = { bot ->
                val envId = snapshot.hosts.firstOrNull { it.name == bot.environmentName }?.id
                val botRoute = GoatRoute.GoatBot(botId = bot.id, rosterEnvironmentId = envId)
                if (!windowLayout.showsSplitDetailPane && navigator.canDraw(botRoute)) {
                    navigator.selectDetail(botRoute)
                } else {
                    openThread("bot:${bot.id}")
                }
            }

            val messageGoat: () -> Unit = {
                val mainBotRoute = GoatRoute.GoatBot()
                val firstBot = botsState.visibleBots.firstOrNull() ?: botsState.allBots.firstOrNull()
                when {
                    navigator.canDraw(mainBotRoute) -> navigator.selectDetail(mainBotRoute)
                    firstBot != null -> tabViewModels.bots.openQuickPrompt(firstBot)
                    else -> navigator.openAddEnvironment()
                }
            }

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
                    LibrarySectionId.PULL_REQUESTS -> {
                        if (navigator.canDraw(GoatRoute.PullRequests)) {
                            navigator.navigate(GoatRoute.PullRequests)
                        }
                    }
                    LibrarySectionId.ARCHIVE -> {
                        tabViewModels.threads.openArchivedView()
                        selectedTab = WorkspaceTab.THREADS
                    }
                    else -> Unit
                }
            }

            val showTopCutoverAlert = cutoverState is CutoverMigrationState.Incomplete ||
                cutoverState is CutoverMigrationState.Failed

            val headerCenterContent: (@Composable () -> Unit)? = when (selectedTab) {
                WorkspaceTab.THREADS -> {
                    val channelLabel = if (coreClient.penChannel == PenChannel.DEV || isPreviewDemoActive) {
                        "DEV"
                    } else {
                        null
                    }
                    { GoatBrandLockup(channelBadgeLabel = channelLabel) }
                }
                WorkspaceTab.INBOX -> {
                    {
                        val colors = GoatTheme.colors
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            GoatHeaderTitle(text = "Inbox")
                            if (snapshot.needsYouCount > 0) {
                                Box(
                                    modifier = Modifier
                                        .widthIn(min = 24.dp)
                                        .clip(CircleShape)
                                        .background(colors.primary)
                                        .semantics {
                                            contentDescription = "${snapshot.needsYouCount} pending"
                                        }
                                        .padding(horizontal = 7.dp, vertical = 2.dp),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Text(
                                        text = snapshot.needsYouCount.toString(),
                                        style = GoatType.Badge,
                                        color = colors.onPrimary,
                                    )
                                }
                            }
                        }
                    }
                }
                WorkspaceTab.BOTS -> {
                    {
                        val onlineCount = snapshot.hosts.count { it.isOnline }
                        val totalCount = snapshot.hosts.size
                        Box {
                            HomeMachinePill(
                                selectedMachineName = botsState.selectedMachine,
                                onlineCount = onlineCount,
                                totalCount = totalCount,
                                needsYouCount = snapshot.needsYouCount,
                                active = botsState.selectedMachine != null,
                                onClick = {
                                    if (snapshot.hosts.isEmpty()) {
                                        navigator.openAddEnvironment()
                                    } else {
                                        botsMachineMenuOpen = true
                                    }
                                },
                            )
                            HomeMachineFilterMenu(
                                expanded = botsMachineMenuOpen,
                                hosts = snapshot.hosts,
                                selectedMachineName = botsState.selectedMachine,
                                onDismiss = { botsMachineMenuOpen = false },
                                onSelectMachine = tabViewModels.bots::selectMachine,
                                onPairMachine = { navigator.openAddEnvironment() },
                            )
                        }
                    }
                }
                WorkspaceTab.LIBRARY -> null
            }

            val headerTrailingAction: (@Composable () -> Unit)? = when (selectedTab) {
                WorkspaceTab.THREADS -> {
                    {
                        val searching = threadsState.isSearchOpen
                        GoatHeaderCircleButton(
                            icon = if (searching) Icons.Rounded.Close else Icons.Rounded.Search,
                            contentDescription = if (searching) "Cancel search" else "Search threads",
                            onClick = tabViewModels.threads::toggleSearchOpen,
                        )
                    }
                }
                WorkspaceTab.INBOX -> {
                    {
                        GoatHeaderCircleButton(
                            icon = Icons.Outlined.Schedule,
                            contentDescription = "Decision history",
                            onClick = {
                                if (!openSettingsPage(GoatRouteName.SettingsDecisionInbox)) {
                                    workspaceNotice = "Decision history is not available on this host yet."
                                }
                            },
                        )
                    }
                }
                WorkspaceTab.BOTS -> {
                    {
                        GoatHeaderCircleButton(
                            icon = Icons.Rounded.Add,
                            contentDescription = "New bot",
                            onClick = {
                                val primaryBot = botsState.visibleBots.firstOrNull()
                                    ?: botsState.allBots.firstOrNull()
                                if (primaryBot != null) {
                                    tabViewModels.bots.openQuickPrompt(primaryBot)
                                } else {
                                    navigator.openAddEnvironment()
                                }
                            },
                        )
                    }
                }
                WorkspaceTab.LIBRARY -> null
            }

            val openPrCount = snapshot.librarySections
                .firstOrNull { it.id == LibrarySectionId.PULL_REQUESTS }
                ?.itemCount
                ?: 0

            AccountMenuPopover(
                open = accountMenuOpen,
                accountInitial = snapshot.accountInitial,
                hosts = snapshot.hosts,
                openPrCount = openPrCount,
                canOpenMediaStudio = navigator.canOpen(GoatRouteName.MediaStudio),
                onDismiss = { accountMenuOpen = false },
                onOpenAccount = { openSettingsPage(GoatRouteName.SettingsAccount) },
                onOpenPairedHosts = {
                    if (!openSettingsPage(GoatRouteName.SettingsEnvironments) &&
                        navigator.canDraw(GoatRoute.Connections)
                    ) {
                        navigator.navigate(GoatRoute.Connections)
                    }
                },
                onOpenPullRequests = {
                    if (navigator.canDraw(GoatRoute.PullRequests)) {
                        navigator.navigate(GoatRoute.PullRequests)
                    }
                },
                onOpenMediaStudio = { environmentId ->
                    val route = GoatRoute.MediaStudio(environmentId)
                    if (navigator.canDraw(route)) {
                        navigator.navigate(route)
                    }
                },
                onOpenUsage = { openSettingsPage(GoatRouteName.SettingsUsage) },
                onOpenSettings = {
                    if (navigator.canDraw(GoatRoute.Settings)) {
                        navigator.navigate(GoatRoute.Settings)
                    }
                },
                onOpenPairMachine = { navigator.openAddEnvironment() },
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
                    headerCenterContent = headerCenterContent,
                    headerTrailingAction = headerTrailingAction,
                    isPreviewDemoActive = isPreviewDemoActive,
                    onTogglePreviewDemo = onTogglePreviewDemo,
                    onSelectTab = { tab -> selectedTab = tab },
                    onOpenAccountMenu = { accountMenuOpen = true },
                    onOpenPairing = { navigator.openAddEnvironment() },
                    onOpenThread = openThread,
                    onSelectBot = selectBot,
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
                    headerCenterContent = headerCenterContent,
                    headerTrailingAction = headerTrailingAction,
                    isPreviewDemoActive = isPreviewDemoActive,
                    onTogglePreviewDemo = onTogglePreviewDemo,
                    onSelectTab = { tab -> selectedTab = tab },
                    onOpenAccountMenu = { accountMenuOpen = true },
                    onOpenPairing = { navigator.openAddEnvironment() },
                    onOpenThread = openThread,
                    onSelectBot = selectBot,
                    onCreateNewThread = createNewThread,
                    onMessageGoat = messageGoat,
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
    headerCenterContent: (@Composable () -> Unit)?,
    headerTrailingAction: (@Composable () -> Unit)?,
    isPreviewDemoActive: Boolean,
    onTogglePreviewDemo: (() -> Unit)?,
    onSelectTab: (WorkspaceTab) -> Unit,
    onOpenAccountMenu: () -> Unit,
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
    onSelectBot: (BotSummary) -> Unit,
    onCreateNewThread: () -> Unit,
    onMessageGoat: () -> Unit,
    onSelectLibrarySection: (LibrarySectionId?) -> Unit,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.screen),
    ) {
        WorkspaceTabHeader(
            title = stringResource(selectedTab.labelRes),
            accountInitial = snapshot.accountInitial,
            onOpenAccount = onOpenAccountMenu,
            trailingAction = headerTrailingAction,
            centerContent = headerCenterContent,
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

        GoatFloatingDockLayout(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth(),
            dock = {
                HomeFloatingBottomDock(
                    selectedTab = selectedTab,
                    needsYouCount = snapshot.needsYouCount,
                    onSelectTab = onSelectTab,
                    onCreateNewThread = onCreateNewThread,
                    onMessageGoat = onMessageGoat,
                )
            },
        ) { dockContentPadding ->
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
                onSelectBot = onSelectBot,
                onSelectLibrarySection = onSelectLibrarySection,
                bottomContentPadding = dockContentPadding.calculateBottomPadding(),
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
    cutoverStateFlow: StateFlow<CutoverMigrationState>,
    onRetryCutover: () -> Unit,
    isPreviewDemoActive: Boolean,
    onTogglePreviewDemo: (() -> Unit)?,
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
    onSelectBot: (BotSummary) -> Unit = { bot -> onOpenThread("bot:${bot.id}") },
    onSelectLibrarySection: (LibrarySectionId?) -> Unit,
    bottomContentPadding: Dp = 16.dp,
) {
    when (selectedTab) {
        WorkspaceTab.BOTS -> BotsScreen(
            coreClient = coreClient,
            onOpenPairing = onOpenPairing,
            onOpenThread = onOpenThread,
            onSelectBot = onSelectBot,
            viewModel = tabViewModels.bots,
            bottomContentPadding = bottomContentPadding,
        )

        WorkspaceTab.THREADS -> ThreadsScreen(
            coreClient = coreClient,
            onOpenPairing = onOpenPairing,
            onOpenThread = onOpenThread,
            viewModel = tabViewModels.threads,
            bottomContentPadding = bottomContentPadding,
        )

        WorkspaceTab.INBOX -> InboxScreen(
            coreClient = coreClient,
            onOpenPairing = onOpenPairing,
            onOpenThread = onOpenThread,
            viewModel = tabViewModels.inbox,
            bottomContentPadding = bottomContentPadding,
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
            bottomContentPadding = bottomContentPadding,
        )
    }
}
