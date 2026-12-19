package si.goat.mobile.ui.workspace

import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.features.devicepreview.DevicePreviewDestination
import si.goat.mobile.features.devicepreview.DevicePreviewSource
import si.goat.mobile.features.devicepreview.isGoatEntryOnTop
import si.goat.mobile.features.domainkit.registerGitNotesMediaDestinations
import si.goat.mobile.features.newtask.NewTaskDraftDestination
import si.goat.mobile.features.newtask.registerNewTaskDestinations
import si.goat.mobile.features.goatbotfull.registerGoatBot
import si.goat.mobile.features.pullrequests.registerPullRequestDestinations
import si.goat.mobile.features.remotebrowser.RemoteBrowserDestination
import si.goat.mobile.features.remotebrowser.RemoteBrowserSource
import si.goat.mobile.features.richcontent.registerRichContentDestinations
import si.goat.mobile.features.settingssuite.registerSettingsSuite
import si.goat.mobile.features.usage.registerUsageDestinations
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.LocalGoatEntryKey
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
            routeEnvironmentId = checkNotNull(route.threadRef).environmentId,
            onOpenPullRequests = GoatRoute.ThreadPullRequests(checkNotNull(route.threadRef))
                .takeIf { navigator.canDraw(it) }
                ?.let { sheet -> { navigator.navigate(sheet) } },
        )
    }
    registerNewTaskDestinations(coreClient, draftStore)

    registerPairingDestinations(coreClient)
    registerUsageDestinations(coreClient)
    registerPullRequestDestinations(coreClient, draftStore)
    registerSettingsSuite(coreClient) // Wave 12F: Settings list and pages (N3-01)
    registerGoatBot(coreClient) // Wave 12F: GoatBot chat (N2-09)
    registerGitNotesMediaDestinations(coreClient) // Lane A8: Git sheets, Notes, Media studio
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
            val entryKey = LocalGoatEntryKey.current
            DevicePreviewDestination(
                threadId = deviceRoute.ref.threadId,
                source = devicePreviewSource,
                initialDeviceKey = deviceRoute.deviceKey,
                // RN useIsFocused (DevicePreviewRouteScreen.tsx:105,132): a sheet or page over the preview unfocuses it.
                isFocused = isGoatEntryOnTop(navigator.stack, entryKey),
            ) { navigator.goBack() }
        }
    }
    registerRichContentDestinations(coreClient)
}
