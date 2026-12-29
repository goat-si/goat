package si.goat.mobile.ui.adaptive

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.adaptive.ChatColumn
import si.goat.mobile.features.adaptive.FoldAxis
import si.goat.mobile.features.adaptive.FoldPosture
import si.goat.mobile.features.adaptive.FoldRect
import si.goat.mobile.features.adaptive.HingeSafePlacement
import si.goat.mobile.features.adaptive.OverlaySpan
import si.goat.mobile.features.adaptive.SPLIT_SIDEBAR_MIN_WIDTH
import si.goat.mobile.features.adaptive.VerticalHinge
import si.goat.mobile.features.adaptive.WindowFold
import si.goat.mobile.features.adaptive.alignListPaneToHinge
import si.goat.mobile.features.adaptive.androidExpandedRailWidth
import si.goat.mobile.features.adaptive.androidRailWidth
import si.goat.mobile.features.adaptive.computeRailVerticalLayout
import si.goat.mobile.features.adaptive.deriveAndroidLayout
import si.goat.mobile.features.adaptive.deriveChatColumn
import si.goat.mobile.features.adaptive.deriveFoldWorkspaceBand
import si.goat.mobile.features.adaptive.deriveHingeSafeContentPlacement
import si.goat.mobile.features.adaptive.deriveOverlaySpan
import si.goat.mobile.features.adaptive.foldPosture
import si.goat.mobile.features.adaptive.inboxBadgeText
import si.goat.mobile.features.adaptive.normalizeFold

/** RN lib/layout.ts and lib/adaptive-viewport.ts, Android path (pass-1 TICKET-69, TICKET-73; pass-2 U6-01..03, U6-16). */
class AdaptiveWorkspaceMetricsTest {
    @Test
    fun splitStartsAt600By480AndNeedsRoomForListAndDetail() {
        assertTrue(deriveAndroidLayout(width = 700f, height = 800f, horizontalSafeArea = 0f, leadingWidth = 52f).usesSplitView)
        // U6-02: a wide but short window keeps the compact shell.
        assertFalse(deriveAndroidLayout(width = 700f, height = 400f, horizontalSafeArea = 0f, leadingWidth = 52f).usesSplitView)
        assertFalse(deriveAndroidLayout(width = 599f, height = 900f, horizontalSafeArea = 0f, leadingWidth = 52f).usesSplitView)
        // Side insets come off the usable width before the 600 check.
        assertFalse(deriveAndroidLayout(width = 620f, height = 900f, horizontalSafeArea = 48f, leadingWidth = 52f).usesSplitView)
        // 600 usable minus a 72 rail cannot hold 204 + 320.
        assertFalse(deriveAndroidLayout(width = 600f, height = 900f, horizontalSafeArea = 0f, leadingWidth = 80f).usesSplitView)
    }

    @Test
    fun compactFoldableSidebarIsFortyPercentClampedTo228Through296WhileKeepingMinDetail() {
        assertEquals(280f, deriveAndroidLayout(700f, 800f, 0f, 52f).listPaneWidth!!, 0f)
        assertEquals(296f, deriveAndroidLayout(749f, 832f, 0f, 52f).listPaneWidth!!, 0f)
        assertEquals(228f, deriveAndroidLayout(600f, 800f, 0f, 52f).listPaneWidth!!, 0f)
        // Fold4 inner display, 690 wide: round(276) gives readable sidebar + 362dp detail.
        assertEquals(276f, deriveAndroidLayout(690f, 829f, 0f, 52f).listPaneWidth!!, 0f)
        // Fold5/6 inner display, 673 wide: round(269) gives readable sidebar + 352dp detail.
        assertEquals(269f, deriveAndroidLayout(673f, 841f, 0f, 52f).listPaneWidth!!, 0f)
    }

    @Test
    fun largeTabletSidebarIsThirtyFourPercentClampedTo280Through380() {
        assertEquals(306f, deriveAndroidLayout(900f, 800f, 0f, 72f).listPaneWidth!!, 0f)
        assertEquals(380f, deriveAndroidLayout(1280f, 800f, 0f, 72f).listPaneWidth!!, 0f)
        assertEquals(286f, deriveAndroidLayout(840f, 800f, 0f, 72f).listPaneWidth!!, 0f)
    }

    @Test
    fun railIsFiftyTwoBelow840UsableAndSeventyTwoFrom840() {
        assertEquals(52f, androidRailWidth(usableWidth = 839f), 0f)
        assertEquals(72f, androidRailWidth(usableWidth = 840f), 0f)
        assertEquals(224f, androidExpandedRailWidth(compactRail = true), 0f)
        assertEquals(240f, androidExpandedRailWidth(compactRail = false), 0f)
    }

    @Test
    fun verticalHingeMovesTheListEdgeOntoTheHingeWhenBothSidesFit() {
        val base = deriveAndroidLayout(1200f, 840f, 0f, 72f)
        val aligned = alignListPaneToHinge(base, VerticalHinge(x = 600f, width = 0f), viewportWidth = 1200f, leadingWidth = 72f, leftInset = 0f, rightInset = 0f, minSidebarWidth = SPLIT_SIDEBAR_MIN_WIDTH)
        assertEquals(528f, aligned.listPaneWidth!!, 0f)
        assertEquals(0f, aligned.listPaneGap, 0f)
        // Duo: a 28dp hinge becomes the gap between list and detail.
        val duo = alignListPaneToHinge(base, VerticalHinge(x = 540f, width = 28f), 1108f, 72f, 0f, 0f, SPLIT_SIDEBAR_MIN_WIDTH)
        assertEquals(468f, duo.listPaneWidth!!, 0f)
        assertEquals(28f, duo.listPaneGap, 0f)
        // The detail side would be under 320: the layout stays as it was.
        val narrow = alignListPaneToHinge(base, VerticalHinge(x = 1000f, width = 0f), 1200f, 72f, 0f, 0f, SPLIT_SIDEBAR_MIN_WIDTH)
        assertEquals(base, narrow)
    }

