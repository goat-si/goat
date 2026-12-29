package si.goat.mobile.features.adaptive

import kotlin.math.floor
import kotlin.math.max
import kotlin.math.min

/*
 * Pure window math of the Android adaptive workspace, in dp. Ported from RN lib/layout.ts and
 * lib/adaptive-viewport.ts (Android path: no native layout metrics, nativeWorkspace false).
 */

/** Expanded-screen breakpoints in dp (1:1 parity with iPad 280pt sidebar legibility on Galaxy Fold 673–768dp). */
const val ANDROID_SPLIT_LAYOUT_MIN_WIDTH = 600f
const val ANDROID_SPLIT_LAYOUT_MIN_HEIGHT = 480f
const val ANDROID_LARGE_TABLET_MIN_WIDTH = 840f
const val ANDROID_COMPACT_WORKSPACE_RAIL_WIDTH = 52f
const val ANDROID_FOLDABLE_SIDEBAR_MIN_WIDTH = 228f
const val ANDROID_FOLDABLE_SIDEBAR_MAX_WIDTH = 296f
const val SPLIT_DETAIL_MIN_WIDTH = 320f
const val SPLIT_SIDEBAR_MIN_WIDTH = 280f
private const val SPLIT_SIDEBAR_DEFAULT_MAX_WIDTH = 380f

/** AndroidWorkspaceNavigation.android.tsx:36 and the native rail (GoatWorkspaceNavigationModule.kt RAIL_WIDTH). */
const val ANDROID_WORKSPACE_RAIL_WIDTH = 72f

/** GoatWorkspaceNavigationModule.kt companion: the rail widens over the list to these widths. */
private const val COMPACT_EXPANDED_RAIL_WIDTH = 224f
private const val EXPANDED_RAIL_WIDTH = 240f

/** lib/adaptive-viewport.ts:58-62: touch clearance off a fold and the smallest half that holds the workspace. */
const val FOLD_TOUCH_CLEARANCE = 8f
const val FOLD_MIN_SEGMENT_HEIGHT = 240f

/** lib/layout.ts:34 and lib/adaptive-viewport.ts CHAT_COLUMN_MAX_WIDTH: the chat column on every window. */
const val CHAT_COLUMN_MAX_WIDTH = 760f

/** The split of a workspace window (RN Layout, Android fields). */
data class SplitLayout(
    val usesSplitView: Boolean,
    val listPaneWidth: Float?,
    val listPaneGap: Float = 0f,
)

private fun clamp(value: Float, low: Float, high: Float): Float = min(max(value, low), high)

/** JS Math.round: halves round up. */
private fun jsRound(value: Float): Float = floor(value + 0.5f)

/** The rail beside the split: 52dp below 840dp of usable width, else 72dp (AdaptiveWorkspaceLayout.tsx:272-273). */
fun androidRailWidth(usableWidth: Float): Float =
    if (usableWidth < ANDROID_LARGE_TABLET_MIN_WIDTH) ANDROID_COMPACT_WORKSPACE_RAIL_WIDTH else ANDROID_WORKSPACE_RAIL_WIDTH

/** The width the rail widens to while its menu is open (GoatWorkspaceNavigationModule.kt:657-663). */
fun androidExpandedRailWidth(compactRail: Boolean): Float =
    if (compactRail) COMPACT_EXPANDED_RAIL_WIDTH else EXPANDED_RAIL_WIDTH

/**
 * Expanded Android split layout: splits from 600dp of usable width and 480dp of height when the width after
 * the rail holds a readable sidebar (>= 228dp) and detail (>= 320dp). Below 840dp (unfolded foldables such as
 * Galaxy Fold at 673–768dp) the sidebar takes 40% of usable width clamped to 228–296dp (matching iPad's 280pt
 * sidebar at 700dp while keeping detail >= 320dp); from 840dp it takes 34% clamped to 280–380dp.
 */
fun deriveAndroidLayout(width: Float, height: Float, horizontalSafeArea: Float, leadingWidth: Float): SplitLayout {
    val usableWidth = max(0f, width - max(0f, horizontalSafeArea))
    val wideEnough = usableWidth >= ANDROID_SPLIT_LAYOUT_MIN_WIDTH &&
        height >= ANDROID_SPLIT_LAYOUT_MIN_HEIGHT &&
        usableWidth - leadingWidth >= ANDROID_FOLDABLE_SIDEBAR_MIN_WIDTH + SPLIT_DETAIL_MIN_WIDTH
    if (!wideEnough) return SplitLayout(usesSplitView = false, listPaneWidth = null)
    val compactFoldable = usableWidth < ANDROID_LARGE_TABLET_MIN_WIDTH
    val minSidebar = if (compactFoldable) ANDROID_FOLDABLE_SIDEBAR_MIN_WIDTH else SPLIT_SIDEBAR_MIN_WIDTH
    val maxSidebar = max(
        minSidebar,
        min(
            if (compactFoldable) ANDROID_FOLDABLE_SIDEBAR_MAX_WIDTH else SPLIT_SIDEBAR_DEFAULT_MAX_WIDTH,
            usableWidth - leadingWidth - SPLIT_DETAIL_MIN_WIDTH,
        ),
    )
    val ratio = if (compactFoldable) 0.4f else 0.34f
    return SplitLayout(usesSplitView = true, listPaneWidth = clamp(jsRound(usableWidth * ratio), minSidebar, maxSidebar))
}

