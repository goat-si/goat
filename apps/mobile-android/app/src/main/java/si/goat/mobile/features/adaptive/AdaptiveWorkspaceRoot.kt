package si.goat.mobile.features.adaptive

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import androidx.activity.ComponentActivity
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.core.util.Consumer
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.designsystem.components.LocalGoatHaptics
import si.goat.mobile.designsystem.components.NoOpGoatHapticEngine
import si.goat.mobile.designsystem.components.rememberGoatHaptics
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommand
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommandEffect
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommandHost
import si.goat.mobile.features.adaptive.keyboard.HardwareKeyboardCommandRegistry
import si.goat.mobile.features.adaptive.palette.CommandPalette
import si.goat.mobile.features.adaptive.shortcuts.EXTRA_SHORTCUT_HREF
import si.goat.mobile.features.adaptive.shortcuts.LauncherShortcutSyncState
import si.goat.mobile.features.adaptive.shortcuts.RecentThreadShortcutSync
import si.goat.mobile.features.adaptive.shortcuts.SharedPreferencesRecentThreadShortcutStore
import si.goat.mobile.features.adaptive.shortcuts.ShortcutManagerCompatPublisher
import si.goat.mobile.features.adaptive.shortcuts.activeThreadShortcut
import si.goat.mobile.features.adaptive.shortcuts.launcherShortcutHref
import si.goat.mobile.features.adaptive.shortcuts.openLauncherShortcut
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.WorkspaceTab

internal data class AdaptiveShortcutNavProjection(
    val topRoute: GoatRoute?,
    val includeNewTask: Boolean,
    val includeThreads: Boolean,
)

/** Narrow root projection so 20-host workspace ticks do not recompose [AdaptiveWorkspaceRoot]. */
internal fun Flow<WorkspaceSnapshot>.adaptiveRootHubConnectedFlow(): Flow<Boolean> =
    map { it.hosts.isNotEmpty() }.distinctUntilChanged()

/** Narrow shortcut sync projection that suppresses redundant emissions on unrelated workspace ticks. */
internal fun projectAdaptiveLauncherShortcutState(
    nav: AdaptiveShortcutNavProjection,
    snapshot: WorkspaceSnapshot,
): LauncherShortcutSyncState = LauncherShortcutSyncState(
    activeThread = activeThreadShortcut(nav.topRoute, snapshot.threads),
    // Not ready while no machine catalog is bound (RN knownEnvironmentsAtom waits for catalog.isReady).
    knownEnvironmentIds = if (snapshot.connectionState is CoreConnectionState.Unbound) {
        null
    } else {
        snapshot.hosts.filterNot { it.authExpired }.mapTo(HashSet(snapshot.hosts.size)) { it.id } // Not one that removed this phone.
    },
    includeNewTask = nav.includeNewTask,
    includeThreads = nav.includeThreads,
)

internal fun adaptiveLauncherShortcutSyncFlow(
    navFlow: Flow<AdaptiveShortcutNavProjection>,
    workspaceFlow: Flow<WorkspaceSnapshot>,
): Flow<LauncherShortcutSyncState> = combine(
    navFlow.distinctUntilChanged(),
    workspaceFlow,
    ::projectAdaptiveLauncherShortcutState,
).distinctUntilChanged()

/**
 * The workspace root for every window size, the one call the shell mounts around its navigator (RN Stack.tsx:
 * 560-575: HardwareKeyboardCommandProvider, AdaptiveWorkspaceLayout and DeferredAppShortcutsCoordinator).
 * It adds the hardware chords and Ctrl+K palette (U6-18, U6-19), the sidebar toggle, the adaptive layout
 * (U6-01..U6-17) and the launcher shortcuts with their intents (U6-20).
 *
 * @param onStartNewTask RN startNewTask; null hides New thread in the rail, the empty detail and the palette,
 *   and turns Ctrl+N off.
 * @param compactContent the phone shell (the root stack host with the dock) for compact windows.
 */
