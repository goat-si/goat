package si.goat.mobile.contactsheet

import android.content.Intent
import android.view.View
import androidx.activity.compose.setContent
import androidx.compose.material3.Text
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ApplicationProvider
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
import si.goat.mobile.app.MainActivity
import si.goat.mobile.features.newtask.DelayedNewTaskClient
import si.goat.mobile.features.threads.newtask.NewTaskFlowHolder
import si.goat.mobile.features.threads.newtask.startNewTask
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.navigation.registerWorkspaceDestinations

/**
 * Review finding 3 in the running app: while a branch checkout runs, Back and the header arrow keep the Branch
 * picker open; when it finishes, the draft shows the branch. Its own class, so its own JVM in contactSheetPreviewDebug.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class NewTaskCheckoutBackRobolectricTest {
    private val ui = ComposeWindowDriver()

    @After
    fun closeWindows() {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().forEach { remove.invoke(global, it, true) }
    }

    @Test
    fun backWaitsForABranchCheckoutThenTheDraftShowsTheBranch() {
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java).putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        val activity = controller.get()
        val client = DelayedNewTaskClient()
        val registry = GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(client, ThreadDraftStore(), isPreviewDemoActive = true) { null }
        }
        val nav = GoatNavigator(GoatNavigationState(), registry)
        activity.setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) { GoatNavigationHost(nav) { Text("Workspace body") } }
        }
        ui.settle()
        nav.startNewTask(client.newTaskCatalog.value)
        ui.assertShows("What should we build")
        ui.click("Branch: goat2")
        client.holdCheckout = true
        ui.click("main")

        activity.onBackPressedDispatcher.onBackPressed()
        ui.settle()
        assertTrue(nav.topRoute is GoatRoute.NewTaskBranch)
        ui.click("Back")
        assertTrue(nav.topRoute is GoatRoute.NewTaskBranch)

        // The host answers on the main looper, as the live client's callbacks do. Robolectric stops delivering
        // Compose frames while the indeterminate spinner runs (both renders show the same spinner angle), so the
        // picker closing itself is covered by NewTaskFlowRobolectricTest, where the checkout answers at once.
        android.os.Handler(android.os.Looper.getMainLooper()).post { client.releaseCheckout() }
        ui.settle()
        val draft = ((nav.stack.first().route as GoatRoute.Thread).target as GoatThreadTarget.Draft).draft
        val state = ViewModelProvider(activity)[NewTaskFlowHolder::class.java].store.get(draft.requestId)
        assertEquals("main", state.selectedBranch)
        assertEquals(1, client.checkoutRequests)
        controller.pause().stop().destroy()
    }
}
