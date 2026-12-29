package si.goat.mobile.contactsheet

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.DpSize
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.flowOf
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.transport.InMemoryFleetKeyValueStore
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.features.adaptive.AdaptiveWorkspaceController
import si.goat.mobile.features.adaptive.AdaptiveWorkspaceRoot
import si.goat.mobile.features.adaptive.LocalAdaptiveWorkspace
import si.goat.mobile.features.adaptive.LocalWindowFoldSource
import si.goat.mobile.features.adaptive.WindowFold
import si.goat.mobile.features.adaptive.WindowFoldSource
import si.goat.mobile.designsystem.components.LocalGoatHaptics
import si.goat.mobile.designsystem.components.RecordingGoatHapticEngine
import si.goat.mobile.features.bots.tab.BotsScreen
import si.goat.mobile.features.bots.tab.BotsTabHeaderTitle
import si.goat.mobile.features.bots.tab.BotsTabHeaderTrailing
import si.goat.mobile.features.bots.tab.BotsTabState
import si.goat.mobile.features.inbox.InboxScreen
import si.goat.mobile.features.library.memory.LibraryScreen
import si.goat.mobile.features.library.memory.LibrarySearchState
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.list.ThreadsScreen
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.navigation.WorkspaceTabHeader
import si.goat.mobile.navigation.registerWorkspaceDestinations

/**
 * Mounts [AdaptiveWorkspaceRoot] the way the shell's mount hook does: the navigator over the app's registered
 * destinations, the real tab screens as the list and page slots, and a stand-in phone shell for compact windows.
 * Window size and fold are state, so a test can fold, unfold and rotate without recreating the activity.
 */
internal class AdaptiveWorkspaceHarness(
    val client: GoatCoreClient,
    size: DpSize,
    fold: WindowFold? = null,
    dark: Boolean = false,
    val navigation: GoatNavigationState = GoatNavigationState(),
) {
    var size by mutableStateOf(size)
    var fold by mutableStateOf(fold)
    var dark by mutableStateOf(dark)
    var newTaskRequests = 0
    /** Haptic cues the workspace played. */
    val haptics = RecordingGoatHapticEngine()
    lateinit var navigator: GoatNavigator
    /** The adaptive workspace's controller, read from inside the workspace. */
    var controller: AdaptiveWorkspaceController? = null

    fun openThread(index: Int = 0) {
        val thread = client.workspace.value.threads[index]
        navigator.selectDetail(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(thread.environmentId, thread.id))))
    }

    @Composable
    fun Content() {
        val registry = remember {
            GoatDestinationRegistry().apply { registerWorkspaceDestinations(client, ThreadDraftStore(), isPreviewDemoActive = true) { null } }
        }
        navigator = remember { GoatNavigator(navigation, registry) }
        val currentFold = fold
        val snapshot by client.workspace.collectAsStateWithLifecycle()
        GoatNativeTheme(darkTheme = dark, dynamicColor = false) {
            CompositionLocalProvider(
                LocalWindowFoldSource provides WindowFoldSource { flowOf(currentFold) },
                LocalGoatHaptics provides haptics,
            ) {
                Box(Modifier.requiredSize(size)) {
                    AdaptiveWorkspaceRoot(
                        navigator = navigator,
                        coreClient = client,
                        inboxBadgeCount = snapshot.needsYouCount,
                        onStartNewTask = { newTaskRequests += 1 },
                        sidebar = { tab -> Sidebar(tab) },
                        homeContent = { tab -> Page(tab) },
                        compactContent = {
                            controller = LocalAdaptiveWorkspace.current
                            GoatNavigationHost(navigator) {
                                Box(
                                    Modifier
                                        .fillMaxSize()
                                        .background(GoatTheme.colors.screen)
                                        .semantics { contentDescription = COMPACT_CONTENT },
                                ) {
                                    Column {
                                        WorkspaceTabHeader(title = PHONE_SHELL, accountInitial = "G", onOpenAccount = {})
                                        ThreadsScreen(client, onOpenPairing = {}, onOpenThread = { openThreadById(it) })
                                    }
                                }
                            }
                        },
                    )
                }
            }
        }
    }

    @Composable
    private fun Sidebar(tab: WorkspaceTab) {
        controller = LocalAdaptiveWorkspace.current
        val snapshot by client.workspace.collectAsStateWithLifecycle()
        val onlineHosts = snapshot.hosts.count { it.isOnline }
        Column {
            WorkspaceTabHeader(
                title = tab.name.lowercase().replaceFirstChar { it.uppercase() },
                accountInitial = snapshot.accountInitial,
                onOpenAccount = {},
                titleSlot = if (tab == WorkspaceTab.BOTS) {
                    {
                        BotsTabHeaderTitle(
                            machineName = null,
                            online = onlineHosts,
                            total = snapshot.hosts.size,
                            needsYou = snapshot.needsYouCount,
                            active = false,
                            onClick = {},
                        )
                    }
                } else {
                    null
                },
                trailingAction = if (tab == WorkspaceTab.BOTS && snapshot.hosts.isNotEmpty()) {
                    {
                        BotsTabHeaderTrailing(
                            searchOpen = false,
                            onSearch = {},
                            showReauthDot = false,
                            onConnectApps = {},
                            onClick = {},
                        )
                    }
                } else {
                    null
                },
            )
            when (tab) {
                WorkspaceTab.BOTS -> TestBots()
                else -> ThreadsScreen(client, onOpenPairing = {}, onOpenThread = { openThreadById(it) })
            }
        }
    }

    @Composable
    private fun Page(tab: WorkspaceTab) {
        when (tab) {
            WorkspaceTab.BOTS -> TestBots()
            WorkspaceTab.INBOX -> InboxScreen(client, onOpenPairing = {}, onOpenThread = { openThreadById(it) })
            WorkspaceTab.LIBRARY -> LibraryScreen(
                coreClient = client,
                search = remember { LibrarySearchState() },
                onOpenPairing = {},
                onOpenArtifact = { environmentId, machine, artifactId, actions ->
                    navigator.navigate(si.goat.mobile.features.artifacts.artifactViewerRoute(environmentId, machine, artifactId, showActions = actions))
                },
            )
            WorkspaceTab.THREADS -> Unit
        }
    }

    @Composable
    private fun TestBots() {
        val scope = rememberCoroutineScope()
        val state = remember(client, scope) { BotsTabState(client, InMemoryFleetKeyValueStore(), scope, {}, { _, _ -> }, { true }) }
        BotsScreen(client, state, onOpenPairing = {}, onManageMachines = {})
    }

    private fun openThreadById(id: String) {
        val thread = client.workspace.value.threads.firstOrNull { it.id == id } ?: return
        navigator.selectDetail(GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(thread.environmentId, thread.id))))
    }

    companion object {
        const val PHONE_SHELL = "Phone shell"
        const val COMPACT_CONTENT = "compact-content"
    }
}