/** A vertical hinge in window dp (lib/layout.ts VerticalHinge). */
data class VerticalHinge(val x: Float, val width: Float)

/**
 * RN alignListPaneToHinge (lib/layout.ts:214-239): moves the list/detail edge onto a book-posture hinge so
 * neither pane straddles the crease, when both sides stay wide enough.
 */
fun alignListPaneToHinge(
    layout: SplitLayout,
    hinge: VerticalHinge?,
    viewportWidth: Float,
    leadingWidth: Float,
    leftInset: Float,
    rightInset: Float,
    minSidebarWidth: Float,
): SplitLayout {
    if (hinge == null || !layout.usesSplitView) return layout
    val listPaneWidth = hinge.x - leadingWidth
    val usableListWidth = hinge.x - max(leadingWidth, max(0f, leftInset))
    val usableDetailWidth = viewportWidth - max(0f, rightInset) - hinge.x - hinge.width
    if (listPaneWidth < minSidebarWidth || usableListWidth < minSidebarWidth || usableDetailWidth < SPLIT_DETAIL_MIN_WIDTH) {
        return layout
    }
    return layout.copy(listPaneWidth = listPaneWidth, listPaneGap = hinge.width)
}

/** A rectangle in window dp. */
data class FoldRect(val x: Float, val y: Float, val width: Float, val height: Float)

enum class FoldAxis { VERTICAL, HORIZONTAL }

enum class FoldPosture { FLAT, BOOK, TABLETOP, DUAL_SCREEN }

/** A display feature in window dp (RN WindowFoldFeature, from a Jetpack WindowManager FoldingFeature). */
data class WindowFold(
    val bounds: FoldRect,
    val axis: FoldAxis,
    val halfOpened: Boolean,
    val isSeparating: Boolean,
    val occluding: Boolean,
)

/**
 * RN normalizeFoldFeature (lib/adaptive-viewport.ts:118-152): clips the bounds to the window and drops a
 * feature with no length along its axis. A zero-thickness crease is kept.
 */
fun normalizeFold(fold: WindowFold?, windowWidth: Float, windowHeight: Float): WindowFold? {
    if (fold == null) return null
    val b = fold.bounds
    if (b.width < 0f || b.height < 0f) return null
    val left = max(0f, b.x)
    val top = max(0f, b.y)
    val right = min(windowWidth, b.x + b.width)
    val bottom = min(windowHeight, b.y + b.height)
    if (right < left || bottom < top) return null
    val clipped = FoldRect(left, top, right - left, bottom - top)
    if (if (fold.axis == FoldAxis.VERTICAL) clipped.height <= 0f else clipped.width <= 0f) return null
    return fold.copy(bounds = clipped)
}

/** RN foldPosture (lib/adaptive-viewport.ts:185-192). */
fun foldPosture(fold: WindowFold?): FoldPosture = when {
    fold == null -> FoldPosture.FLAT
    fold.occluding -> FoldPosture.DUAL_SCREEN
    fold.isSeparating || fold.halfOpened -> if (fold.axis == FoldAxis.VERTICAL) FoldPosture.BOOK else FoldPosture.TABLETOP
    else -> FoldPosture.FLAT
}

/** The fold that separates the window, or null (RN hingeBounds with separating, adaptive-viewport.ts:254-262). */
fun separatingFold(fold: WindowFold?): WindowFold? =
    fold?.takeIf { foldPosture(it) != FoldPosture.FLAT && (it.isSeparating || it.halfOpened || it.occluding) }

/** A horizontal span [start, end). */
data class Span(val start: Float, val end: Float)

/** RN avoidVerticalFold (lib/adaptive-viewport.ts:280-297): a span crossing the fold moves to one side. */
fun avoidVerticalFold(span: Span, hinge: FoldRect?, minWidth: Float): Span {
    if (hinge == null || span.end <= span.start) return span
    val hingeEnd = hinge.x + hinge.width
    val crosses = span.start < max(hingeEnd, hinge.x + 0.001f) && span.end > hinge.x
    if (!crosses) return span
    val leading = Span(span.start, min(span.end, hinge.x))
    val trailing = Span(max(span.start, hingeEnd), span.end)
    val trailingWidth = trailing.end - trailing.start
    if (trailingWidth >= minWidth) return trailing
    return if (leading.end - leading.start > trailingWidth) leading else trailing
}

/** A vertical band [top, bottom). */
data class Band(val top: Float, val bottom: Float)

