package si.goat.mobile.contactsheet

import android.content.res.Resources
import android.graphics.Bitmap
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import java.io.File
import org.junit.After
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.preview.PreviewGoatCoreClient

/**
 * End-to-end expanded-screen UX & parity test on Galaxy Fold unfolded (673×841dp) and Android Tablet (1280×800dp):
 * 1. Detail root in split view replaces the redundant Back arrow with a discoverable Maximize/Fullscreen button.
 * 2. Focusing/blurring the composer (tapping outside) NEVER auto-collapses or auto-reopens the sidebar.
 * 3. Tapping Maximize enters fullscreen (hiding rail + sidebar, flipping header button to Show sidebar), and
 *    tapping Show sidebar restores split view cleanly.
 * 4. Writes Light & Dark before/after renders to `build/outputs/expanded-ux-renders/`.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33], qualifiers = "w1280dp-h1280dp-hdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ExpandedScreenRobolectricTest {
    private val support = AdaptiveTestSupport()
    private val outputDir = File("build/outputs/expanded-ux-renders")

    @After
    fun closeWindows() = support.closeWindows()

    @Test
    fun expandedFoldAndTabletToggleStabilityAndRenders() {
        outputDir.deleteRecursively()
        verifyFoldUnfoldedToggleAndFocusStability()
        captureExpandedLightAndDarkRenders()
    }

    private fun verifyFoldUnfoldedToggleAndFocusStability() {
        val fold = AdaptiveWorkspaceHarness(PreviewGoatCoreClient(), DpSize(673.dp, 841.dp))
        val activity = support.launch(fold)
        fold.navigator.selectTab(WorkspaceTab.THREADS)
        support.ui.settle()
        fold.openThread()
        support.ui.settle()

        // 1. Split root shows Maximize content button, NOT a duplicate Back arrow beside the visible list.
        support.ui.assertShows("Navigation")
        support.ui.assertShows("Maximize content")
        assertFalse(
            "Detail root in split view must not render a redundant Back arrow beside the list",
            support.ui.describeClickables().contains("\"Back\""),
        )

        // 2. Focusing composer and clearing focus (tapping outside) NEVER flips sidebar visibility!
        support.ui.click("Dismiss without answering")
        support.focus("Decline with feedback")
        val controller = checkNotNull(fold.controller)
        assertTrue(controller.composerEditing)
        assertTrue("Composer focus must keep sidebar visible on Fold", controller.sidebarVisible)
        support.ui.assertShows("Navigation")
        activity.window.decorView.findFocus()?.clearFocus()
        support.ui.settle()
        assertFalse(controller.composerEditing)
        assertTrue("Clearing focus must keep sidebar visible", controller.sidebarVisible)

        // 3. Tapping Maximize enters user fullscreen -> rail + sidebar hide, button flips to Show sidebar.
        support.ui.click("Maximize content")
        support.ui.settle()
        assertFalse("Maximize must collapse sidebar", controller.sidebarVisible)
        assertFalse(support.ui.describeClickables().contains("Navigation"))
        support.ui.assertShows("Show sidebar")

        // 4. Typing + clearing focus (tapping outside) while in fullscreen NEVER pops sidebar back open!
        support.focus("Decline with feedback")
        assertTrue(controller.composerEditing)
        assertFalse("Fullscreen must remain collapsed while typing", controller.sidebarVisible)
        activity.window.decorView.findFocus()?.clearFocus()
        support.ui.settle()
        assertFalse(controller.composerEditing)
        assertFalse("Tapping outside / losing focus must NOT reopen collapsed sidebar", controller.sidebarVisible)
        support.ui.assertShows("Show sidebar")

        // 5. Tapping Show sidebar restores split view cleanly.
        support.ui.click("Show sidebar")
        support.ui.settle()
        assertTrue(controller.sidebarVisible)
        support.ui.assertShows("Navigation")
        support.ui.assertShows("Maximize content")
    }

    private fun captureExpandedLightAndDarkRenders() {
        for (dark in listOf(false, true)) {
            val suffix = if (dark) "dark" else "light"
            fun shot(name: String, size: DpSize) {
                val file = File(outputDir, "$name-$suffix.png")
                support.ui.writePng(crop(size), file)
                assertTrue(file.length() > 0)
            }

            // Galaxy Fold unfolded (673x841dp): Threads split + fullscreen + Bots split
            val fold = AdaptiveWorkspaceHarness(PreviewGoatCoreClient(), DpSize(673.dp, 841.dp), dark = dark)
            support.launch(fold)
            fold.navigator.selectTab(WorkspaceTab.THREADS)
            fold.openThread()
            support.ui.settle()
            shot("android-fold-673-threads-split", fold.size)

            support.ui.click("Maximize content")
            support.ui.settle()
            shot("android-fold-673-threads-fullscreen", fold.size)

            support.ui.click("Show sidebar")
            support.ui.settle()
            support.ui.click("Bots")
            support.ui.settle()
            shot("android-fold-673-bots-split", fold.size)
            closeWindows()

            // Android Tablet (1280x800dp): Threads split + fullscreen (760dp aligned feed + composer)
            val tablet = AdaptiveWorkspaceHarness(PreviewGoatCoreClient(), DpSize(1280.dp, 800.dp), dark = dark)
            support.launch(tablet)
            tablet.navigator.selectTab(WorkspaceTab.THREADS)
            tablet.openThread(1)
            support.ui.settle()
            shot("android-tablet-1280-threads-split", tablet.size)

            support.ui.click("Maximize content")
            support.ui.settle()
            shot("android-tablet-1280-threads-fullscreen", tablet.size)
            closeWindows()
        }
    }

    private fun crop(size: DpSize): Bitmap {
        val metrics = Resources.getSystem().displayMetrics
        val full = support.ui.render(metrics.widthPixels, metrics.heightPixels)
        val width = (size.width.value * metrics.density).toInt().coerceAtMost(full.width)
        val height = (size.height.value * metrics.density).toInt().coerceAtMost(full.height)
        return Bitmap.createBitmap(full, 0, 0, width, height)
    }
}