    @Test
    fun foldPostureFollowsAxisStateAndOcclusion() {
        assertEquals(FoldPosture.FLAT, foldPosture(null))
        assertEquals(FoldPosture.BOOK, foldPosture(fold(FoldAxis.VERTICAL, halfOpened = true)))
        assertEquals(FoldPosture.TABLETOP, foldPosture(fold(FoldAxis.HORIZONTAL, halfOpened = true)))
        assertEquals(FoldPosture.DUAL_SCREEN, foldPosture(fold(FoldAxis.VERTICAL, occluding = true)))
        assertEquals(FoldPosture.FLAT, foldPosture(fold(FoldAxis.VERTICAL)))
        assertEquals(FoldPosture.BOOK, foldPosture(fold(FoldAxis.VERTICAL, separating = true)))
    }

    @Test
    fun normalizeFoldClipsToTheWindowAndDropsEmptyFeatures() {
        val clipped = normalizeFold(WindowFold(FoldRect(-10f, 0f, 30f, 900f), FoldAxis.VERTICAL, halfOpened = true, isSeparating = true, occluding = false), 800f, 900f)!!
        assertEquals(FoldRect(0f, 0f, 20f, 900f), clipped.bounds)
        assertNull(normalizeFold(WindowFold(FoldRect(100f, 0f, 0f, 0f), FoldAxis.VERTICAL, false, false, false), 800f, 900f))
        // A zero-thickness crease is kept.
        assertEquals(0f, normalizeFold(WindowFold(FoldRect(400f, 0f, 0f, 900f), FoldAxis.VERTICAL, false, true, false), 800f, 900f)!!.bounds.width, 0f)
    }

    @Test
    fun tabletopFoldKeepsTheWorkspaceInTheUpperHalfEightDpOffTheCrease() {
        val hinge = FoldRect(0f, 420f, 840f, 0f)
        val band = deriveFoldWorkspaceBand(hinge = hinge, height = 900f, safeTop = 24f, safeBottom = 16f)!!
        assertEquals(0f, band.paddingTop, 0f)
        assertEquals(488f, band.paddingBottom, 0f)
        assertEquals(24f, band.safeTop, 0f)
        assertEquals(0f, band.safeBottom, 0f)
        // An upper half under 240 moves the workspace below the fold, 8dp clear of it.
        val low = deriveFoldWorkspaceBand(hinge = FoldRect(0f, 200f, 840f, 10f), height = 900f, safeTop = 24f, safeBottom = 16f)!!
        assertEquals(218f, low.paddingTop, 0f)
        assertEquals(0f, low.paddingBottom, 0f)
        assertNull(deriveFoldWorkspaceBand(hinge = null, height = 900f, safeTop = 0f, safeBottom = 0f))
    }

    @Test
    fun detailCrossingAVerticalFoldMovesToOneSide() {
        val hinge = FoldRect(600f, 0f, 20f, 900f)
        // Trailing side holds 320 or more: the detail anchors after the hinge.
        assertEquals(HingeSafePlacement(width = 580f, anchorEnd = true), deriveHingeSafeContentPlacement(52f, 1200f, hinge))
        // Trailing side too narrow: the wider leading side.
        assertEquals(HingeSafePlacement(width = 548f, anchorEnd = false), deriveHingeSafeContentPlacement(52f, 900f, hinge))
        assertNull(deriveHingeSafeContentPlacement(620f, 1200f, hinge))
        assertNull(deriveHingeSafeContentPlacement(52f, 1200f, null))
    }

    @Test
    fun overlaySpanTakesOneSideOfASeparatingVerticalFold() {
        assertEquals(OverlaySpan(0f, 1200f), deriveOverlaySpan(1200f, null))
        assertEquals(OverlaySpan(620f, 580f), deriveOverlaySpan(1200f, FoldRect(600f, 0f, 20f, 900f)))
    }

    @Test
    fun railVerticalLayoutPinsSettingsAtTheBottomWhenTall() {
        val tall = computeRailVerticalLayout(availableHeight = 700f, compactRail = true, hasNewThread = true, primaryTabCount = 4, hasSettings = true)
        assertEquals(16f, tall.topGap, 0f)
        assertEquals(46f + 16f + 48f * 5, tall.contentHeight, 0f)
        assertEquals(700f - tall.contentHeight, tall.bottomSpacer, 0f)
        assertFalse(tall.scrolls)
        val short = computeRailVerticalLayout(availableHeight = 250f, compactRail = false, hasNewThread = false, primaryTabCount = 4, hasSettings = true)
        assertEquals(8f, short.topGap, 0f)
        assertEquals(0f, short.bottomSpacer, 0f)
        assertTrue(short.scrolls)
    }

    @Test
    fun chatColumnCapsAt760AndCenters() {
        assertEquals(ChatColumn(width = 760f, sideMargin = 120f), deriveChatColumn(1000f))
        assertEquals(ChatColumn(width = 500f, sideMargin = 0f), deriveChatColumn(500f))
    }

    @Test
    fun inboxBadgeTextCapsAt99Plus() {
        assertEquals("7", inboxBadgeText(7))
        assertEquals("99", inboxBadgeText(99))
        assertEquals("99+", inboxBadgeText(100))
    }

    private fun fold(axis: FoldAxis, halfOpened: Boolean = false, separating: Boolean = false, occluding: Boolean = false) =
        WindowFold(FoldRect(400f, 0f, 0f, 800f), axis, halfOpened, separating, occluding)
}
