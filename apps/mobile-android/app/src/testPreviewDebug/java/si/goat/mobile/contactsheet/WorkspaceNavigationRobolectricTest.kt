package si.goat.mobile.contactsheet

import android.content.Intent
import android.view.View
import androidx.activity.BackEventCompat
import androidx.test.core.app.ApplicationProvider
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.activity.compose.LocalOnBackPressedDispatcherOwner
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.runtime.DisposableEffect
import androidx.compose.ui.Modifier
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.getValue
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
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
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.navigation.WorkspaceHomeBackRouter
import si.goat.mobile.navigation.WorkspaceTab
import si.goat.mobile.navigation.WorkspaceTabPanes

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
        backFromThePullRequestReturnsToTheListThenTheTab()
        aCancelledBackGestureKeepsThePageAndACompletedOnePopsIt()
        anOpenThreadSurvivesRecreationAndBackReturnsToTheList()
        aSheetRouteOpensAtItsDetentAndBackOrTheScrimClosesIt()
        aSheetHidesEverythingUnderItFromAccessibilityAndOnlyTheSheetFollowsTheGesture()
        backReachesThePageBeforeThePopAndHomeLastWhateverTheCompositionOrder()
        afterRecreationBackClosesTheDiffBeforeThePullRequestsPage()
        aTabsOwnBackRunsBeforeTheReturnToBotsAndAHiddenTabsNever()
        aPushedCardClearsTheStatusBarOnce()
        backKeepsACardWhoseScreenBlocksRemoval()
        WorkspaceShellScenarios(ui, ::launch, ::removeWindowsExcept).runAll()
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
        removeWindowsExcept(keep = null)
    }

    /**
     * A pushed card starts below the status bar whether or not its page pads it (the trunk's Change machine page
     * drew its header under the clock), and a page that pads it itself is not pushed down twice.
     */
    private fun aPushedCardClearsTheStatusBarOnce() {
        val controller = launch()
        val activity = controller.get()
        val registry = GoatDestinationRegistry().apply {
            register(GoatRouteName.PullRequests) { Text("Card without its own inset") }
            register(GoatRouteName.Settings) {
                Column(Modifier.windowInsetsPadding(WindowInsets.statusBars)) { Text("Card with its own inset") }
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
        // Compose reads the insets once a composable asks for them, so the status bar arrives after the push,
        // as the system delivers it to a running window.
        val statusBar = 63
        val insets = WindowInsetsCompat.Builder()
            .setInsets(WindowInsetsCompat.Type.statusBars(), Insets.of(0, statusBar, 0, 0))
            .setVisible(WindowInsetsCompat.Type.statusBars(), true)
            .build()
        composeViews(activity.window.decorView).forEach { ViewCompat.dispatchApplyWindowInsets(it, insets) }
        ui.settle()
        assertEquals(statusBar.toFloat(), ui.topOf("Card without its own inset"), 0.5f)
        navigator.navigate(GoatRoute.Settings)
        ui.settle()
        assertEquals(statusBar.toFloat(), ui.topOf("Card with its own inset"), 0.5f)
        controller.pause().stop().destroy()
        removeWindowsExcept(keep = null)
    }

    private fun composeViews(view: View): List<View> = when (view) {
        is androidx.compose.ui.platform.ViewRootForTest -> listOf(view)
        is android.view.ViewGroup -> (0 until view.childCount).flatMap { composeViews(view.getChildAt(it)) }
        else -> emptyList()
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
        removeWindowsExcept(keep = null)
    }

    private fun aSheetHidesEverythingUnderItFromAccessibilityAndOnlyTheSheetFollowsTheGesture() {
        val controller = launch()
        val activity = controller.get()
        val registry = GoatDestinationRegistry().apply {
            register(GoatRouteName.PullRequests) { TextButton(onClick = {}) { Text("Page button") } }
            register(GoatRouteName.GitOverview) { TextButton(onClick = {}) { Text("Sheet button") } }
        }
        val navigator = GoatNavigator(GoatNavigationState(), registry)
        activity.setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                GoatNavigationHost(navigator) { TextButton(onClick = {}) { Text("Home button") } }
            }
        }
        ui.settle()
        navigator.navigate(GoatRoute.GitOverview(GoatThreadRef("env-1", "t-1")))
        ui.settle()
        // A sheet over Home: Home is not reachable (pass-3 N1-06).
        assertTrue(ui.describeClickables().contains("Sheet button"))
        assertFalse(ui.describeClickables().contains("Home button"))
        navigator.goBack()
        navigator.navigate(GoatRoute.PullRequests)
        navigator.navigate(GoatRoute.GitOverview(GoatThreadRef("env-1", "t-1")))
        ui.settle()
        // A sheet over a page: neither the page nor Home is reachable.
        assertFalse(ui.describeClickables().contains("Page button"))
        assertFalse(ui.describeClickables().contains("Home button"))
        // A back gesture on the sheet: a cancelled one leaves both, a completed one closes only the sheet.
        val dispatcher = activity.onBackPressedDispatcher
        dispatcher.dispatchOnBackStarted(BackEventCompat(10f, 400f, 0f, BackEventCompat.EDGE_LEFT))
        dispatcher.dispatchOnBackProgressed(BackEventCompat(200f, 400f, 0.6f, BackEventCompat.EDGE_LEFT))
        ui.settle(300)
        dispatcher.dispatchOnBackCancelled()
        ui.settle()
        assertEquals(listOf(GoatRouteName.PullRequests, GoatRouteName.GitOverview), navigator.stack.map { it.route.name })
        dispatcher.onBackPressed()
        ui.settle()
        assertEquals(listOf(GoatRouteName.PullRequests), navigator.stack.map { it.route.name })
        assertTrue(ui.describeClickables().contains("Page button"))
        controller.pause().stop().destroy()
        removeWindowsExcept(keep = null)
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
        ui.click("Threads")
        ui.click("M3-B Android 4-screen interactive MVP")
        ui.assertShows("Thread actions")
        // Rotation and a system dark-mode switch recreate the activity (pass-2 U1-37).
        controller.recreate()
        removeWindowsExcept(keep = controller.get().window.decorView)
        ui.settle()
        ui.assertShows("Thread actions")
        controller.get().onBackPressedDispatcher.onBackPressed()
        ui.settle()
        ui.assertShows("Show more (2)")
        controller.pause().stop().destroy()
        removeWindowsExcept(keep = null)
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
