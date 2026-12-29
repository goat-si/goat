package si.goat.mobile.ui.adaptive

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.adaptive.AdaptiveDetailLeadingKind
import si.goat.mobile.features.adaptive.AdaptiveWorkspaceController
import si.goat.mobile.features.adaptive.AdaptiveWorkspaceInput
import si.goat.mobile.features.adaptive.SPLIT_DETAIL_MIN_WIDTH
import si.goat.mobile.features.adaptive.deriveAdaptiveWorkspacePanes
import si.goat.mobile.features.adaptive.deriveAndroidLayout
import si.goat.mobile.features.adaptive.resolveAdaptiveDetailLeading
import si.goat.mobile.features.bots.tab.resolvedPinnedBotPerRow

/**
 * Failing-first regression tests for expanded-screen / foldable UX bugs:
 * 1. Opening/closing soft keyboard or focusing/blurring composer on Galaxy Fold (673–768dp) MUST NEVER
 *    auto-collapse or auto-reopen the sidebar/rail.
 * 2. User-initiated fullscreen (`sidebarPreferredVisible = false`) MUST stay collapsed across keyboard,
 *    focus loss, and tap-outside events.
 * 3. Galaxy Fold unfolded (673–749dp) sidebar must have readable width (>= 260dp) so filter pills
 *    (`전체 기기 · 24/25`) and thread titles are never crushed, while keeping detail >= 320dp.
 */
class ExpandedScreenUxParityTest {
    private fun foldPanes(
        width: Float = 673f,
        height: Float = 841f,
        workspacePage: Boolean = false,
        listPinned: Boolean = false,
        sidebarPreferredVisible: Boolean = true,
        composerEditing: Boolean = false,
        softKeyboardVisible: Boolean = false,
    ) = deriveAdaptiveWorkspacePanes(
        AdaptiveWorkspaceInput(
            width = width,
            height = height,
            safeLeft = 0f,
            safeRight = 0f,
            safeTop = 24f,
            safeBottom = 16f,
            fold = null,
            workspacePage = workspacePage,
            listPinned = listPinned,
            sidebarPreferredVisible = sidebarPreferredVisible,
            composerEditing = composerEditing,
            softKeyboardVisible = softKeyboardVisible,
        ),
    )

    @Test
    fun keyboardAndComposerFocusNeverAutoCollapseSidebarOnUnfoldedFold() {
        for (width in listOf(673f, 700f, 749f, 839f)) {
            val resting = foldPanes(width = width, sidebarPreferredVisible = true)
            val typingWithIme = foldPanes(
                width = width,
                sidebarPreferredVisible = true,
                composerEditing = true,
                softKeyboardVisible = true,
            )
            val afterTapOutside = foldPanes(
                width = width,
                sidebarPreferredVisible = true,
                composerEditing = false,
                softKeyboardVisible = false,
            )
            assertTrue("width $width: resting sidebar visible", resting.sidebarVisible)
            assertTrue("width $width: IME + composer focus must NOT auto-hide sidebar", typingWithIme.sidebarVisible)
            assertEquals("width $width: rail width must stay stable with IME", resting.railWidth, typingWithIme.railWidth, 0f)
            assertEquals("width $width: list width must stay stable with IME", resting.listPaneWidth, typingWithIme.listPaneWidth, 0f)
            assertTrue("width $width: tapping outside keeps sidebar stable", afterTapOutside.sidebarVisible)
        }
    }

    @Test
    fun userFullscreenStaysCollapsedAcrossKeyboardAndFocusChanges() {
        val fullscreenResting = foldPanes(sidebarPreferredVisible = false)
        val fullscreenTyping = foldPanes(sidebarPreferredVisible = false, composerEditing = true, softKeyboardVisible = true)
        val fullscreenAfterDismiss = foldPanes(sidebarPreferredVisible = false, composerEditing = false, softKeyboardVisible = false)

        assertFalse("fullscreen hides sidebar", fullscreenResting.sidebarVisible)
        assertFalse("fullscreen stays collapsed while typing", fullscreenTyping.sidebarVisible)
        assertFalse("fullscreen stays collapsed after dismissing keyboard / tapping outside", fullscreenAfterDismiss.sidebarVisible)
        assertEquals(673f, fullscreenResting.contentWidth, 0f)
        assertEquals(673f, fullscreenTyping.contentWidth, 0f)
        assertEquals(673f, fullscreenAfterDismiss.contentWidth, 0f)
    }

