package si.goat.mobile.contactsheet

import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.adaptive.FoldAxis
import si.goat.mobile.features.adaptive.FoldRect
import si.goat.mobile.features.adaptive.WindowFold
import si.goat.mobile.navigation.WorkspaceTab

/**
 * Pass-4 N5-108: a separating horizontal fold keeps the workspace in one half on compact and split windows, its
 * padding takes the place of the system bar insets it covers (RN AdaptiveWorkspaceLayout.tsx:860, 934-935,
 * lib/adaptive-viewport.ts:614-628), and only the composer's own focus counts as composer editing
 * (AdaptiveWorkspaceLayout.tsx:244-251).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class AdaptiveFoldBandRobolectricTest {
    private val support = AdaptiveTestSupport()

    @After
    fun closeWindows() = support.closeWindows()

    private fun tabletop(width: Float, hingeY: Float, hingeHeight: Float = 0f) =
        WindowFold(
            FoldRect(0f, hingeY, width, hingeHeight), FoldAxis.HORIZONTAL,
            halfOpened = true, isSeparating = true, occluding = false,
        )

    /** Compose's main dispatcher keeps the first activity's Choreographer (see WorkspaceNavigationRobolectricTest). */
    @Test
    fun foldBandAndComposerEditing() {
        // A compact window in tabletop posture keeps the phone shell in the upper half, 8dp off the crease.
        val compact = AdaptiveWorkspaceHarness(
            PreviewGoatCoreClient(), DpSize(400.dp, 900.dp), fold = tabletop(400f, 450f),
        )
        support.launch(compact)
        assertTrue(support.boundsDp(AdaptiveWorkspaceHarness.COMPACT_CONTENT).bottom <= 442.5f)

        // Control: without a fold, a status bar inset moves the rail's menu down by its height.
        val flat = AdaptiveWorkspaceHarness(PreviewGoatCoreClient(), DpSize(900.dp, 900.dp))
        val flatActivity = support.launch(flat)
        val flatTop = support.boundsDp("Navigation").top
        support.applySystemBars(flatActivity, topDp = 24, bottomDp = 16)
        assertEquals(flatTop + 24f, support.boundsDp("Navigation").top, 1f)

        // The workspace in the lower half of a fold: the band's padding already covers the status bar.
        val lower = AdaptiveWorkspaceHarness(
            PreviewGoatCoreClient(), DpSize(900.dp, 900.dp), fold = tabletop(900f, 200f, 10f),
        )
        val lowerActivity = support.launch(lower)
        lower.navigator.selectTab(WorkspaceTab.THREADS)
        support.ui.settle()
        val bandTop = support.boundsDp("Navigation").top
        assertTrue(bandTop >= 218f)
        support.applySystemBars(lowerActivity, topDp = 24, bottomDp = 16)
        assertEquals(bandTop, support.boundsDp("Navigation").top, 1f)

        // Focus on a control in the thread that is not the composer is not composer editing.
        val medium = AdaptiveWorkspaceHarness(PreviewGoatCoreClient(), DpSize(700.dp, 800.dp))
        val mediumActivity = support.launch(medium)
        medium.openThread()
        support.ui.settle()
        support.focus("Or type a custom answer")
        val controller = checkNotNull(medium.controller)
        assertFalse(controller.composerEditing)

        // The thread's own composer field (ThreadComposerBar) marks itself, so its focus is composer editing.
        support.ui.click("Dismiss without answering")
        support.focus(COMPOSER_PLACEHOLDER)
        assertTrue(controller.composerEditing)
        mediumActivity.window.decorView.findFocus()?.clearFocus()
        support.ui.settle()
        assertFalse(controller.composerEditing)
    }

    private companion object {
        /** ThreadComposerBar's placeholder while a connected thread has a pending approval. */
        const val COMPOSER_PLACEHOLDER = "Decline with feedback"
    }
}
