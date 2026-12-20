package si.goat.mobile.contactsheet

import android.content.Intent
import androidx.activity.compose.setContent
import androidx.compose.material3.Text
import androidx.test.core.app.ApplicationProvider
import org.junit.After
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.open
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.navigation.registerWorkspaceDestinations

/**
 * Review P1-2 (N9-202): tapping Clone for a missing repository with a linked prompt shows the
 * "Prompt from a link" notice before leaving NewTaskProjectScreen, and then pushes AddProjectDestination
 * from OK or dismiss so the notice is never lost on route exit.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class NewTaskCloneNoticeRobolectricTest {
    private val ui = ComposeWindowDriver()

    @After
    fun closeWindows() = removeAllWindows(ui)

    @Test
    fun cloneForMissingRepositoryShowsPromptLinkNoticeBeforePushingAddProjectDestination() {
        val controller = Robolectric.buildActivity(
            MainActivity::class.java,
            Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java).putExtra(DemoLaunch.EXTRA_DEMO, true),
        ).setup()
        val activity = controller.get()
        val client = PreviewGoatCoreClient()
        val registry = GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(client, ThreadDraftStore(), isPreviewDemoActive = true) { null }
            register(GoatRouteName.AddProjectDestination) { Text("Clone destination") }
        }
        val nav = GoatNavigator(GoatNavigationState(), registry)
        activity.setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                GoatNavigationHost(nav) { Text("Workspace body") }
            }
        }
        ui.settle()
        try {
            assertTrue(nav.open("goat2://new?prompt=Try%20it&repo=goat-si/unknown"))
            ui.assertShows("You don't have goat-si/unknown")
            ui.click("Clone")
            ui.assertShows("Prompt from a link")
            ui.assertShows("The prompt opens in a new task once the clone starts.")
            ui.click("OK")
            ui.assertShows("Clone destination")
            assertTrue("Expected AddProjectDestination after dismissing notice, got ${nav.topRoute}", nav.topRoute is GoatRoute.AddProjectDestination)
        } finally {
            controller.pause().stop().destroy()
            removeAllWindows(ui)
        }
    }
}
