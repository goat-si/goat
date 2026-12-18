package si.goat.mobile.ui.workspace

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.FloatingActionButton
import androidx.compose.material3.FloatingActionButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationBarItemDefaults
import androidx.compose.material3.NavigationRail
import androidx.compose.material3.NavigationRailItem
import androidx.compose.material3.NavigationRailItemDefaults
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.VerticalDivider
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.LibrarySectionId
import si.goat.mobile.core.WorkspaceSnapshot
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
    modifier: Modifier = Modifier,
) {
    val snapshot by coreClient.workspace.collectAsStateWithLifecycle()
    val pairingState by coreClient.pairingState.collectAsStateWithLifecycle()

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

        if (activeOverlay == ActiveOverlay.PAIRING) {
            PairingScreen(
                penChannel = coreClient.penChannel,
                pairingState = pairingState,
                onSubmitLink = coreClient::submitPairingLink,
                onNavigateBack = { activeOverlay = ActiveOverlay.NONE },
            )
            return@BoxWithConstraints
        }

        if (activeOverlay == ActiveOverlay.THREAD && !windowLayout.showsSplitDetailPane) {
            val threadId = selectedThreadId ?: "new-thread"
            ThreadDetailScreen(
                threadId = threadId,
                coreClient = coreClient,
                onNavigateBack = { activeOverlay = ActiveOverlay.NONE },
            )
            return@BoxWithConstraints
        }

        if (windowLayout.usesNavigationRail) {
            AdaptiveRailWorkspace(
                windowLayout = windowLayout,
                snapshot = snapshot,
                coreClient = coreClient,
                selectedTab = selectedTab,
                selectedThreadId = selectedThreadId,
                activeLibrarySection = activeLibrarySection,
                onSelectTab = { tab ->
                    selectedTab = tab
                    activeLibrarySection = null
                },
                onOpenPairing = { activeOverlay = ActiveOverlay.PAIRING },
                onOpenThread = { threadId ->
                    selectedThreadId = threadId
                    if (!windowLayout.showsSplitDetailPane) {
                        activeOverlay = ActiveOverlay.THREAD
                    }
                },
                onSelectLibrarySection = { activeLibrarySection = it },
            )
        } else {
            CompactBottomBarWorkspace(
                snapshot = snapshot,
                coreClient = coreClient,
                selectedTab = selectedTab,
                activeLibrarySection = activeLibrarySection,
                onSelectTab = { tab ->
                    selectedTab = tab
                    activeLibrarySection = null
                },
                onOpenPairing = { activeOverlay = ActiveOverlay.PAIRING },
                onOpenThread = { threadId ->
                    selectedThreadId = threadId
                    activeOverlay = ActiveOverlay.THREAD
                },
                onSelectLibrarySection = { activeLibrarySection = it },
            )
        }
    }
}

@Composable
private fun CompactBottomBarWorkspace(
    snapshot: WorkspaceSnapshot,
    coreClient: GoatCoreClient,
    selectedTab: WorkspaceTab,
    activeLibrarySection: LibrarySectionId?,
    onSelectTab: (WorkspaceTab) -> Unit,
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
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
            )
        },
        bottomBar = {
            NavigationBar(
                containerColor = colors.navSurface,
                tonalElevation = 0.dp,
            ) {
                WorkspaceTab.FIXED_ORDER.forEach { tab ->
                    val selected = tab == selectedTab
                    val showBadge = tab.showsAttentionBadge(snapshot.needsYouCount)
                    NavigationBarItem(
                        selected = selected,
                        onClick = { onSelectTab(tab) },
                        icon = {
                            TabIconWithAttentionBadge(
                                iconRes = tab.iconRes,
                                showBadge = showBadge,
                                badgeCount = snapshot.needsYouCount,
                            )
                        },
                        label = {
                            Text(
                                text = stringResource(tab.labelRes),
                                style = MaterialTheme.typography.labelMedium,
                            )
                        },
                        colors = NavigationBarItemDefaults.colors(
                            selectedIconColor = colors.foreground,
                            selectedTextColor = colors.foreground,
                            unselectedIconColor = colors.foregroundMuted,
                            unselectedTextColor = colors.foregroundMuted,
                            indicatorColor = colors.navSelectedIndicator,
                        ),
                    )
                }
            }
        },
        floatingActionButton = {
            if (selectedTab == WorkspaceTab.BOTS || selectedTab == WorkspaceTab.THREADS) {
                FloatingActionButton(
                    onClick = { onOpenThread("new-thread") },
                    containerColor = colors.primary,
                    contentColor = colors.onPrimary,
                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                    elevation = FloatingActionButtonDefaults.elevation(
                        defaultElevation = 0.dp,
                        pressedElevation = 0.dp,
                    ),
                ) {
                    Icon(
                        painter = painterResource(R.drawable.ic_goat_new_thread),
                        contentDescription = stringResource(R.string.action_new_thread),
                        modifier = Modifier.size(22.dp),
                    )
                }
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
                snapshot = snapshot,
                coreClient = coreClient,
                activeLibrarySection = activeLibrarySection,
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
    selectedTab: WorkspaceTab,
    selectedThreadId: String?,
    activeLibrarySection: LibrarySectionId?,
    onSelectTab: (WorkspaceTab) -> Unit,
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
    onSelectLibrarySection: (LibrarySectionId) -> Unit,
) {
    val colors = GoatTheme.colors
    val railWidth = if (windowLayout.usesWideRail) 96.dp else 80.dp

    Row(
        modifier = Modifier
            .fillMaxSize()
            .background(colors.screen)
            .windowInsetsPadding(WindowInsets.navigationBars),
    ) {
        NavigationRail(
            modifier = Modifier
                .width(railWidth)
                .fillMaxHeight(),
            containerColor = colors.navSurface,
            header = {
                Spacer(modifier = Modifier.height(12.dp))
                FloatingActionButton(
                    onClick = { onOpenThread("new-thread") },
                    containerColor = colors.primary,
                    contentColor = colors.onPrimary,
                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                    elevation = FloatingActionButtonDefaults.elevation(
                        defaultElevation = 0.dp,
                        pressedElevation = 0.dp,
                    ),
                ) {
                    Icon(
                        painter = painterResource(R.drawable.ic_goat_new_thread),
                        contentDescription = stringResource(R.string.action_new_thread),
                        modifier = Modifier.size(20.dp),
                    )
                }
                Spacer(modifier = Modifier.height(12.dp))
            },
        ) {
            WorkspaceTab.FIXED_ORDER.forEach { tab ->
                val selected = tab == selectedTab
                val showBadge = tab.showsAttentionBadge(snapshot.needsYouCount)
                NavigationRailItem(
                    selected = selected,
                    onClick = { onSelectTab(tab) },
                    icon = {
                        TabIconWithAttentionBadge(
                            iconRes = tab.iconRes,
                            showBadge = showBadge,
                            badgeCount = snapshot.needsYouCount,
                        )
                    },
                    label = {
                        Text(
                            text = stringResource(tab.labelRes),
                            style = MaterialTheme.typography.labelMedium,
                        )
                    },
                    colors = NavigationRailItemDefaults.colors(
                        selectedIconColor = colors.foreground,
                        selectedTextColor = colors.foreground,
                        unselectedIconColor = colors.foregroundMuted,
                        unselectedTextColor = colors.foregroundMuted,
                        indicatorColor = colors.navSelectedIndicator,
                    ),
                )
            }
        }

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
            )
            Box(modifier = Modifier.weight(1f).fillMaxWidth()) {
                TabContentHost(
                    selectedTab = selectedTab,
                    snapshot = snapshot,
                    coreClient = coreClient,
                    activeLibrarySection = activeLibrarySection,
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
                    SplitDetailEmptyPane(onStartThread = { onOpenThread("new-thread") })
                }
            }
        }
    }
}

