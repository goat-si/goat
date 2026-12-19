package si.goat.mobile.ui.workspace

import androidx.activity.compose.BackHandler
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalUriHandler
import androidx.lifecycle.viewmodel.compose.viewModel
import si.goat.mobile.core.DiffScope
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.devicepreview.DevicePreviewDestination
import si.goat.mobile.features.devicepreview.DevicePreviewSource
import si.goat.mobile.features.diffviewer.DiffViewerScreen
import si.goat.mobile.features.newtask.NewTaskDraftDestination
import si.goat.mobile.features.newtask.registerNewTaskDestinations
import si.goat.mobile.features.pullrequests.PullRequestsScreen
import si.goat.mobile.features.remotebrowser.RemoteBrowserDestination
import si.goat.mobile.features.remotebrowser.RemoteBrowserSource
import si.goat.mobile.features.settingssuite.PreviewSettingsSuiteService
import si.goat.mobile.features.settingssuite.SettingsHubScreen
import si.goat.mobile.features.settingssuite.SettingsSuiteViewModel
import si.goat.mobile.features.settingssuite.UnconfiguredSettingsSuiteService
import si.goat.mobile.features.usage.registerUsageDestinations
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.features.newtask.startNewTask
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.features.pairing.registerPairingDestinations
import si.goat.mobile.ui.features.thread.ThreadDetailScreen
import si.goat.mobile.ui.features.thread.ThreadDraftStore

/**
 * The native screens behind RN routes. A lane mounts its screen with one line here, for example
 * `registry.register(GoatRouteName.SettingsUsage) { UsageScreen(coreClient) }`. A route without a line stays
 * closed: the navigator refuses it and entry points gated on `canOpen` stay hidden.
 *
 * `ThreadBrowserPreview` and `ThreadDevicePreview` open only with a host source for their streams. The Android
 * core client carries none yet, so the shell passes none and both stay closed until a transport provides one.
 */
internal fun GoatDestinationRegistry.registerWorkspaceDestinations(
    coreClient: GoatCoreClient,
    draftStore: ThreadDraftStore,
    isPreviewDemoActive: Boolean,
    remoteBrowserSource: RemoteBrowserSource? = null,
    devicePreviewSource: DevicePreviewSource? = null,
    lastOpenedThreadId: () -> String?,
) {
    // An existing thread, or a new-thread draft (lane A9, AdaptiveWorkspaceLayout.tsx:547-566).
    register(GoatRouteName.Thread) { route ->
        val target = (route as GoatRoute.Thread).target
        if (target is GoatThreadTarget.Draft) {
            NewTaskDraftDestination(target.draft, coreClient, isPreviewDemoActive)
            return@register
        }
        val navigator = LocalGoatNavigator.current
        ThreadDetailScreen(
            threadId = checkNotNull(route.threadRef).threadId,
            coreClient = coreClient,
            onNavigateBack = { navigator.goBack() },
            draftStore = draftStore,
            isPreviewDemoActive = isPreviewDemoActive,
        )
    }
    registerNewTaskDestinations(coreClient)
    registerPairingDestinations(coreClient)
    registerUsageDestinations(coreClient)
    register(GoatRouteName.PullRequests) {
        PullRequestsDestination(coreClient, lastOpenedThreadId)
    }
    // Lane 12F's Settings hub (Stack.tsx:289-301), mounted here until 12F registers its pages (pass-3 N1-04).
    register(GoatRouteName.Settings) { SettingsDestination(isPreviewDemoActive) }
    if (remoteBrowserSource != null) {
        register(GoatRouteName.ThreadBrowserPreview) { route ->
            val navigator = LocalGoatNavigator.current
            RemoteBrowserDestination(checkNotNull(route.threadRef).threadId, remoteBrowserSource) { navigator.goBack() }
        }
    }
    if (devicePreviewSource != null) {
        register(GoatRouteName.ThreadDevicePreview) { route ->
            val navigator = LocalGoatNavigator.current
            DevicePreviewDestination(checkNotNull(route.threadRef).threadId, devicePreviewSource) { navigator.goBack() }
        }
    }
}

