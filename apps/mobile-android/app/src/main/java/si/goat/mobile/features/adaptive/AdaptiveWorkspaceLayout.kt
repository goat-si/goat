package si.goat.mobile.features.adaptive

import androidx.compose.ui.layout.layout
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.ui.Alignment
import androidx.compose.ui.unit.dp
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.Saver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.navigation.WorkspaceTab

/**
 * Synchronous per-composition snapshot of split layout and detail-root identity so headers
 * read live values on frame 0 (no SideEffect flash) and cards in `OverlayLayer` stay Back-scoped.
 */
data class AdaptiveDetailState(
    val usesSplitView: Boolean,
    val sidebarVisible: Boolean,
    val listPaneWidth: Float,
    val canToggleSidebar: Boolean,
    val detailRootEntryKey: Long?,
)

val LocalAdaptiveDetailState = compositionLocalOf<AdaptiveDetailState?> { null }

/**
 * What screens inside the workspace reach of the adaptive layout: whether the window is split,
 * the live sidebar visibility and toggle affordance, fold posture, and composer editing state.
 */
class AdaptiveWorkspaceController(initialSidebarPreferredVisible: Boolean = true) {
    /** True while the window shows the split shell (rail, list and detail). */
    var usesSplitView by mutableStateOf(false)
        internal set

    /** True while the sidebar list pane is currently shown beside the detail column. */
    var sidebarVisible by mutableStateOf(false)
        internal set

    /** Effective list pane width in dp while in split view (0 when compact). */
    var listPaneWidth by mutableFloatStateOf(0f)
        internal set

    /** True when the active detail surface can toggle the sidebar/fullscreen state. */
    var canToggleSidebar by mutableStateOf(false)
        internal set

    /** True when the active detail entry is the root detail page beside a toggleable sidebar. */
    var isDetailRoot by mutableStateOf(false)
        internal set

    /** True when a detail root header should render the fullscreen / sidebar toggle instead of Back. */
    val showsSidebarToggleAtDetailRoot: Boolean
        get() = usesSplitView && canToggleSidebar && isDetailRoot

    /** True while a thread composer text field has focus (never auto-collapses the sidebar). */
    var composerEditing by mutableStateOf(false)

    private val composerFocusTokens = LinkedHashSet<Any>()

    internal fun setComposerFocus(token: Any, focused: Boolean) {
        if (focused) {
            composerFocusTokens.add(token)
        } else {
            composerFocusTokens.remove(token)
        }
        composerEditing = composerFocusTokens.isNotEmpty()
    }

    /** The user's explicit sidebar/fullscreen preference; preserved across keyboard and config changes. */
    var sidebarPreferredVisible by mutableStateOf(initialSidebarPreferredVisible)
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

    // Updated after each layout pass so hardware shortcuts and header buttons read current pin state.
    internal var listPinned = true

    /** Toggles user-controlled sidebar / fullscreen state immediately unless the list is pinned at Home. */
    fun toggleSidebar() {
        if (listPinned) return
        sidebarPreferredVisible = !sidebarPreferredVisible
    }

    /** Reveals the sidebar after a rail destination selection. */
    fun revealSidebar() {
        sidebarPreferredVisible = true
    }

    companion object {
        val Saver: Saver<AdaptiveWorkspaceController, Boolean> = Saver(
            save = { it.sidebarPreferredVisible },
            restore = { AdaptiveWorkspaceController(initialSidebarPreferredVisible = it) },
        )
    }
}

/** The adaptive workspace of the running shell, or null outside it. */
val LocalAdaptiveWorkspace = staticCompositionLocalOf<AdaptiveWorkspaceController?> { null }

/**
 * The workspace on every window size. A compact window (under 600dp of usable width, under 480dp of height,
 * or without room for a 228dp list and a 320dp detail) draws [compactContent], the phone shell. Otherwise
 * it draws the split: rail, list and detail column, with the navigator's card routes in the detail column
 * and its sheets and modals over the whole window. The navigator state is shared, so the open route
 * survives folding, unfolding and rotation.
 *
 * @param inboxBadgeCount the pending count the rail shows on Inbox.
 * @param hubConnected whether a hub is paired; without one New thread is disabled and the empty detail offers pairing.
 * @param onStartNewTask RN startNewTask; null hides every New thread control of the split.
 * @param sidebar the list beside the rail: the bot list on Bots, the thread list on Threads.
 * @param homeContent the detail column at Home for Bots, and the whole page for Inbox and Library.
 */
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
                    softKeyboardVisible = false,
                ),
            )
        }
        val normalizedFold = normalizeFold(fold, maxWidth.value, maxHeight.value)
        val canToggleSidebar = panes.usesSplitView && !workspacePage && !listPinned
        val detailRootEntryKey = if (canToggleSidebar && projection.detail.size == 1) {
            projection.detail.single().key
        } else {
            null
        }
        val detailState = AdaptiveDetailState(
            usesSplitView = panes.usesSplitView,
            sidebarVisible = panes.sidebarVisible,
            listPaneWidth = panes.listPaneWidth,
            canToggleSidebar = canToggleSidebar,
            detailRootEntryKey = detailRootEntryKey,
        )
        SideEffect {
            controller.usesSplitView = panes.usesSplitView
            controller.sidebarVisible = panes.sidebarVisible
            controller.listPaneWidth = panes.listPaneWidth
            controller.canToggleSidebar = canToggleSidebar
            controller.isDetailRoot = detailRootEntryKey != null
            controller.foldPosture = panes.posture
            controller.activeFold = normalizedFold
            controller.activeFoldBand = panes.foldBand
            controller.separatingVerticalFold = panes.separatingVerticalFold
            controller.listPinned = listPinned
        }
        CompositionLocalProvider(
            LocalAdaptiveWorkspace provides controller,
            LocalAdaptiveDetailState provides detailState,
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

/** Remembers one controller per workspace, preserving user sidebar/fullscreen state across recreation. */
@Composable
fun rememberAdaptiveWorkspaceController(): AdaptiveWorkspaceController =
    rememberSaveable(saver = AdaptiveWorkspaceController.Saver) { AdaptiveWorkspaceController() }

/**
 * The chat column (RN ThreadDetailScreen.tsx:811 contentMaxWidth = CHAT_CONTENT_MAX_WIDTH, lib/layout.ts:34): the
 * thread feed, its cards and the composer stay 760dp wide at most and centered in a wider pane; narrower panes
 * use their full width. The thread screen applies it to its feed and composer, not to its header.
 */
fun Modifier.goatChatColumn(): Modifier =
    fillMaxWidth().wrapContentWidth(Alignment.CenterHorizontally).widthIn(max = CHAT_COLUMN_MAX_WIDTH.dp).fillMaxWidth()

/**
 * Find has the composer's place while it is open. The composer stays in the composition, so its draft, its files and a recording survive, but
 * it takes no room and is not drawn, touched or read aloud.
 */
internal fun Modifier.composerSlotHidden(hidden: Boolean): Modifier =
    if (!hidden) this else layout { measurable, constraints -> measurable.measure(constraints).let { layout(it.width, 0) {} } }