@Composable
private fun TabContentHost(
    selectedTab: WorkspaceTab,
    snapshot: WorkspaceSnapshot,
    coreClient: GoatCoreClient,
    activeLibrarySection: LibrarySectionId?,
    onOpenPairing: () -> Unit,
    onOpenThread: (String) -> Unit,
    onSelectLibrarySection: (LibrarySectionId) -> Unit,
) {
    when (selectedTab) {
        WorkspaceTab.BOTS -> BotsScreen(
            snapshot = snapshot,
            onOpenPairing = onOpenPairing,
            onSelectBot = { bot -> onOpenThread("bot:${bot.id}") },
        )

        WorkspaceTab.THREADS -> ThreadsScreen(
            snapshot = snapshot,
            onOpenPairing = onOpenPairing,
            onOpenThread = onOpenThread,
        )

        WorkspaceTab.INBOX -> InboxScreen(
            snapshot = snapshot,
            coreClient = coreClient,
            onOpenPairing = onOpenPairing,
            onOpenThread = onOpenThread,
        )

        WorkspaceTab.LIBRARY -> LibraryScreen(
            snapshot = snapshot,
            selectedSection = activeLibrarySection,
            onSelectSection = onSelectLibrarySection,
            onOpenPairing = onOpenPairing,
        )
    }
}

@Composable
private fun TabIconWithAttentionBadge(
    iconRes: Int,
    showBadge: Boolean,
    badgeCount: Int,
) {
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier.size(28.dp),
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            painter = painterResource(iconRes),
            contentDescription = null,
            modifier = Modifier.size(22.dp),
        )
        if (showBadge) {
            Box(
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .size(10.dp)
                    .clip(CircleShape)
                    .background(colors.attention)
                    .border(1.5.dp, colors.navSurface, CircleShape)
                    .semantics {
                        contentDescription = "$badgeCount items need your attention"
                    },
            )
        }
    }
}

@Composable
private fun SplitDetailEmptyPane(
    onStartThread: () -> Unit,
) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .fillMaxSize()
            .padding(32.dp),
        verticalArrangement = Arrangement.Center,
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Text(
            text = "Select a thread",
            style = MaterialTheme.typography.titleLarge,
            color = colors.foreground,
        )
        Spacer(modifier = Modifier.height(8.dp))
        Text(
            text = "Choose a conversation from the sidebar or start a new thread to stream live output.",
            style = MaterialTheme.typography.bodyMedium,
            color = colors.foregroundMuted,
        )
        Spacer(modifier = Modifier.height(20.dp))
        androidx.compose.material3.Button(
            onClick = onStartThread,
            shape = RoundedCornerShape(GoatTokens.CardRadius),
            colors = androidx.compose.material3.ButtonDefaults.buttonColors(
                containerColor = colors.primary,
                contentColor = colors.onPrimary,
            ),
            modifier = Modifier.height(GoatTokens.MinTouchTarget),
        ) {
            Text(text = stringResource(R.string.action_new_thread))
        }
    }
}
