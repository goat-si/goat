package si.goat.mobile.contactsheet

import android.content.Intent
import androidx.activity.compose.setContent
import androidx.lifecycle.ViewModelProvider
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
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
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.features.threads.newtask.NewTaskFlowHolder
import si.goat.mobile.navigation.GoatDestinationRegistry
import si.goat.mobile.navigation.GoatNavigationHost
import si.goat.mobile.navigation.GoatNavigationState
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.features.threads.detail.ThreadDraftStore
import si.goat.mobile.features.threads.list.ThreadsScreen
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.navigation.registerWorkspaceDestinations

/**
 * Review P1-6: saved pending drafts are visible in ThreadsScreen even when allThreads is empty,
 * without the filter-empty message or a second empty-state card while the saved draft is shown.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class NewTaskPendingDraftsEmptyThreadsRobolectricTest {
    private val ui = ComposeWindowDriver()

    private class EmptyThreadsClient(
        private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
    ) : GoatCoreClient by base {
        private val emptyWorkspace = MutableStateFlow(base.workspace.value.copy(threads = emptyList()))
        override val workspace: StateFlow<WorkspaceSnapshot> get() = emptyWorkspace
    }

    @After
    fun closeWindows() = removeAllWindows(ui)

    @Test
    fun pendingDraftsShowWhenAllThreadsIsEmptyAndReopenOnTap() {
        val controller = Robolectric.buildActivity(
            MainActivity::class.java,
            Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java).putExtra(DemoLaunch.EXTRA_DEMO, true),
        ).setup()
        val activity = controller.get()
        val client = EmptyThreadsClient()
        val registry = GoatDestinationRegistry().apply {
            registerWorkspaceDestinations(client, ThreadDraftStore(), isPreviewDemoActive = true) { null }
        }
        val nav = GoatNavigator(GoatNavigationState(), registry)
        val store = ViewModelProvider(activity)[NewTaskFlowHolder::class.java].store
        store.update("saved-empty-1") {
            it.copy(project = NewTaskProjectRef("host-mac-lan", "goat"), text = "Draft on an empty host")
        }
        activity.setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                GoatNavigationHost(nav) {
                    ThreadsScreen(coreClient = client, onOpenPairing = {}, onOpenThread = {})
                }
            }
        }
        ui.settle()
        try {
            ui.assertShows("Draft on an empty host")
            ui.assertAbsent("No threads in Mac Studio (Office)")
            assertTrue("Should not show filter empty message when allThreads is empty", ui.enabledStates("No matching threads").isEmpty())
            ui.click("Draft on an empty host")
            ui.assertShows("What should we build")
        } finally {
            controller.pause().stop().destroy()
            removeAllWindows(ui)
        }
    }
}