/** RN `Settings`, the Settings list (SettingsRouteScreen.tsx), drawn by lane 12F's hub. */
@Composable
private fun SettingsDestination(isPreviewDemoActive: Boolean) {
    val navigator = LocalGoatNavigator.current
    val uriHandler = LocalUriHandler.current
    val viewModel: SettingsSuiteViewModel = viewModel {
        SettingsSuiteViewModel(if (isPreviewDemoActive) PreviewSettingsSuiteService() else UnconfiguredSettingsSuiteService())
    }
    fun openPage(name: GoatRouteName) {
        if (navigator.canOpen(name)) navigator.openSettings(checkNotNull(GoatRoute.settingsPageRoute(name)))
    }
    SettingsHubScreen(
        viewModel = viewModel,
        onOpenExternalUrl = { uriHandler.openUri(it) },
        onOpenDiagnostics = { openPage(GoatRouteName.SettingsDiagnostics) },
        onPairMachine = { openPage(GoatRouteName.SettingsEnvironmentNew) },
    )
}

/**
 * RN `PullRequests` (Stack.tsx:713-717). The native list opens its diff in place; Back from the diff returns
 * to the list, and Back from the list pops the route (pass-2 U1-28).
 */
@Composable
private fun PullRequestsDestination(coreClient: GoatCoreClient, lastOpenedThreadId: () -> String?) {
    val navigator = LocalGoatNavigator.current
    var showingDiff by rememberSaveable { mutableStateOf(false) }
    if (showingDiff) {
        BackHandler { showingDiff = false }
        DiffViewerScreen(
            threadId = lastOpenedThreadId(),
            coreClient = coreClient,
            initialScope = DiffScope.BRANCH_BASE,
            onNavigateBack = { showingDiff = false },
        )
    } else {
        PullRequestsScreen(
            coreClient = coreClient,
            onNavigateBack = { navigator.goBack() },
            onJumpToDiff = { showingDiff = true },
        )
    }
}

/**
 * Dock and header pieces other lanes own, each set with one line here once its screen exists. Unset pieces
 * stay hidden (lane rule: no entry point without a registered screen).
 */
internal class WorkspaceComposerHooks(
    /** Thread lane (A3): RN `handleStartNewTask` (AdaptiveWorkspaceLayout.tsx:504-566), the dock's New thread. */
    val startNewTask: (() -> Unit)? = null,
    /** Terminal lane: RN `NewTerminalSheet` (WorkspaceRootScreen.android.tsx:51-52, 172), the dock's New terminal. */
    val openTerminalLauncher: (() -> Unit)? = null,
    /** Tab bodies (A2): the Threads tab's Terminals filter (threadsTabFilter.ts:10). */
    val terminalsFilterOn: Boolean = false,
    /** Tab bodies (A2): the fleet selection (FleetSelectionStore) for the account menu's Media Studio row. */
    val selectedMachineId: String? = null,
)

/**
 * The hooks as wired today: New thread is lane A9's `startNewTask` (RN handleStartNewTask), shown while its
 * destinations (Thread drafts, Choose project) are registered. The terminal launcher, the Terminals filter and
 * the fleet selection comes from lane A2's FleetSelectionStore.
 */
@Composable
internal fun rememberWorkspaceComposerHooks(
    navigator: GoatNavigator,
    coreClient: GoatCoreClient,
    selectedMachineId: String?,
): WorkspaceComposerHooks {
    val canStartNewTask = navigator.canDraw(GoatRoute.Thread(GoatThreadTarget.Draft(GoatThreadDraft()))) &&
        navigator.canOpen(GoatRouteName.NewTaskProject)
    return remember(navigator, coreClient, canStartNewTask, selectedMachineId) {
        WorkspaceComposerHooks(
            startNewTask = if (canStartNewTask) {
                { navigator.startNewTask(coreClient.newTaskCatalog.value) }
            } else {
                null
            },
            selectedMachineId = selectedMachineId,
        )
    }
}

/**
 * Each tab's header title and trailing button (RN BotsTabScreen.tsx:758-777, ThreadsTabHeader.tsx:25-90,
 * InboxTabScreen.tsx:367-390, LibraryTabScreen.tsx:322). Lane A2 returns its composables here; null draws the
 * plain tab title and an empty trailing slot.
 */
internal object WorkspaceTabHeaderSlots {
    @Suppress("UNUSED_PARAMETER") // A2 reads the tab and its view models when it fills these in.
    fun title(tab: WorkspaceTab, tabs: WorkspaceTabViewModels): (@Composable () -> Unit)? = null

    @Suppress("UNUSED_PARAMETER") // A2 reads the tab and its view models when it fills these in.
    fun trailing(tab: WorkspaceTab, tabs: WorkspaceTabViewModels): (@Composable () -> Unit)? = null
}
