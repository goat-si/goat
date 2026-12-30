package si.goat.mobile.navigation

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewmodel.compose.viewModel
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.list.ClearManualUnreadOnOpen
import si.goat.mobile.features.threads.newtask.NewTaskListFilters
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewDestination
import si.goat.mobile.features.devtools.diff.registerDevToolsDestinations
import si.goat.mobile.features.liveview.devicepreview.DevicePreviewSource
import si.goat.mobile.features.liveview.devicepreview.isGoatEntryOnTop
import si.goat.mobile.features.bots.chat.registerGoatBot
import si.goat.mobile.features.threads.newtask.NewTaskDraftDestination
import si.goat.mobile.features.threads.newtask.registerNewTaskDestinations
import si.goat.mobile.features.prs.registerPullRequestDestinations
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserDestination
import si.goat.mobile.features.liveview.remotebrowser.RemoteBrowserSource
import si.goat.mobile.features.richcontent.livehtml.ProvideThreadWidgetVisibility
import si.goat.mobile.features.richcontent.registerRichContentDestinations
import si.goat.mobile.features.settings.registerSettingsSuite
import si.goat.mobile.features.usage.registerUsageDestinations
import si.goat.mobile.features.threads.newtask.startNewTask
import si.goat.mobile.features.pairing.flow.registerPairingDestinations
import si.goat.mobile.features.inbox.registerInboxDestinations
import si.goat.mobile.features.threads.detail.ThreadDetailScreen
import si.goat.mobile.features.threads.detail.registerProjectOverviewDestination
import si.goat.mobile.features.threads.detail.registerThreadAgentsForClient
import si.goat.mobile.features.threads.detail.registerThreadSheetDestinations
import si.goat.mobile.features.threads.detail.threadLinkOpener
import si.goat.mobile.features.threads.detail.ThreadDraftStore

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
        val entryKey = LocalGoatEntryKey.current
        val paneVisible = LocalWorkspacePaneVisible.current
        val ref = checkNotNull(route.threadRef)
        ClearManualUnreadOnOpen(ref.environmentId, ref.threadId)
        MarkThreadReadOnOpen(coreClient, ref.environmentId, ref.threadId)
        ProvideThreadWidgetVisibility(
            hostVisible = paneVisible && isGoatEntryOnTop(navigator.stack, entryKey),
        ) {
            ThreadDetailScreen(
                threadId = ref.threadId,
                threadRef = ref,
                coreClient = coreClient,
                onNavigateBack = { navigator.goBack() },
                onOpenThread = threadLinkOpener(
                    navigator = navigator,
                    environment = ref.environmentId,
                    workspaceProvider = { coreClient.workspace.value },
                ),
                draftStore = draftStore,
                isPreviewDemoActive = isPreviewDemoActive,
            )
        }
    }
    registerNewTaskDestinations(coreClient, draftStore)
    registerPairingDestinations(coreClient)
    registerInboxDestinations(coreClient)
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
                threadId = liveViewThreadKey(browserRoute.ref, isPreviewDemoActive),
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
                threadId = liveViewThreadKey(deviceRoute.ref, isPreviewDemoActive),
                source = devicePreviewSource,
                initialDeviceKey = deviceRoute.deviceKey,
                // RN useIsFocused (DevicePreviewRouteScreen.tsx:105,132): a sheet or page over the preview unfocuses it.
                isFocused = isGoatEntryOnTop(navigator.stack, entryKey),
            ) { navigator.goBack() }
        }
    }
    registerRichContentDestinations(coreClient, workspace = coreClient.workspace)
    registerDevToolsDestinations(coreClient, draftStore)
    registerThreadAgentsForClient(coreClient)
    registerThreadSheetDestinations(coreClient, draftStore)
    registerProjectOverviewDestination(coreClient)
}

/**
 * The thread key the full browser and device views open with. It names the paired machine and keeps a `goat2-remote:`
 * thread's own machine, so frames, control and Close tab reach that machine; a bare thread id falls back to the active
 * one. Not [GoatCoreClient.threadKey], which drops the relaying machine. The demo sources know their thread by the bare id.
 */
internal fun liveViewThreadKey(ref: GoatThreadRef, isPreviewDemoActive: Boolean): String = when {
    isPreviewDemoActive || ref.environmentId.isBlank() || HostScopedThreadId.DELIMITER in ref.threadId -> ref.threadId
    else -> HostScopedThreadId.format(ref.environmentId, ref.threadId)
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
 * New terminal, from anywhere in the workspace: the terminal screen without a thread asks for a machine and a folder
 * (features/devtools/terminal/NewTerminalScreen.kt). Null while no terminal screen is registered.
 */
internal fun newTerminalLauncher(navigator: GoatNavigator, selectedMachineId: String?): (() -> Unit)? {
    val route = GoatRoute.ThreadTerminal(GoatThreadRef(selectedMachineId.orEmpty(), threadId = ""), GoatTerminalTarget.New)
    return if (navigator.canDraw(route)) ({ navigator.navigate(route) }) else null
}

/** Pick the action from the capability at tap time. A catalog error must never create a host thread. */
internal suspend fun startWorkspaceThread(
    navigator: GoatNavigator,
    client: GoatCoreClient,
    machineName: String?,
    notice: (String) -> Unit,
) {
    if (client.supportsNewTaskCatalog) {
        navigator.startNewTask(
            client.newTaskCatalog.value,
            NewTaskListFilters(machineName = machineName),
            currentThread = navigator.stack.asReversed().firstNotNullOfOrNull { (it.route as? GoatRoute.Thread)?.threadRef },
        )
        return
    }
    val (result, id) = client.createThread()
    when (result) {
        CoreActionResult.Accepted -> if (id.isNullOrBlank()) {
            notice("Could not create thread: host returned no thread ID.")
        } else {
            val ref = threadRefFor(id, client.workspace.value)
            navigator.selectDetail(GoatRoute.Thread(GoatThreadTarget.Existing(ref)))
        }
        is CoreActionResult.QueuedOffline -> notice(result.message)
        is CoreActionResult.Unavailable -> notice(result.reason)
        is CoreActionResult.Rejected -> notice(result.message)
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

/** Tracks which thread this navigation entry last marked read so rotation does not override a later manual unread mark. */
internal class OpenedThreadReadHolder : ViewModel() {
    var marked: Pair<String, String>? = null
}

/** Sends canonical `mark_read` to the host once when a thread entry opens (P1 #11). */
@Composable
internal fun MarkThreadReadOnOpen(
    coreClient: GoatCoreClient,
    environmentId: String,
    threadId: String,
    nowEpochMs: () -> Long = System::currentTimeMillis,
) {
    val holder: OpenedThreadReadHolder = viewModel()
    LaunchedEffect(holder, coreClient, environmentId, threadId) {
        val target = environmentId to threadId
        if (holder.marked == target) return@LaunchedEffect
        holder.marked = target
        val actions = coreClient as? ThreadsListActionsClient ?: return@LaunchedEffect
        val key = if (environmentId.isBlank()) threadId else coreClient.threadKey(environmentId, threadId)
        actions.markThreadRead(key, nowEpochMs())
    }
}
