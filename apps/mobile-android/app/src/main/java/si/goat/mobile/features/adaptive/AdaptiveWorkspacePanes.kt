package si.goat.mobile.features.adaptive

import kotlin.math.max

/** What the adaptive workspace knows about the window and the workspace state (all sizes in dp). */
data class AdaptiveWorkspaceInput(
    val width: Float,
    val height: Float,
    val safeLeft: Float,
    val safeRight: Float,
    val safeTop: Float,
    val safeBottom: Float,
    /** The window's fold in window dp, or null. */
    val fold: WindowFold?,
    /** Inbox, Library or Settings: a single page beside the rail, no list (AdaptiveWorkspaceLayout.tsx:181-183). */
    val workspacePage: Boolean,
    /** Home or the Settings list with no detail open: the list cannot be hidden (lib/layout.ts isPrimarySidebarPinned). */
    val listPinned: Boolean,
    /** The user's sidebar toggle (Ctrl+backslash). */
    val sidebarPreferredVisible: Boolean,
    /** The thread composer has focus. */
    val composerEditing: Boolean,
    val softKeyboardVisible: Boolean,
)

/** Where every column goes. */
data class AdaptiveWorkspacePanes(
    val usesSplitView: Boolean,
    val compactRail: Boolean,
    /** The rail drawn beside the content; 0 when the rail is hidden. */
    val railWidth: Float,
    val sidebarVisible: Boolean,
    val listPaneWidth: Float,
    val listPaneGap: Float,
    /** Left edge and width of the detail (or workspace page) column. */
    val contentStart: Float,
    val contentWidth: Float,
    val composerKeyboardActive: Boolean,
    val posture: FoldPosture,
    /** Padding that keeps the workspace in one half of a tabletop fold, or null. */
    val foldBand: FoldWorkspaceBand?,
    /** A separating vertical fold, for overlays that must keep to one side of it. */
    val separatingVerticalFold: FoldRect?,
)

/**
 * RN useAdaptiveWorkspaceCore and ColumnsAdaptiveWorkspaceLayout (features/layout/AdaptiveWorkspaceLayout.tsx:
 * 259-330, 700-790) on Android: the split, the rail, the list with its keyboard rule, the hinge and the fold band.
 */
fun deriveAdaptiveWorkspacePanes(input: AdaptiveWorkspaceInput): AdaptiveWorkspacePanes {
    val width = max(0f, input.width)
    val horizontalSafeArea = max(0f, input.safeLeft) + max(0f, input.safeRight)
    val usableWidth = max(0f, width - horizontalSafeArea)
    val compactRail = usableWidth < ANDROID_LARGE_TABLET_MIN_WIDTH
    val androidRail = androidRailWidth(usableWidth)
    val baseLayout = deriveAndroidLayout(width, input.height, horizontalSafeArea, androidRail)
    val fold = normalizeFold(input.fold, width, input.height)
    val separating = separatingFold(fold)
    val verticalFold = separating?.takeIf { it.axis == FoldAxis.VERTICAL }?.bounds
    val horizontalFold = separating?.takeIf { it.axis == FoldAxis.HORIZONTAL }?.bounds

    // AdaptiveWorkspaceLayout.tsx:303-313: below 840dp an editing composer with the soft keyboard up hides the list.
    val composerKeyboardActive = baseLayout.usesSplitView && compactRail && input.composerEditing && input.softKeyboardVisible
    val showPrimarySidebar = !input.workspacePage &&
        (input.listPinned || (input.sidebarPreferredVisible && !composerKeyboardActive))
    // resolveWorkspaceChrome draws the Android rail exactly while the window is split (workspace-tabs-state.ts).
    val railWidth = if (baseLayout.usesSplitView && (showPrimarySidebar || input.workspacePage)) androidRail else 0f
    val layout = alignListPaneToHinge(
        layout = baseLayout,
        hinge = verticalFold?.let { VerticalHinge(it.x, it.width) },
        viewportWidth = width,
        leadingWidth = railWidth,
        leftInset = input.safeLeft,
        rightInset = input.safeRight,
        minSidebarWidth = if (compactRail) ANDROID_FOLDABLE_SIDEBAR_MIN_WIDTH else SPLIT_SIDEBAR_MIN_WIDTH,
    )
    if (!layout.usesSplitView) {
        return AdaptiveWorkspacePanes(
            usesSplitView = false,
            compactRail = compactRail,
            railWidth = 0f,
            sidebarVisible = false,
            listPaneWidth = 0f,
            listPaneGap = 0f,
            contentStart = 0f,
            contentWidth = width,
            composerKeyboardActive = false,
            posture = foldPosture(fold),
            foldBand = deriveFoldWorkspaceBand(horizontalFold, input.height, input.safeTop, input.safeBottom),
            separatingVerticalFold = verticalFold,
        )
    }
    val sidebarVisible = showPrimarySidebar
    val listPaneWidth = layout.listPaneWidth ?: 0f
    val contentStart = railWidth + if (sidebarVisible) listPaneWidth + layout.listPaneGap else 0f
    // With the list hidden on a book fold the detail keeps to one side of the hinge (AdaptiveWorkspaceLayout.tsx:813-819).
    val placement = deriveHingeSafeContentPlacement(contentStart, width, verticalFold)
    return AdaptiveWorkspacePanes(
        usesSplitView = true,
        compactRail = compactRail,
        railWidth = railWidth,
        sidebarVisible = sidebarVisible,
        listPaneWidth = listPaneWidth,
        listPaneGap = layout.listPaneGap,
        contentStart = if (placement?.anchorEnd == true) width - placement.width else contentStart,
        contentWidth = placement?.width ?: max(0f, width - contentStart),
        composerKeyboardActive = composerKeyboardActive,
        posture = foldPosture(fold),
        foldBand = deriveFoldWorkspaceBand(horizontalFold, input.height, input.safeTop, input.safeBottom),
        separatingVerticalFold = verticalFold,
    )
}
