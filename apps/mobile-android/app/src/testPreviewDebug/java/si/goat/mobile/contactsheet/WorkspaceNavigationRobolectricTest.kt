package si.goat.mobile.contactsheet

import android.content.Intent
import androidx.activity.BackEventCompat
import androidx.test.core.app.ApplicationProvider
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.compose.LocalOnBackPressedDispatcherOwner
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.material3.Text
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.navigation.WorkspaceHomeBackRouter
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.navigation.WorkspaceTabPanes

/** The navigator in the running app: routes survive recreation, Back pops one level at a time, and a cancelled back gesture keeps the page. */
@RunWith(RobolectricTestRunner::class)
// SDK 35 (the app's target) gives this class its own Robolectric sandbox: Compose's main dispatcher is a
// class-loader static bound to the first test's Choreographer, so two Compose classes in one sandbox would
// leave the second one without frames.
@Config(sdk = [35], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class WorkspaceNavigationRobolectricTest {
    private val ui = ComposeWindowDriver()

    /**
     * Robolectric keeps a recreated activity's old window in WindowManagerGlobal, where the driver would
     * click it. Remove every window except [keep].
     */

    @After
    fun closeWindows() {
        removeWindowsExceptShared(ui, keep = null)
    }

    private fun launch(link: String? = null) = Robolectric.buildActivity(
        MainActivity::class.java,
        Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
            .putExtra(DemoLaunch.EXTRA_DEMO, true)
            .apply { if (link != null) data = android.net.Uri.parse(link) },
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
        aCancelledBackGestureKeepsThePageAndACompletedOnePopsIt()
        anOpenThreadSurvivesRecreationAndBackReturnsToTheList()
        backReachesThePageBeforeThePopAndHomeLastWhateverTheCompositionOrder()
        aTabsOwnBackRunsBeforeTheReturnToBotsAndAHiddenTabsNever()
        backKeepsACardWhoseScreenBlocksRemoval()
        WorkspaceShellScenarios(ui, ::launch) { keep -> removeWindowsExceptShared(ui, keep) }.runAll()
    }

    /**
     * Home's Back order (WorkspaceRootScreen.android.tsx:84-94): the selected tab's own handler first (its search,
     * ThreadsTabHeader.tsx:68-78, drawn inside the tab's pane), then the return to Bots. A retained hidden tab's
     * handler never runs, although it was registered last.
     */
    private fun aTabsOwnBackRunsBeforeTheReturnToBotsAndAHiddenTabsNever() {
        val controller = launch()
        val activity = controller.get()
        val router = WorkspaceHomeBackRouter()
        var selected by mutableStateOf(WorkspaceTab.THREADS)
        var searchOpen by mutableStateOf(true)
        var libraryBacks = 0
        activity.setContent {
            val owner = checkNotNull(LocalOnBackPressedDispatcherOwner.current)
            val lifecycleOwner = LocalLifecycleOwner.current
            DisposableEffect(router) {
                owner.onBackPressedDispatcher.addCallback(lifecycleOwner, router)
                onDispose { router.remove() }
            }
            SideEffect {
                router.selectedTab = selected
                router.onFallback = { selected = it }
                router.refresh()
            }
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                WorkspaceTabPanes(selected, setOf(WorkspaceTab.THREADS, WorkspaceTab.LIBRARY), router) { tab ->
                    if (tab == WorkspaceTab.THREADS) BackHandler(enabled = searchOpen) { searchOpen = false }
                    if (tab == WorkspaceTab.LIBRARY) BackHandler { libraryBacks++ }
                    Text("Pane $tab")
                }
            }
        }
        ui.settle()
        val dispatcher = activity.onBackPressedDispatcher
        dispatcher.onBackPressed()
        ui.settle()
        assertFalse("Back closes the selected tab's search first", searchOpen)
        assertEquals(WorkspaceTab.THREADS, selected)
        dispatcher.onBackPressed()
        ui.settle()
        assertEquals(WorkspaceTab.BOTS, selected)
        assertEquals("the hidden Library pane's handler never ran", 0, libraryBacks)
        controller.pause().stop().destroy()
        removeWindowsExceptShared(ui, keep = null)
    }

    /** RN beforeRemove for every presentation (pass-13 N14-307): Back on a card whose screen keeps itself leaves it up. */
    private fun backKeepsACardWhoseScreenBlocksRemoval() {
        val controller = launch()
        val activity = controller.get()
        var blocking by mutableStateOf(true)
        val registry = GoatDestinationRegistry().apply {
            register(GoatRouteName.PullRequests) {
                si.goat.mobile.navigation.GoatBeforeRemove { blocking }
                Text("Guarded card")
            }
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        activity.setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                GoatNavigationHost(navigator) { Text("Home") }
            }
        }
        ui.settle()
        navigator.navigate(GoatRoute.PullRequests)
        ui.settle()
        activity.onBackPressedDispatcher.onBackPressed()
        ui.settle()
        assertEquals(listOf(GoatRouteName.PullRequests), navigator.stack.map { it.route.name })
        blocking = false
        activity.onBackPressedDispatcher.onBackPressed()
        ui.settle()
        assertEquals(emptyList<GoatRouteName>(), navigator.stack.map { it.route.name })
        controller.pause().stop().destroy()
        removeWindowsExceptShared(ui, keep = null)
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
        removeWindowsExceptShared(ui, keep = null)
    }

    private fun anOpenThreadSurvivesRecreationAndBackReturnsToTheList() {
        val controller = launch()
        ui.click("Threads")
        ui.click("M3-B Android 4-screen interactive MVP")
        ui.assertShows("Thread actions")
        // Rotation and a system dark-mode switch recreate the activity (pass-2 U1-37).
        controller.recreate()
        removeWindowsExceptShared(ui, keep = controller.get().window.decorView)
        ui.settle()
        ui.assertShows("Thread actions")
        controller.get().onBackPressedDispatcher.onBackPressed()
        ui.settle()
        ui.assertShows("Show more (2)")
        controller.pause().stop().destroy()
        removeWindowsExceptShared(ui, keep = null)
    }

    private fun aCancelledBackGestureKeepsThePageAndACompletedOnePopsIt() {
        val controller = launch()
        ui.click("Threads")
        ui.click("M3-B Android 4-screen interactive MVP")
        ui.assertShows("Thread actions")
        val dispatcher = controller.get().onBackPressedDispatcher
        dispatcher.dispatchOnBackStarted(BackEventCompat(10f, 400f, 0f, BackEventCompat.EDGE_LEFT))
        dispatcher.dispatchOnBackProgressed(BackEventCompat(120f, 400f, 0.4f, BackEventCompat.EDGE_LEFT))
        ui.settle(400)
        dispatcher.dispatchOnBackCancelled()
        ui.settle()
        ui.assertShows("Thread actions")
        dispatcher.dispatchOnBackStarted(BackEventCompat(10f, 400f, 0f, BackEventCompat.EDGE_LEFT))
        dispatcher.dispatchOnBackProgressed(BackEventCompat(200f, 400f, 0.7f, BackEventCompat.EDGE_LEFT))
        dispatcher.onBackPressed()
        ui.settle()
        ui.assertShows("Show more (2)")
        controller.pause().stop().destroy()
        removeWindowsExceptShared(ui, keep = null)
    }
}
