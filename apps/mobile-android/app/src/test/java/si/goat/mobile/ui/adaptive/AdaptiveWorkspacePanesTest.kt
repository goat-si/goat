package si.goat.mobile.ui.adaptive

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.adaptive.AdaptiveWorkspaceInput
import si.goat.mobile.features.adaptive.FoldAxis
import si.goat.mobile.features.adaptive.FoldPosture
import si.goat.mobile.features.adaptive.FoldRect
import si.goat.mobile.features.adaptive.WindowFold
import si.goat.mobile.features.adaptive.deriveAdaptiveWorkspacePanes
import si.goat.mobile.features.adaptive.foldBand

/** RN useAdaptiveWorkspaceCore and ColumnsAdaptiveWorkspaceLayout (features/layout/AdaptiveWorkspaceLayout.tsx). */
class AdaptiveWorkspacePanesTest {
    private fun panes(
        width: Float = 700f,
        height: Float = 800f,
        workspacePage: Boolean = false,
        listPinned: Boolean = true,
        sidebarPreferred: Boolean = true,
        composerEditing: Boolean = false,
        softKeyboardVisible: Boolean = false,
        fold: WindowFold? = null,
    ) = deriveAdaptiveWorkspacePanes(
        AdaptiveWorkspaceInput(
            width = width,
            height = height,
            safeLeft = 0f,
            safeRight = 0f,
            safeTop = 24f,
            safeBottom = 16f,
            fold = fold,
            workspacePage = workspacePage,
            listPinned = listPinned,
            sidebarPreferredVisible = sidebarPreferred,
            composerEditing = composerEditing,
            softKeyboardVisible = softKeyboardVisible,
        ),
    )

    @Test
    fun mediumWindowShowsRailListAndDetail() {
        val p = panes()
        assertTrue(p.usesSplitView)
        assertTrue(p.compactRail)
        assertEquals(52f, p.railWidth, 0f)
        assertTrue(p.sidebarVisible)
        assertEquals(280f, p.listPaneWidth, 0f)
        assertEquals(332f, p.contentStart, 0f)
        assertEquals(368f, p.contentWidth, 0f)
    }

    @Test
    fun shortWindowIsCompact() {
        assertFalse(panes(height = 400f).usesSplitView)
    }

    @Test
    fun inboxLibraryAndSettingsHideTheListButKeepTheRail() {
        val p = panes(workspacePage = true)
        assertFalse(p.sidebarVisible)
        assertEquals(52f, p.railWidth, 0f)
        assertEquals(52f, p.contentStart, 0f)
        assertEquals(648f, p.contentWidth, 0f)
    }

    @Test
    fun softKeyboardWhileEditingNeverAutoHidesListOrRail() {
        val p = panes(listPinned = false, composerEditing = true, softKeyboardVisible = true)
        assertFalse(p.composerKeyboardActive)
        assertTrue(p.sidebarVisible)
        assertEquals(52f, p.railWidth, 0f)
        assertEquals(332f, p.contentStart, 0f)
        assertEquals(368f, p.contentWidth, 0f)
        // Explicit user fullscreen stays collapsed with or without keyboard.
        val hidden = panes(listPinned = false, sidebarPreferred = false, composerEditing = true, softKeyboardVisible = true)
        assertFalse(hidden.sidebarVisible)
        assertEquals(0f, hidden.railWidth, 0f)
        assertEquals(700f, hidden.contentWidth, 0f)
        // From 840 the list stays.
        assertTrue(panes(width = 1000f, listPinned = false, composerEditing = true, softKeyboardVisible = true).sidebarVisible)
        // The list with nothing selected stays pinned.
        assertTrue(panes(listPinned = true, composerEditing = true, softKeyboardVisible = true).sidebarVisible)
    }

    @Test
    fun hiddenSidebarAlsoHidesTheRailOutsideWorkspacePages() {
        val p = panes(listPinned = false, sidebarPreferred = false)
        assertFalse(p.sidebarVisible)
        assertEquals(0f, p.railWidth, 0f)
        assertTrue(panes(listPinned = true, sidebarPreferred = false).sidebarVisible)
    }

    @Test
    fun bookFoldPutsTheListEdgeOnTheHinge() {
        val p = panes(width = 1200f, height = 840f, fold = WindowFold(FoldRect(600f, 0f, 0f, 840f), FoldAxis.VERTICAL, halfOpened = true, isSeparating = true, occluding = false))
        assertEquals(FoldPosture.BOOK, p.posture)
        assertEquals(72f, p.railWidth, 0f)
        assertEquals(528f, p.listPaneWidth, 0f)
        assertEquals(600f, p.contentStart, 0f)
        assertEquals(600f, p.contentWidth, 0f)
        assertNull(p.foldBand)
    }

    @Test
    fun workspacePageOnABookFoldKeepsTheDetailOffTheHinge() {
        val p = panes(width = 1200f, height = 840f, workspacePage = true, fold = WindowFold(FoldRect(600f, 0f, 20f, 840f), FoldAxis.VERTICAL, halfOpened = false, isSeparating = true, occluding = true))
        assertEquals(FoldPosture.DUAL_SCREEN, p.posture)
        assertEquals(620f, p.contentStart, 0f)
        assertEquals(580f, p.contentWidth, 0f)
    }

    @Test
    fun tabletopPadsTheWorkspaceIntoTheUpperHalf() {
        val p = panes(width = 900f, height = 900f, fold = WindowFold(FoldRect(0f, 440f, 900f, 0f), FoldAxis.HORIZONTAL, halfOpened = true, isSeparating = false, occluding = false))
        assertEquals(FoldPosture.TABLETOP, p.posture)
        assertEquals(0f, p.foldBand!!.paddingTop, 0f)
        assertEquals(468f, p.foldBand!!.paddingBottom, 0f)
    }
}
