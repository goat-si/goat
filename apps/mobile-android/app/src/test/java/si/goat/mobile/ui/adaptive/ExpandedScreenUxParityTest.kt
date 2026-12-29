package si.goat.mobile.ui.adaptive

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.adaptive.AdaptiveWorkspaceController

/** A collapsed sidebar survives recreation, and a route that leaves does not clear the focus of the next composer. */
class ExpandedScreenUxParityTest {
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
