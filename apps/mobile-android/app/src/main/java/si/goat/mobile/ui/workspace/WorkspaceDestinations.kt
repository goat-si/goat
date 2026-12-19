package si.goat.mobile.ui.workspace

import androidx.activity.compose.BackHandler
import androidx.compose.runtime.Composable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import si.goat.mobile.core.DiffScope
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.GoatArtifactsClient
import si.goat.mobile.ui.features.library.ArtifactViewerDestination
import si.goat.mobile.features.devicepreview.DevicePreviewDestination
import si.goat.mobile.features.devicepreview.DevicePreviewSource
import si.goat.mobile.features.diffviewer.DiffViewerScreen
import si.goat.mobile.features.pullrequests.PullRequestsScreen
import si.goat.mobile.features.remotebrowser.RemoteBrowserDestination
import si.goat.mobile.features.remotebrowser.RemoteBrowserSource
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.ui.features.pairing.registerPairingDestinations
import si.goat.mobile.ui.features.thread.ThreadDetailScreen
import si.goat.mobile.ui.features.thread.ThreadDraftStore

/** Optional destination registrations supplied by an embedding host. */
internal val LocalWorkspaceDestinationExtension = staticCompositionLocalOf<(GoatDestinationRegistry.() -> Unit)?> { null }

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
    register(GoatRouteName.ArtifactViewer) { route -> ArtifactViewerDestination(coreClient as? GoatArtifactsClient, route as GoatRoute.ArtifactViewer) }
    registerPairingDestinations(coreClient)
    register(GoatRouteName.PullRequests) {
        PullRequestsDestination(coreClient, lastOpenedThreadId)
    }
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
