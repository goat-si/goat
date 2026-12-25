package si.goat.mobile.contactsheet

import android.content.Intent
import android.content.res.Resources
import android.graphics.Bitmap
import android.view.KeyEvent
import android.view.View
import androidx.activity.compose.setContent
import androidx.compose.ui.unit.DpSize
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ApplicationProvider
import java.io.File
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.features.adaptive.FoldAxis
import si.goat.mobile.features.adaptive.FoldRect
import si.goat.mobile.features.adaptive.RailDestination
import si.goat.mobile.features.adaptive.WindowFold
import si.goat.mobile.features.adaptive.resetToRailDestination
import si.goat.mobile.navigation.WorkspaceTab

/**
 * The adaptive workspace with the app's real tab screens and preview data (pass-2 U6-01..U6-21 except U6-06):
 * the split at 600dp, the rail and its menu with Back, tab reselect, the detail stack and its Back, folding and
 * unfolding, recreation, the connect-hub empty state, hardware chords and the Ctrl+K palette. It also writes the
 * headless Light and Dark renders for the pull request to build/outputs/adaptive-renders/.
 */
@RunWith(RobolectricTestRunner::class)
// SDK 33 gives this class its own Robolectric sandbox (Compose's main dispatcher is bound to the first test's
// Choreographer; see WorkspaceNavigationRobolectricTest).
@Config(sdk = [33], qualifiers = "w1280dp-h1280dp-hdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class AdaptiveWorkspaceRobolectricTest {
    private val ui = ComposeWindowDriver()
    private val outputDir = File("build/outputs/adaptive-renders")

    @After
    fun closeWindows() {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        // A dialog's window can leave with its activity's, so a view may already be gone.
        ui.rootViews().forEach { view -> if (view.isAttachedToWindow) runCatching { remove.invoke(global, view, true) } }
    }

    /** One method: Compose's main dispatcher keeps the first test's Choreographer (see WorkspaceNavigationRobolectricTest). */
    @Test
    fun adaptiveWorkspaceInTheRunningApp() {
        outputDir.deleteRecursively()
        splitShowsRailListAndDetailAndBackReturnsToTheListThenBots()
        railMenuClosesOnBackAndRailTabsResetTheStack()
        foldingUnfoldingAndRecreationKeepTheOpenThread()
        hardwareChordsOpenThePaletteStartATaskAndToggleTheList()
        withoutAHubTheEmptyDetailAsksToConnect()
        rendersForThePullRequest()
    }

    private fun launch(harness: AdaptiveWorkspaceHarness): MainActivity {
        // Each scenario has its own activity; windows of the earlier ones would answer the driver.
        closeWindows()
        // The window takes the scenario's size, so dialogs (the palette) and the workspace share its bounds.
        RuntimeEnvironment.setQualifiers("w" + harness.size.width.value.toInt() + "dp-h" + harness.size.height.value.toInt() + "dp-hdpi")
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java).putExtra(DemoLaunch.EXTRA_DEMO, true)
        val activity = Robolectric.buildActivity(MainActivity::class.java, intent).setup().get()
        activity.setContent { harness.Content() }
        ui.settle()
        activity.window.decorView.findFocus()?.clearFocus()
        ui.settle()
        return activity
    }

    private fun back(activity: MainActivity) {
        activity.onBackPressedDispatcher.onBackPressed()
        ui.settle()
    }

    private fun chord(activity: MainActivity, keyCode: Int, ctrl: Boolean = true, shift: Boolean = false) {
        var meta = if (ctrl) KeyEvent.META_CTRL_ON or KeyEvent.META_CTRL_LEFT_ON else 0
        if (shift) meta = meta or KeyEvent.META_SHIFT_ON or KeyEvent.META_SHIFT_LEFT_ON
        // The path a real key takes: the window's decor view hands it to the window callback.
        val decor = activity.window.decorView
        decor.dispatchKeyEvent(KeyEvent(0L, 0L, KeyEvent.ACTION_DOWN, keyCode, 0, meta))
        decor.dispatchKeyEvent(KeyEvent(0L, 0L, KeyEvent.ACTION_UP, keyCode, 0, meta))
        ui.settle()
    }

    private fun clickables(): String = ui.describeClickables()

    private fun splitShowsRailListAndDetailAndBackReturnsToTheListThenBots() {
        val h = AdaptiveWorkspaceHarness(PreviewGoatCoreClient(), DpSize(700.dp, 800.dp))
        val activity = launch(h)
        h.navigator.selectTab(WorkspaceTab.THREADS)
        ui.settle()
        ui.assertShows("Navigation")
        ui.assertShows("Select a thread")
        // U6-09: with the list beside it, the empty detail has no New thread; the rail's is the only one.
        assertEquals(1, Regex("New thread").findAll(clickables()).count())
        ui.click("New thread")
        assertEquals(1, h.newTaskRequests)
        // U6-11: the thread opens in the detail column beside the rail and the list.
        h.openThread()
        ui.settle()
        ui.assertShows(h.client.workspace.value.threads[0].title)
        ui.assertShows("Navigation")
        assertEquals(1, h.navigator.stack.size)
        // U6-13: Back returns to the list, then from Threads to Bots, then leaves.
        back(activity)
        assertTrue(h.navigator.stack.isEmpty())
        ui.assertShows("Select a thread")
        back(activity)
        assertEquals(WorkspaceTab.BOTS, h.navigator.selectedTab)
    }

    private fun railMenuClosesOnBackAndRailTabsResetTheStack() {
        val h = AdaptiveWorkspaceHarness(PreviewGoatCoreClient(), DpSize(1280.dp, 800.dp))
        val activity = launch(h)
        h.openThread()
        ui.settle()
        // U6-04: the menu opens over the list and Back closes it before anything else.
        ui.click("Navigation")
        ui.assertShows("Close")
        back(activity)
        assertFalse(clickables().contains("Close"))
        assertEquals(1, h.navigator.stack.size)
        // U6-08: selecting the selected tab again resets it.
        ui.click("Threads")
        assertTrue(h.navigator.stack.isEmpty())
        // Inbox and Library fill the area beside the rail with no thread beside them.
        h.openThread()
        ui.settle()
        ui.click("Library")
        assertEquals(WorkspaceTab.LIBRARY, h.navigator.selectedTab)
        assertTrue(h.navigator.stack.isEmpty())
        assertFalse(clickables().contains("Select a thread"))
        back(activity)
        assertEquals(WorkspaceTab.BOTS, h.navigator.selectedTab)
    }

    private fun foldingUnfoldingAndRecreationKeepTheOpenThread() {
        val h = AdaptiveWorkspaceHarness(PreviewGoatCoreClient(), DpSize(700.dp, 800.dp))
        launch(h)
        h.openThread()
        ui.settle()
        val title = h.client.workspace.value.threads[0].title
        val route = h.navigator.stack.single().route
        // N1-02 / U6-14: one thread screen and the same route at every size (one Thread actions control).
        fun assertOneThreadScreen() {
            assertEquals(1, Regex("Thread actions").findAll(clickables()).count())
            assertEquals(listOf(route), h.navigator.stack.map { it.route })
        }
        assertOneThreadScreen()
        // Widening past 840dp keeps the thread in the detail column beside the rail and the list.
        h.size = DpSize(1280.dp, 800.dp)
        ui.settle()
        ui.assertShows("Navigation")
        assertOneThreadScreen()
        // Folding shows the open thread full screen in the phone shell, unfolding puts it back in the detail.
        h.size = DpSize(400.dp, 800.dp)
        ui.settle()
        ui.assertShows(title)
        assertFalse(clickables().contains("Navigation"))
        assertOneThreadScreen()
        h.size = DpSize(700.dp, 800.dp)
        ui.settle()
        ui.assertShows(title)
        ui.assertShows("Navigation")
        assertOneThreadScreen()
        // U6-02: a wide but short window is compact.
        h.size = DpSize(700.dp, 400.dp)
        ui.settle()
        assertFalse(clickables().contains("Navigation"))
        // U6-15: a recreated activity (rotation) keeps the route; the navigation state outlives the activity.
        closeWindows()
        val rotated = AdaptiveWorkspaceHarness(h.client, DpSize(800.dp, 700.dp), navigation = h.navigation)
        launch(rotated)
        ui.assertShows(title)
        ui.assertShows("Navigation")
    }

    private fun hardwareChordsOpenThePaletteStartATaskAndToggleTheList() {
        val h = AdaptiveWorkspaceHarness(PreviewGoatCoreClient(), DpSize(1280.dp, 800.dp))
        val activity = launch(h)
        // U6-19: Ctrl+K opens the palette and Escape closes it.
        chord(activity, KeyEvent.KEYCODE_K)
        ui.assertShows("Search commands, projects, and threads")
        ui.assertShows("Open settings".takeIf { h.navigator.canOpen(si.goat.mobile.navigation.GoatRouteName.Settings) } ?: "New thread in")
        ui.rootViews().last().dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_ESCAPE))
        ui.settle()
        assertFalse(clickables().contains("Close command palette"))
        // U6-18: Ctrl+N starts a task; Ctrl+backslash hides the list beside an open thread and shows it again.
        chord(activity, KeyEvent.KEYCODE_N)
        assertEquals(1, h.newTaskRequests)
        h.openThread()
        ui.settle()
        chord(activity, KeyEvent.KEYCODE_BACKSLASH)
        assertFalse(clickables().contains("Navigation"))
        chord(activity, KeyEvent.KEYCODE_BACKSLASH)
        ui.assertShows("Navigation")
        // Ctrl+[ goes back.
        chord(activity, KeyEvent.KEYCODE_LEFT_BRACKET)
        assertTrue(h.navigator.stack.isEmpty())
    }

    private fun withoutAHubTheEmptyDetailAsksToConnect() {
        val h = AdaptiveWorkspaceHarness(UnboundGoatCoreClient(), DpSize(700.dp, 800.dp))
        launch(h)
        h.navigator.selectTab(WorkspaceTab.THREADS)
        ui.settle()
        // U6-10: the connect-hub state; Scan QR code is shown when SettingsEnvironmentNew is registered and hidden otherwise.
        ui.assertShows("Connect your computer")
        if (h.navigator.canOpen(si.goat.mobile.navigation.GoatRouteName.SettingsEnvironmentNew)) {
            ui.assertShows("Scan QR code")
        } else {
            assertFalse(clickables().contains("Scan QR code"))
        }

    }

    private fun rendersForThePullRequest() {
        val shots = mutableListOf<Pair<String, File>>()
        for (dark in listOf(false, true)) {
            val suffix = if (dark) "dark" else "light"
            fun shot(name: String, h: AdaptiveWorkspaceHarness) {
                val file = File(outputDir, "$name-$suffix.png")
                ui.writePng(crop(h.size), file)
                shots += "$name-$suffix" to file
            }
            val medium = AdaptiveWorkspaceHarness(PreviewGoatCoreClient(), DpSize(700.dp, 800.dp), dark = dark)
            launch(medium)
            medium.navigator.selectTab(WorkspaceTab.THREADS)
            ui.settle()
            shot("01-medium-threads-empty", medium)
            medium.openThread()
            ui.settle()
            shot("02-medium-thread-open", medium)
            ui.click("Navigation")
            shot("03-medium-rail-menu", medium)
            closeWindows()

            val expanded = AdaptiveWorkspaceHarness(PreviewGoatCoreClient(), DpSize(1280.dp, 800.dp), dark = dark)
            val activity = launch(expanded)
            expanded.openThread(1)
            ui.settle()
            shot("04-expanded-thread-open", expanded)
            // The Inbox rail item reads "Inbox, N pending" while items wait (U6-07).
            ui.assertShows("Inbox, " + expanded.client.workspace.value.needsYouCount + " pending")
            expanded.navigator.resetToRailDestination(RailDestination.Tab(WorkspaceTab.INBOX))
            ui.settle()
            shot("05-expanded-inbox-page", expanded)
            chord(activity, KeyEvent.KEYCODE_K)
            shot("06-expanded-command-palette", expanded)
            closeWindows()

            val unbound = AdaptiveWorkspaceHarness(UnboundGoatCoreClient(), DpSize(700.dp, 800.dp), dark = dark)
            launch(unbound)
            unbound.navigator.selectTab(WorkspaceTab.THREADS)
            ui.settle()
            shot("07-medium-connect-hub", unbound)
            closeWindows()

            val tabletop = WindowFold(FoldRect(0f, 450f, 900f, 0f), FoldAxis.HORIZONTAL, halfOpened = true, isSeparating = true, occluding = false)
            val folded = AdaptiveWorkspaceHarness(PreviewGoatCoreClient(), DpSize(900.dp, 900.dp), fold = tabletop, dark = dark)
            launch(folded)
            folded.navigator.selectTab(WorkspaceTab.THREADS)
            ui.settle()
            shot("08-tabletop-upper-half", folded)
            closeWindows()

            val book = WindowFold(FoldRect(600f, 0f, 0f, 840f), FoldAxis.VERTICAL, halfOpened = true, isSeparating = true, occluding = false)
            val spanned = AdaptiveWorkspaceHarness(PreviewGoatCoreClient(), DpSize(1200.dp, 840.dp), fold = book, dark = dark)
            launch(spanned)
            spanned.openThread()
            ui.settle()
            shot("09-book-fold-list-on-hinge", spanned)
            closeWindows()

            // Pass-4 N5-108: a compact window in tabletop posture keeps the phone shell in the upper half.
            val compactFold = WindowFold(FoldRect(0f, 450f, 400f, 0f), FoldAxis.HORIZONTAL, halfOpened = true, isSeparating = true, occluding = false)
            val phone = AdaptiveWorkspaceHarness(PreviewGoatCoreClient(), DpSize(400.dp, 900.dp), fold = compactFold, dark = dark)
            launch(phone)
            shot("10-compact-tabletop-upper-half", phone)
            closeWindows()

            // Pass-4 N5-109 and N5-110: Ctrl+Shift+C copies the open thread, and the palette inside a thread.
            val copying = AdaptiveWorkspaceHarness(PreviewGoatCoreClient(), DpSize(1280.dp, 800.dp), dark = dark)
            val copyActivity = launch(copying)
            copying.openThread()
            ui.settle()
            chord(copyActivity, KeyEvent.KEYCODE_C, shift = true)
            shot("11-expanded-copy-thread-toast", copying)
            chord(copyActivity, KeyEvent.KEYCODE_K)
            shot("12-expanded-palette-in-thread", copying)
            closeWindows()
        }
        assertEquals(24, shots.size)
        assertTrue(shots.all { it.second.length() > 0 })
    }

    private fun crop(size: DpSize): Bitmap {
        val metrics = Resources.getSystem().displayMetrics
        val full = ui.render(metrics.widthPixels, metrics.heightPixels)
        val width = (size.width.value * metrics.density).toInt().coerceAtMost(full.width)
        val height = (size.height.value * metrics.density).toInt().coerceAtMost(full.height)
        return Bitmap.createBitmap(full, 0, 0, width, height)
    }
}
