package si.goat.mobile.features.adaptive

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.navigation.WorkspaceTab

/**
 * What screens inside the workspace reach of the adaptive layout (RN AdaptiveWorkspaceContext): whether the window
 * is split, the composer's editing state for the keyboard rule, and the sidebar toggle.
 */
class AdaptiveWorkspaceController {
    /** True while the window shows the rail, the list and the detail (RN layout.usesSplitView). */
    var usesSplitView by mutableStateOf(false)
        internal set

    /** The thread composer has focus (RN setComposerEditing); set by Modifier.adaptiveComposerInput on the composer field. */
    var composerEditing by mutableStateOf(false)

    /** The user's choice from the sidebar toggle (Ctrl+backslash); the list may still be pinned open. */
    var sidebarPreferredVisible by mutableStateOf(true)
        private set

    /** Live foldable posture derived from Jetpack WindowManager (`U-P0-8` / `U-P2-3`). */
    var foldPosture by mutableStateOf(FoldPosture.FLAT)
        internal set

    /** Active normalized window fold feature in window dp, or null when flat/non-foldable. */
    var activeFold by mutableStateOf<WindowFold?>(null)
        internal set

    /** Active horizontal tabletop band, or null when not in separating horizontal fold. */
    var activeFoldBand by mutableStateOf<FoldWorkspaceBand?>(null)
        internal set

    /** Active separating vertical hinge bounds in window dp, or null when none. */
    var separatingVerticalFold by mutableStateOf<FoldRect?>(null)
        internal set

    val isTabletopPosture: Boolean
        get() = foldPosture == FoldPosture.TABLETOP

    val isBookPosture: Boolean
        get() = foldPosture == FoldPosture.BOOK || foldPosture == FoldPosture.DUAL_SCREEN

    /** Cross-pane drag-and-drop handoff channel for the active detail pane composer (PAR-15). */
    val dragDropHandoff: AdaptiveDragDropHandoffChannel = AdaptiveDragDropHandoffChannel()

    // Read only by the toggle actions, so plain fields the layout updates after each composition.
    internal var listPinned = true
    internal var composerKeyboardActive = false
    internal var dismissKeyboard: () -> Unit = {}

    /** RN togglePrimarySidebar (AdaptiveWorkspaceLayout.tsx:400-412): a pinned list stays; an active keyboard closes first. */
    fun toggleSidebar() {
        if (listPinned) return
        if (composerKeyboardActive) {
            dismissKeyboard()
            if (sidebarPreferredVisible) return
        }
        sidebarPreferredVisible = !sidebarPreferredVisible
    }

    /** RN revealPrimarySidebar (AdaptiveWorkspaceLayout.tsx:413-418): after a rail selection the list shows again. */
    fun revealSidebar() {
        if (composerKeyboardActive) dismissKeyboard()
        sidebarPreferredVisible = true
    }
}

/** The adaptive workspace of the running shell, or null outside it. */
val LocalAdaptiveWorkspace = staticCompositionLocalOf<AdaptiveWorkspaceController?> { null }

/**
 * The workspace on every window size (RN AdaptiveWorkspaceLayout.tsx with createWorkspaceStackNavigator.android.tsx).
 * A compact window (under 600dp of usable width, under 480dp of height, or without room for a 204dp list and a
 * 320dp detail) draws [compactContent], the phone shell. Otherwise it draws the split: rail, list and detail
 * column, with the navigator's card routes in the detail column and its sheets and modals over the whole window.
 * The navigator state is shared, so the open route survives folding, unfolding and rotation.
 *
 * @param inboxBadgeCount the pending count the rail shows on Inbox.
 * @param hubConnected whether a hub is paired; without one New thread is disabled and the empty detail offers pairing.
 * @param onStartNewTask RN startNewTask; null hides every New thread control of the split.
 * @param sidebar the list beside the rail: the bot list on Bots, the thread list on Threads.
 * @param homeContent the detail column at Home for Bots, and the whole page for Inbox and Library.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun AdaptiveWorkspaceLayout(
    navigator: GoatNavigator,
    controller: AdaptiveWorkspaceController,
    inboxBadgeCount: Int,
    hubConnected: Boolean,
    onStartNewTask: (() -> Unit)?,
    sidebar: @Composable (WorkspaceTab) -> Unit,
    homeContent: @Composable (WorkspaceTab) -> Unit,
    compactContent: @Composable () -> Unit,
    modifier: Modifier = Modifier,
) {
    val fold by rememberWindowFold()
    val density = LocalDensity.current
    val direction = LocalLayoutDirection.current
    val insets = WindowInsets.safeDrawing
    val imeVisible = WindowInsets.isImeVisible
    BoxWithConstraints(modifier.fillMaxSize()) {
        val stack = navigator.stack
        val projection = projectSplitStack(stack)
        val workspacePage = isWorkspacePage(navigator)
        val listPinned = isListPinned(projection.detail)
        val panes = with(density) {
            deriveAdaptiveWorkspacePanes(
                AdaptiveWorkspaceInput(
                    width = maxWidth.value,
                    height = maxHeight.value,
                    safeLeft = insets.getLeft(this, direction).toDp().value,
                    safeRight = insets.getRight(this, direction).toDp().value,
                    safeTop = insets.getTop(this).toDp().value,
                    safeBottom = insets.getBottom(this).toDp().value,
                    fold = fold,
                    workspacePage = workspacePage,
                    listPinned = listPinned,
                    sidebarPreferredVisible = controller.sidebarPreferredVisible,
                    composerEditing = controller.composerEditing,
                    softKeyboardVisible = imeVisible,
                ),
            )
        }
        val normalizedFold = normalizeFold(fold, maxWidth.value, maxHeight.value)
        SideEffect {
            controller.usesSplitView = panes.usesSplitView
            controller.foldPosture = panes.posture
            controller.activeFold = normalizedFold
            controller.activeFoldBand = panes.foldBand
            controller.separatingVerticalFold = panes.separatingVerticalFold
            controller.listPinned = listPinned
            controller.composerKeyboardActive = panes.composerKeyboardActive
            controller.dismissKeyboard = navigator.effects.dismissKeyboard
        }
        CompositionLocalProvider(
            LocalAdaptiveWorkspace provides controller,
            LocalWindowFoldPosture provides panes.posture,
        ) {
            if (!panes.usesSplitView) {
                // Tabletop and book/dual-screen folds keep the compact shell clear of the hinge
                // over the navSurface background so the opposite half remains cleanly painted.
                Box(
                    Modifier
                        .fillMaxSize()
                        .background(GoatTheme.colors.navSurface)
                        .foldPostureAware(panes, maxWidth.value),
                ) {
                    compactContent()
                }
            } else {
                AdaptiveSplitHost(
                    navigator = navigator,
                    controller = controller,
                    panes = panes,
                    projection = projection,
                    inboxBadgeCount = inboxBadgeCount,
                    hubConnected = hubConnected,
                    onStartNewTask = onStartNewTask,
                    sidebar = sidebar,
                    homeContent = homeContent,
                )
            }
        }
    }
}

/** Remembers one controller per workspace. */
@Composable
fun rememberAdaptiveWorkspaceController(): AdaptiveWorkspaceController = remember { AdaptiveWorkspaceController() }
