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
import si.goat.mobile.features.newtask.NewTaskDraftDestination
import si.goat.mobile.features.newtask.registerNewTaskDestinations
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
    // An existing thread, or a new-thread draft (lane A9, AdaptiveWorkspaceLayout.tsx:547-566).
    register(GoatRouteName.Thread) { route ->
        val target = (route as GoatRoute.Thread).target
        if (target is GoatThreadTarget.Draft) {
            NewTaskDraftDestination(target.draft, coreClient)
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
    registerNewTaskDestinations(coreClient, draftStore)

    registerPairingDestinations(coreClient)
    registerUsageDestinations(coreClient)
    register(GoatRouteName.PullRequests) {
        PullRequestsDestination(coreClient, lastOpenedThreadId)
    }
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
