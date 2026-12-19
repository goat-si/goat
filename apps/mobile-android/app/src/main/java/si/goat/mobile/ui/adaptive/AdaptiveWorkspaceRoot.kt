package si.goat.mobile.ui.adaptive

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import androidx.activity.ComponentActivity
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.core.util.Consumer
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.core.CoreConnectionState
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.ui.adaptive.keyboard.HardwareKeyboardCommand
import si.goat.mobile.ui.adaptive.keyboard.HardwareKeyboardCommandEffect
import si.goat.mobile.ui.adaptive.keyboard.HardwareKeyboardCommandHost
import si.goat.mobile.ui.adaptive.keyboard.HardwareKeyboardCommandRegistry
import si.goat.mobile.ui.adaptive.palette.CommandPalette
import si.goat.mobile.ui.adaptive.shortcuts.EXTRA_SHORTCUT_HREF
import si.goat.mobile.ui.adaptive.shortcuts.LauncherShortcutsEffect
import si.goat.mobile.ui.adaptive.shortcuts.SharedPreferencesRecentThreadShortcutStore
import si.goat.mobile.ui.adaptive.shortcuts.ShortcutManagerCompatPublisher
import si.goat.mobile.ui.adaptive.shortcuts.launcherShortcutHref
import si.goat.mobile.ui.adaptive.shortcuts.openLauncherShortcut
import si.goat.mobile.ui.workspace.WorkspaceTab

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
    val snapshot by coreClient.workspace.collectAsStateWithLifecycle()
    val controller = rememberAdaptiveWorkspaceController()
    val registry = remember { HardwareKeyboardCommandRegistry() }
    var paletteOpen by rememberSaveable { mutableStateOf(false) }
    HardwareKeyboardCommandHost(
        navigator = navigator,
        registry = registry,
        onNewTask = onStartNewTask,
        onOpenPalette = { paletteOpen = true },
        // RN copies a composer-context thread chip here (threadReference.ts); that format is not native yet.
        onCopyThreadReference = null,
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
            hubConnected = snapshot.hosts.isNotEmpty(),
            onStartNewTask = onStartNewTask,
            sidebar = sidebar,
            homeContent = homeContent,
            compactContent = compactContent,
        )
    }
    if (paletteOpen) {
        CommandPalette(navigator = navigator, coreClient = coreClient, onNewTask = onStartNewTask, onClose = { paletteOpen = false })
    }
    val context = LocalContext.current
    val store = remember(context) { SharedPreferencesRecentThreadShortcutStore(context.applicationContext) }
    val publisher = remember(context) { ShortcutManagerCompatPublisher(context.applicationContext) }
    LauncherShortcutsEffect(
        navigator = navigator,
        threads = snapshot.threads,
        // Not ready while no machine catalog is bound (RN knownEnvironmentsAtom waits for catalog.isReady).
        knownEnvironmentIds = if (snapshot.connectionState is CoreConnectionState.Unbound) null else snapshot.hosts.mapTo(HashSet()) { it.id },
        store = store,
        publisher = publisher,
    )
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