/** RN avoidHorizontalFold (lib/adaptive-viewport.ts:300-312): the upper half when it is tall enough. */
fun avoidHorizontalFold(band: Band, hinge: FoldRect?): Band {
    if (hinge == null || band.bottom <= band.top) return band
    val hingeEnd = hinge.y + hinge.height
    if (!(band.top < max(hingeEnd, hinge.y + 0.001f) && band.bottom > hinge.y)) return band
    val upper = Band(band.top, min(band.bottom, hinge.y))
    val lower = Band(max(band.top, hingeEnd), band.bottom)
    if (upper.bottom - upper.top >= FOLD_MIN_SEGMENT_HEIGHT) return upper
    return if (lower.bottom - lower.top > upper.bottom - upper.top) lower else upper
}

/** RN FoldWorkspaceBand (lib/adaptive-viewport.ts:598-605). */
data class FoldWorkspaceBand(
    val paddingTop: Float,
    val paddingBottom: Float,
    val safeTop: Float,
    val safeBottom: Float,
)

/**
 * RN deriveFoldWorkspaceBand (lib/adaptive-viewport.ts:614-628): a separating horizontal fold keeps the whole
 * workspace in one half, 8dp clear of the crease. [hinge] is that fold's bounds, or null.
 */
fun deriveFoldWorkspaceBand(hinge: FoldRect?, height: Float, safeTop: Float, safeBottom: Float): FoldWorkspaceBand? {
    if (hinge == null) return null
    val band = avoidHorizontalFold(Band(0f, height), hinge)
    val hingeEnd = hinge.y + hinge.height
    val paddingTop = band.top + if (band.top >= hingeEnd - 0.5f && band.top > 0f) FOLD_TOUCH_CLEARANCE else 0f
    val below = height - band.bottom
    val paddingBottom = below + if (below > 0f && band.bottom <= hinge.y + 0.5f) FOLD_TOUCH_CLEARANCE else 0f
    return FoldWorkspaceBand(
        paddingTop = paddingTop,
        paddingBottom = paddingBottom,
        safeTop = max(0f, safeTop - paddingTop),
        safeBottom = max(0f, safeBottom - paddingBottom),
    )
}

/** RN deriveHingeSafeContentPlacement result (lib/adaptive-viewport.ts:582-593). */
data class HingeSafePlacement(val width: Float, val anchorEnd: Boolean)

/** Keeps the detail slot on one side of a separating vertical fold; null when nothing moves. */
fun deriveHingeSafeContentPlacement(contentStart: Float, contentEnd: Float, hinge: FoldRect?): HingeSafePlacement? {
    val span = Span(contentStart, contentEnd)
    val safe = avoidVerticalFold(span, hinge, SPLIT_DETAIL_MIN_WIDTH)
    if (safe == span) return null
    return HingeSafePlacement(width = max(0f, safe.end - safe.start), anchorEnd = safe.start > span.start)
}

/** A horizontal span for a window-wide overlay card (RN deriveOverlaySpan, adaptive-viewport.ts:530-540). */
data class OverlaySpan(val left: Float, val width: Float)

fun deriveOverlaySpan(windowWidth: Float, separatingVerticalHinge: FoldRect?): OverlaySpan {
    val span = avoidVerticalFold(Span(0f, max(0f, windowWidth)), separatingVerticalHinge, SPLIT_DETAIL_MIN_WIDTH)
    return OverlaySpan(span.start, span.end - span.start)
}

/** RN RailVerticalLayout (GoatWorkspaceNavigationModule.kt:700-735). */
data class RailVerticalLayout(val topGap: Float, val bottomSpacer: Float, val contentHeight: Float, val scrolls: Boolean)

/** Pins Settings at the bottom of a tall rail and scrolls the destinations on a short one. */
fun computeRailVerticalLayout(
    availableHeight: Float,
    compactRail: Boolean,
    hasNewThread: Boolean,
    primaryTabCount: Int,
    hasSettings: Boolean,
): RailVerticalLayout {
    val bounded = max(0f, availableHeight)
    val fab = if (!hasNewThread) 0f else if (compactRail) 46f else 58f
    val topGap = when {
        bounded < 320f -> 8f
        compactRail -> 16f
        else -> 20f
    }
    val itemHeight = if (compactRail) 48f else 52f
    val items = max(0, primaryTabCount) + if (hasSettings) 1 else 0
    val content = fab + topGap + itemHeight * items
    return RailVerticalLayout(topGap, max(0f, bounded - content), content, content > bounded)
}

/** RN deriveChatColumn (lib/adaptive-viewport.ts:333-337): the chat column is 760dp wide at most, centered. */
data class ChatColumn(val width: Float, val sideMargin: Float)

fun deriveChatColumn(paneWidth: Float): ChatColumn {
    val pane = max(0f, paneWidth)
    val width = min(pane, CHAT_COLUMN_MAX_WIDTH)
    return ChatColumn(width, (pane - width) / 2f)
}

/** The rail's Inbox badge text: the count, or "99+" past 99 (GoatWorkspaceNavigationModule.kt:536). */
fun inboxBadgeText(count: Int): String = if (count > 99) "99+" else count.toString()