    @Test
    fun unfoldedGalaxyFoldGivesReadableSidebarWidthWhilePreservingMinDetail() {
        val fold5 = deriveAndroidLayout(width = 673f, height = 841f, horizontalSafeArea = 0f, leadingWidth = 52f)
        assertTrue(fold5.usesSplitView)
        assertTrue(
            "Galaxy Fold 673dp sidebar (${fold5.listPaneWidth}) must be >= 260dp so filter pills and titles are legible",
            (fold5.listPaneWidth ?: 0f) >= 260f,
        )
        assertTrue(
            "Galaxy Fold 673dp detail must stay >= 320dp",
            673f - 52f - (fold5.listPaneWidth ?: 0f) >= SPLIT_DETAIL_MIN_WIDTH,
        )

        val fold700 = deriveAndroidLayout(width = 700f, height = 841f, horizontalSafeArea = 0f, leadingWidth = 52f)
        assertTrue(
            "700dp sidebar (${fold700.listPaneWidth}) must match iPad 280pt readability",
            (fold700.listPaneWidth ?: 0f) >= 276f,
        )
        assertTrue(700f - 52f - (fold700.listPaneWidth ?: 0f) >= SPLIT_DETAIL_MIN_WIDTH)
    }

    @Test
    fun toggleSidebarFlipsImmediatelyWithoutBeingSwallowedByComposerState() {
        val controller = AdaptiveWorkspaceController()
        controller.listPinned = false
        controller.composerEditing = true

        assertTrue(controller.sidebarPreferredVisible)
        controller.toggleSidebar()
        assertFalse("toggleSidebar must immediately collapse to fullscreen", controller.sidebarPreferredVisible)
        controller.toggleSidebar()
        assertTrue("second toggleSidebar must immediately restore sidebar", controller.sidebarPreferredVisible)
    }

    @Test
    fun controllerSaverPersistsCollapsedFullscreenPreferenceAcrossRecreation() {
        val controller = AdaptiveWorkspaceController()
        controller.listPinned = false
        controller.toggleSidebar()
        assertFalse(controller.sidebarPreferredVisible)

        val saved = with(AdaptiveWorkspaceController.Saver) {
            androidx.compose.runtime.saveable.SaverScope { true }.save(controller)
        }
        assertEquals(false, saved)
        val restored = AdaptiveWorkspaceController.Saver.restore(saved!!)
        assertFalse("Restored controller must keep user fullscreen preference", restored!!.sidebarPreferredVisible)
    }

    @Test
    fun detailLeadingControlShowsFullscreenAndSidebarToggleAtSplitRootAndBackElsewhere() {
        assertEquals(
            AdaptiveDetailLeadingKind.MAXIMIZE_CONTENT,
            resolveAdaptiveDetailLeading(
                showsSidebarToggleAtDetailRoot = true,
                sidebarVisible = true,
                allowSidebarToggle = true,
                hasBack = true,
            ),
        )
        assertEquals(
            AdaptiveDetailLeadingKind.SHOW_SIDEBAR,
            resolveAdaptiveDetailLeading(
                showsSidebarToggleAtDetailRoot = true,
                sidebarVisible = false,
                allowSidebarToggle = true,
                hasBack = true,
            ),
        )
        // Nested routes, workspace pages (Inbox/Library -> Thread), or compact phones show Back.
        assertEquals(
            AdaptiveDetailLeadingKind.BACK,
            resolveAdaptiveDetailLeading(
                showsSidebarToggleAtDetailRoot = false,
                sidebarVisible = true,
                allowSidebarToggle = true,
                hasBack = true,
            ),
        )
        // Routes that opt out (nested pickers) keep Back even if detail root.
        assertEquals(
            AdaptiveDetailLeadingKind.BACK,
            resolveAdaptiveDetailLeading(
                showsSidebarToggleAtDetailRoot = true,
                sidebarVisible = true,
                allowSidebarToggle = false,
                hasBack = true,
            ),
        )
        assertEquals(
            AdaptiveDetailLeadingKind.NONE,
            resolveAdaptiveDetailLeading(
                showsSidebarToggleAtDetailRoot = false,
                sidebarVisible = false,
                allowSidebarToggle = true,
                hasBack = false,
            ),
        )
    }

    @Test
    fun pinnedBotsStepDownToTwoPerRowInsideNarrowFoldSidebar() {
        // 269dp Fold sidebar minus 32dp padding = 237dp inner width (< 288dp needed for 3×96dp).
        assertEquals(2, resolvedPinnedBotPerRow(availableInnerWidthDp = 237f, textScale = 1f))
        assertEquals(2, resolvedPinnedBotPerRow(availableInnerWidthDp = 264f, textScale = 1f))
        assertEquals(3, resolvedPinnedBotPerRow(availableInnerWidthDp = 320f, textScale = 1f))
        assertEquals(2, resolvedPinnedBotPerRow(availableInnerWidthDp = 360f, textScale = 1.6f))
    }

    @Test
    fun composerFocusTokenPreventsOutgoingRouteDisposalFromClobberingIncomingFocus() {
        val controller = AdaptiveWorkspaceController()
        val oldComposer = Any()
        val newComposer = Any()

        controller.setComposerFocus(oldComposer, focused = true)
        assertTrue(controller.composerEditing)
        controller.setComposerFocus(newComposer, focused = true)
        // Outgoing animated screen disposes after incoming already gained focus.
        controller.setComposerFocus(oldComposer, focused = false)
        assertTrue("incoming composer focus must stay true", controller.composerEditing)
        controller.setComposerFocus(newComposer, focused = false)
        assertFalse(controller.composerEditing)
    }
}
