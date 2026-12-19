package si.goat.mobile.contactsheet

import android.content.Intent
import android.view.View
import androidx.activity.BackEventCompat
import androidx.test.core.app.ApplicationProvider
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.material3.Text
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.DemoLaunch
import si.goat.mobile.MainActivity
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.ui.theme.GoatNativeTheme

/**
 * The navigator inside the running app (debug demo launch): routes survive activity recreation, Back pops
 * one level at a time, and a cancelled predictive back gesture keeps the page.
 */
@RunWith(RobolectricTestRunner::class)
// SDK 35 (the app's target) gives this class its own Robolectric sandbox: Compose's main dispatcher is a
// class-loader static bound to the first test's Choreographer, so two Compose classes in one sandbox would
// leave the second one without frames (DemoContactSheetTest runs on SDK 34).
@Config(sdk = [35], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class WorkspaceNavigationRobolectricTest {
    private val ui = ComposeWindowDriver()

    /**
     * Robolectric keeps a recreated activity's old window in WindowManagerGlobal, where the driver would
     * click it. Remove every window except [keep].
     */
    private fun removeWindowsExcept(keep: View?) {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().filter { it !== keep }.forEach { remove.invoke(global, it, true) }
    }

    @After
    fun closeWindows() {
        removeWindowsExcept(keep = null)
    }

    private fun launch() = Robolectric.buildActivity(
        MainActivity::class.java,
        Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java).putExtra(DemoLaunch.EXTRA_DEMO, true),
    ).setup().also {
        ui.settle()
        it.get().window.decorView.findFocus()?.clearFocus()
    }

    /**
     * One test method: Compose's main dispatcher keeps the first test's Choreographer, which Robolectric
     * resets between test methods, so later methods would never recompose. Each scenario has its own activity.
     */
    @Test
    fun navigatorBehaviorInTheRunningApp() {
        backFromThePullRequestReturnsToTheListThenTheTab()
        aCancelledBackGestureKeepsThePageAndACompletedOnePopsIt()
        anOpenThreadSurvivesRecreationAndBackReturnsToTheList()
        aSheetRouteOpensAtItsDetentAndBackOrTheScrimClosesIt()
        backReachesThePageBeforeThePopAndHomeLastWhateverTheCompositionOrder()
        afterRecreationBackClosesTheDiffBeforeThePullRequestsPage()
    }

    private fun backReachesThePageBeforeThePopAndHomeLastWhateverTheCompositionOrder() {
        val controller = launch()
        val activity = controller.get()
        var innerOpen by mutableStateOf(true)
        var homeBacks = 0
        val registry = GoatDestinationRegistry().apply {
            register(GoatRouteName.PullRequests) {
                BackHandler(enabled = innerOpen) { innerOpen = false }
                Text("Page body")
            }
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        // On the stack before the first composition, as after recreation: the page composes before the host's
        // Back callback is added.
        navigator.navigate(GoatRoute.PullRequests)
        activity.setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                GoatNavigationHost(navigator) {
                    BackHandler { homeBacks += 1 }
                    Text("Workspace body")
                }
            }
        }
        ui.settle()
        val dispatcher = activity.onBackPressedDispatcher
        dispatcher.onBackPressed()
        ui.settle()
        assertEquals(false, innerOpen)
        assertEquals(1, navigator.stack.size)
        dispatcher.onBackPressed()
        ui.settle()
        assertTrue(navigator.stack.isEmpty())
        assertEquals(0, homeBacks)
        dispatcher.onBackPressed()
        ui.settle()
        assertEquals(1, homeBacks)
        controller.pause().stop().destroy()
        removeWindowsExcept(keep = null)
    }

    private fun afterRecreationBackClosesTheDiffBeforeThePullRequestsPage() {
        val controller = launch()
        ui.click("M3-B Android 4-screen interactive MVP")
        ui.click("Open PRs")
        ui.clickContaining("Android inline review and decisions")
        ui.click("Activity")
        ui.assertShows("All activity")
        controller.recreate()
        removeWindowsExcept(keep = controller.get().window.decorView)
        ui.settle()
        // The pull request keeps its selected tab across recreation: the demo client survives it and the card's
        // holders live in its stack entry.
        ui.assertShows("All activity")
        controller.get().onBackPressedDispatcher.onBackPressed()
        ui.settle()
        ui.assertShows("Open Files")
        controller.pause().stop().destroy()
        removeWindowsExcept(keep = null)
    }

    private fun aSheetRouteOpensAtItsDetentAndBackOrTheScrimClosesIt() {
        val controller = launch()
        val activity = controller.get()
        val registry = GoatDestinationRegistry().apply {
            register(GoatRouteName.GitOverview) { Text("Git overview body") }
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        activity.setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                GoatNavigationHost(navigator) { Text("Workspace body") }
            }
        }
        ui.settle()
        val ref = GoatThreadRef("env-1", "t-1")
        navigator.navigate(GoatRoute.GitOverview(ref))
        ui.settle()
        ui.assertShows("Git overview body")
        activity.onBackPressedDispatcher.onBackPressed()
        ui.settle()
        assertTrue(navigator.stack.isEmpty())
        navigator.navigate(GoatRoute.GitOverview(ref))
        ui.settle()
        ui.click("Close sheet")
        assertTrue(navigator.stack.isEmpty())
        ui.assertShows("Workspace body")
        controller.pause().stop().destroy()
        removeWindowsExcept(keep = null)
    }

    private fun anOpenThreadSurvivesRecreationAndBackReturnsToTheList() {
        val controller = launch()
        ui.click("M3-B Android 4-screen interactive MVP")
        ui.assertShows("Open Files")
        // Rotation and a system dark-mode switch recreate the activity (pass-2 U1-37).
        controller.recreate()
        removeWindowsExcept(keep = controller.get().window.decorView)
        ui.settle()
        ui.assertShows("Open Files")
        controller.get().onBackPressedDispatcher.onBackPressed()
        ui.settle()
        ui.assertShows("Load older threads")
        controller.pause().stop().destroy()
        removeWindowsExcept(keep = null)
    }

    private fun aCancelledBackGestureKeepsThePageAndACompletedOnePopsIt() {
        val controller = launch()
        ui.click("M3-B Android 4-screen interactive MVP")
        ui.assertShows("Open Files")
        val dispatcher = controller.get().onBackPressedDispatcher
        dispatcher.dispatchOnBackStarted(BackEventCompat(10f, 400f, 0f, BackEventCompat.EDGE_LEFT))
        dispatcher.dispatchOnBackProgressed(BackEventCompat(120f, 400f, 0.4f, BackEventCompat.EDGE_LEFT))
        ui.settle(400)
        dispatcher.dispatchOnBackCancelled()
        ui.settle()
        ui.assertShows("Open Files")
        dispatcher.dispatchOnBackStarted(BackEventCompat(10f, 400f, 0f, BackEventCompat.EDGE_LEFT))
        dispatcher.dispatchOnBackProgressed(BackEventCompat(200f, 400f, 0.7f, BackEventCompat.EDGE_LEFT))
        dispatcher.onBackPressed()
        ui.settle()
        ui.assertShows("Load older threads")
        controller.pause().stop().destroy()
        removeWindowsExcept(keep = null)
    }

    private fun backFromThePullRequestReturnsToTheListThenTheTab() {
        val controller = launch()
        val dispatcher = controller.get().onBackPressedDispatcher
        fun back() {
            dispatcher.onBackPressed()
            ui.settle()
        }
        ui.click("M3-B Android 4-screen interactive MVP")
        ui.click("Open PRs")
        ui.assertShows("Linked pull requests")
        ui.clickContaining("Android inline review and decisions")
        ui.assertShows("Overview")
        // The thread sheet replaces itself with the pull request; Back returns to the thread.
        back()
        ui.assertShows("Open Files")
        back()
        ui.assertShows("Load older threads")
        controller.pause().stop().destroy()
        removeWindowsExcept(keep = null)
    }
}
