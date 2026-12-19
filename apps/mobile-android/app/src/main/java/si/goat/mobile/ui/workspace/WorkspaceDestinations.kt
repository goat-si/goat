package si.goat.mobile.ui.workspace

import androidx.activity.compose.BackHandler
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import si.goat.mobile.core.DiffScope
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.devicepreview.DevicePreviewDestination
import si.goat.mobile.features.devicepreview.DevicePreviewSource
import si.goat.mobile.features.diffviewer.DiffViewerScreen
import si.goat.mobile.features.git.GitBranchesDestination
import si.goat.mobile.features.git.GitCommitDestination
import si.goat.mobile.features.git.GitConfirmDestination
import si.goat.mobile.features.git.GitOverviewDestination
import si.goat.mobile.features.media.MediaStudioDestination
import si.goat.mobile.features.notes.NoteConflictDestination
import si.goat.mobile.features.notes.NoteDestination
import si.goat.mobile.features.notes.NoteStartWorkDestination
import si.goat.mobile.features.notes.NotesDestination
import si.goat.mobile.features.pullrequests.PullRequestsScreen
import si.goat.mobile.features.remotebrowser.RemoteBrowserDestination
import si.goat.mobile.features.remotebrowser.RemoteBrowserSource
import si.goat.mobile.features.usage.registerUsageDestinations
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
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
    // Existing threads only; drafts belong to the thread lane (A3) and stay closed until it registers them.
    registerPartial(
        GoatRouteName.Thread,
        canDraw = { route -> (route as GoatRoute.Thread).target is GoatThreadTarget.Existing },
    ) { route ->
        val navigator = LocalGoatNavigator.current
        ThreadDetailScreen(
            threadId = checkNotNull(route.threadRef).threadId,
            coreClient = coreClient,
            onNavigateBack = { navigator.goBack() },
            draftStore = draftStore,
            isPreviewDemoActive = isPreviewDemoActive,
        )
    }
    registerPairingDestinations(coreClient)
    registerUsageDestinations(coreClient)
    register(GoatRouteName.PullRequests) {
        PullRequestsDestination(coreClient, lastOpenedThreadId)
    }
    // Lane A8: RN GitOverview, GitCommit, GitBranches, GitConfirm (Stack.tsx:1012-1061).
    register(GoatRouteName.GitOverview) { route -> GitOverviewDestination(route as GoatRoute.GitOverview, coreClient) }
    register(GoatRouteName.GitCommit) { route -> GitCommitDestination(route as GoatRoute.GitCommit, coreClient) }
    register(GoatRouteName.GitBranches) { route -> GitBranchesDestination(route as GoatRoute.GitBranches, coreClient) }
    register(GoatRouteName.GitConfirm) { route -> GitConfirmDestination(route as GoatRoute.GitConfirm, coreClient) }
    // Lane A8: RN Notes, Note, NoteConflict, NoteStartWork (Stack.tsx:684-706).
    register(GoatRouteName.Notes) { NotesDestination(coreClient) }
    register(GoatRouteName.Note) { route -> NoteDestination(route as GoatRoute.Note, coreClient) }
    register(GoatRouteName.NoteConflict) { route -> NoteConflictDestination(route as GoatRoute.NoteConflict, coreClient) }
    register(GoatRouteName.NoteStartWork) { route -> NoteStartWorkDestination(route as GoatRoute.NoteStartWork, coreClient) }
    // Lane A8: RN MediaStudio (Stack.tsx:675-683), opened from the account menu and the composer + menu.
    register(GoatRouteName.MediaStudio) { route -> MediaStudioDestination(route as GoatRoute.MediaStudio, coreClient) }
    if (remoteBrowserSource != null) {
        register(GoatRouteName.ThreadBrowserPreview) { route ->
            val browserRoute = route as GoatRoute.ThreadBrowserPreview
            val navigator = LocalGoatNavigator.current
            RemoteBrowserDestination(
                threadId = browserRoute.ref.threadId,
                source = remoteBrowserSource,
                tabId = browserRoute.tabId,
                surface = browserRoute.surface,
            ) { navigator.goBack() }
        }
    }
    if (devicePreviewSource != null) {
        register(GoatRouteName.ThreadDevicePreview) { route ->
            val deviceRoute = route as GoatRoute.ThreadDevicePreview
            val navigator = LocalGoatNavigator.current
            DevicePreviewDestination(
                threadId = deviceRoute.ref.threadId,
                source = devicePreviewSource,
                initialDeviceKey = deviceRoute.deviceKey,
            ) { navigator.goBack() }
        }
    }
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
