package si.goat.mobile.contactsheet

import android.content.Intent
import androidx.activity.compose.setContent
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.flow.StateFlow
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.DemoLaunch
import si.goat.mobile.MainActivity
import si.goat.mobile.core.CoreActionResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.NewTaskCatalog
import si.goat.mobile.core.PreviewGoatCoreClient
import si.goat.mobile.ui.theme.GoatNativeTheme
import si.goat.mobile.ui.workspace.GoatWorkspaceApp

/**
 * N18-201: WorkspaceShell's dock (phone) and rail (tablet) New thread buttons must fall back to
 * [GoatCoreClient.createThread] and never push NewTaskProject when the client does not attach
 * [GoatCoreClient.newTaskCatalog], while clients with the catalog open the draft without calling createThread.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class NewTaskCapabilityEntryRobolectricTest {
    private val ui = ComposeWindowDriver()

    @After
    fun closeWindows() = removeAllWindows(ui)

    private class RecordingClient(
        private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
        private val attachedCatalog: Boolean,
    ) : GoatCoreClient by base {
        var createThreadCalls = 0

        override val supportsNewTaskCatalog: Boolean
            get() = attachedCatalog

        override val newTaskCatalog: StateFlow<NewTaskCatalog>
            get() = if (attachedCatalog) base.newTaskCatalog else NewTaskCatalog.notAttachedFlow

        override suspend fun createThread(title: String?, botId: String?): Pair<CoreActionResult, String?> {
            createThreadCalls += 1
            return base.createThread(title, botId)
        }
    }

    private fun launchShell(qualifiers: String, client: GoatCoreClient, block: (MainActivity) -> Unit) {
        removeAllWindows(ui)
        RuntimeEnvironment.setQualifiers(qualifiers)
        val intent = Intent(ApplicationProvider.getApplicationContext(), MainActivity::class.java)
            .putExtra(DemoLaunch.EXTRA_DEMO, true)
        val controller = Robolectric.buildActivity(MainActivity::class.java, intent).setup()
        val activity = controller.get()
        activity.setContent {
            GoatNativeTheme(darkTheme = false, dynamicColor = false) {
                GoatWorkspaceApp(coreClient = client)
            }
        }
        ui.settle()
        activity.window.decorView.findFocus()?.clearFocus()
        try {
            block(activity)
        } finally {
            controller.pause().stop().destroy()
            removeAllWindows(ui)
        }
    }

    @Test
    fun dockAndRailNewThreadRespectsCatalogCapability() {
        // 1. Phone dock with catalog NOT attached (LiveGoatCoreClient today): calls createThread, never Choose project.
        val phoneLegacy = RecordingClient(attachedCatalog = false)
        val phoneThreadsBefore = phoneLegacy.workspace.value.threads.size
        launchShell("w411dp-h891dp-xhdpi", phoneLegacy) {
            ui.click("Threads")
            ui.click("New thread")
            assertEquals("Expected dock New thread to call createThread when catalog is unattached", 1, phoneLegacy.createThreadCalls)
            assertEquals(phoneThreadsBefore + 1, phoneLegacy.workspace.value.threads.size)
            assertTrue("Choose project must not appear", ui.enabledStates("Choose project").isEmpty())
            assertTrue("Connect your hub must not appear", ui.enabledStates("Connect your hub").isEmpty())
        }

        // 2. Tablet rail with catalog NOT attached: calls createThread, never Choose project.
        val tabletLegacy = RecordingClient(attachedCatalog = false)
        val tabletThreadsBefore = tabletLegacy.workspace.value.threads.size
        launchShell("w1024dp-h768dp-xhdpi", tabletLegacy) {
            ui.click("Threads")
            ui.click("New thread", occurrence = 0)
            assertEquals("Expected rail New thread to call createThread when catalog is unattached", 1, tabletLegacy.createThreadCalls)
            assertEquals(tabletThreadsBefore + 1, tabletLegacy.workspace.value.threads.size)
            assertTrue("Choose project must not appear", ui.enabledStates("Choose project").isEmpty())
            assertTrue("Connect your hub must not appear", ui.enabledStates("Connect your hub").isEmpty())
        }

        // 3. Phone dock with catalog attached (PreviewGoatCoreClient): opens draft and never calls createThread.
        val phoneCatalog = RecordingClient(attachedCatalog = true)
        val catalogThreadsBefore = phoneCatalog.workspace.value.threads.size
        launchShell("w411dp-h891dp-xhdpi", phoneCatalog) {
            ui.click("Threads")
            ui.click("New thread")
            assertEquals(0, phoneCatalog.createThreadCalls)
            assertEquals(catalogThreadsBefore, phoneCatalog.workspace.value.threads.size)
            ui.assertShows("What should we build")
        }
    }
}