@Composable
fun AdaptiveWorkspaceRoot(
    navigator: GoatNavigator,
    coreClient: GoatCoreClient,
    inboxBadgeCount: Int,
    onStartNewTask: (() -> Unit)?,
    sidebar: @Composable (WorkspaceTab) -> Unit,
    homeContent: @Composable (WorkspaceTab) -> Unit,
    compactContent: @Composable () -> Unit,
    modifier: Modifier = Modifier,
) {
    val hubConnected by remember(coreClient) {
        coreClient.workspace.adaptiveRootHubConnectedFlow()
    }.collectAsStateWithLifecycle(initialValue = coreClient.workspace.value.hosts.isNotEmpty())
    val controller = rememberAdaptiveWorkspaceController()
    val registry = remember { HardwareKeyboardCommandRegistry() }
    var paletteOpen by rememberSaveable { mutableStateOf(false) }
    var copyFeedback by remember { mutableStateOf<CopyFeedback?>(null) }
    val context = LocalContext.current
    // RN copyThreadReference plays a light impact after a successful copy (lib/copyThreadReference.ts:19-24). The
    // app provides no LocalGoatHaptics yet, so without one the root uses the system-backed engine.
    val providedHaptics = LocalGoatHaptics.current
    val systemHaptics = rememberGoatHaptics()
    val haptics = if (providedHaptics === NoOpGoatHapticEngine) systemHaptics else providedHaptics
    // RN onCommand "copyThreadReference" (HardwareKeyboardCommandProvider.tsx:98-110, 175-199): the open thread's
    // pull request link when it has one, else the thread as a chip with its context fragment. The palette's
    // "Copy PR link or thread" runs the same callback. Read workspace on demand so root never recomposes on ticks.
    val copyThreadReference: (GoatThreadRef) -> Unit = remember(coreClient, context, haptics) {
        { ref ->
            val summary = coreClient.workspace.value.threads.firstOrNull {
                it.id == ref.threadId && it.environmentId == ref.environmentId
            }
            val target = resolveThreadCopyTarget(ref, summary?.title ?: "Thread", summary?.pullRequestUrl)
            val copied = writeThreadCopyTarget(context, target)
            if (copied) haptics.lightTap()
            copyFeedback = CopyFeedback(copied, target is ThreadCopyTarget.PullRequestLink, target.value, System.nanoTime())
        }
    }
    HardwareKeyboardCommandHost(
        navigator = navigator,
        registry = registry,
        onNewTask = onStartNewTask,
        onOpenPalette = { paletteOpen = true },
        onCopyThreadReference = copyThreadReference,
        modifier = modifier,
    ) {
        // RN registers the sidebar toggle while the list is not pinned (AdaptiveWorkspaceLayout.tsx:419-423).
        val pinned = isListPinned(projectSplitStack(navigator.stack).detail)
        HardwareKeyboardCommandEffect(if (pinned) emptyList() else listOf(HardwareKeyboardCommand.ToggleSidebar)) {
            controller.toggleSidebar()
            true
        }
        AdaptiveWorkspaceLayout(
            navigator = navigator,
            controller = controller,
            inboxBadgeCount = inboxBadgeCount,
            hubConnected = hubConnected,
            onStartNewTask = onStartNewTask,
            sidebar = sidebar,
            homeContent = homeContent,
            compactContent = compactContent,
        )
        CopyFeedbackToast(copyFeedback) { copyFeedback = null }
    }
    if (paletteOpen) {
        CommandPalette(
            navigator = navigator,
            coreClient = coreClient,
            onNewTask = onStartNewTask,
            onCopyThreadReference = copyThreadReference,
            onClose = { paletteOpen = false },
        )
    }
    val store = remember(context) { SharedPreferencesRecentThreadShortcutStore(context.applicationContext) }
    val publisher = remember(context) { ShortcutManagerCompatPublisher(context.applicationContext) }
    val shortcutSync = remember(store, publisher) {
        RecentThreadShortcutSync(store = store, publisher = publisher)
    }
    LaunchedEffect(coreClient, navigator, shortcutSync) {
        val navFlow = snapshotFlow {
            AdaptiveShortcutNavProjection(
                topRoute = navigator.topRoute,
                includeNewTask = navigator.canOpen(GoatRouteName.NewTaskProject),
                includeThreads = navigator.canOpen(GoatRouteName.Thread),
            )
        }
        adaptiveLauncherShortcutSyncFlow(navFlow, coreClient.workspace).collect { state ->
            shortcutSync.sync(state)
        }
    }
    LauncherShortcutIntents(navigator)
}

/**
 * RN useShortcutNavigation (features/shortcuts/useAppShortcuts.ts:34-56): the launch intent's shortcut first,
 * then every new intent. A handled href is removed from the intent so a recreated activity does not open it again.
 */
@Composable
private fun LauncherShortcutIntents(navigator: GoatNavigator) {
    val activity = LocalContext.current.findComponentActivity() ?: return
    DisposableEffect(activity, navigator) {
        fun handle(intent: Intent?) {
            val href = launcherShortcutHref(intent) ?: return
            intent?.removeExtra(EXTRA_SHORTCUT_HREF)
            navigator.openLauncherShortcut(href)
        }
        handle(activity.intent)
        val listener = Consumer<Intent> { handle(it) }
        activity.addOnNewIntentListener(listener)
        onDispose { activity.removeOnNewIntentListener(listener) }
    }
}

private tailrec fun Context.findComponentActivity(): ComponentActivity? = when (this) {
    is ComponentActivity -> this
    is Activity -> null
    is ContextWrapper -> baseContext.findComponentActivity()
    else -> null
}
