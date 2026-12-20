package si.goat.mobile.contactsheet

import android.content.Intent
import android.view.View
import androidx.activity.compose.setContent
import androidx.compose.material3.Text
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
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
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadTarget
import si.goat.mobile.navigation.open
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.navigation.registerWorkspaceDestinations

/** Review finding 5 in the running app: a cold prompt link resolves only once the machine's projects arrive. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class NewTaskColdLinkRobolectricTest {
    private val ui = ComposeWindowDriver()

    /** The preview client whose catalog starts as a cold launch: connected, projects not reported yet. */
    private class ColdClient(private val base: PreviewGoatCoreClient = PreviewGoatCoreClient()) : GoatCoreClient by base {
        val catalog = MutableStateFlow(
            base.newTaskCatalog.value.let { warm ->
                warm.copy(projects = emptyList(), pendingProjectEnvironmentIds = warm.environments.map { it.environmentId }.toSet())
            },
        )
        val warm: NewTaskCatalog = base.newTaskCatalog.value
        override val newTaskCatalog: StateFlow<NewTaskCatalog> get() = catalog
    }

    @After
    fun closeWindows() {
        val globalClass = Class.forName("android.view.WindowManagerGlobal")
        val global = globalClass.getMethod("getInstance").invoke(null)
        val remove = globalClass.getMethod("removeView", View::class.java, Boolean::class.javaPrimitiveType)
        ui.rootViews().forEach { remove.invoke(global, it, true) }
    }

    @Test
    fun aColdLinkWaitsForTheProjectsThenOpensTheRepositorysDraft() {
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java).putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        val activity = controller.get()
        val client = ColdClient()
        val registry = GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(client, ThreadDraftStore(), isPreviewDemoActive = true) { null }
        }
        val nav = GoatNavigator(GoatNavigationState(), registry)
        activity.setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) { GoatNavigationHost(nav) { Text("Workspace body") } }
        }
        ui.settle()
        assertTrue(nav.open("goat2://new?prompt=Fix%20it&repo=goat-si/goat"))
        ui.settle()
        // Before the projects arrive the link neither opens a draft nor says the repository is missing.
        assertTrue(nav.topRoute is GoatRoute.NewTaskProject)
        assertTrue("Cancel" !in ui.describeClickables())
        client.catalog.value = client.warm
        ui.settle()
        val draft = ((nav.topRoute as GoatRoute.Thread).target as GoatThreadTarget.Draft).draft
        assertEquals("goat", draft.projectId)
        controller.pause().stop().destroy()
    }
}
