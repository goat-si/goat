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
import org.robolectric.shadows.ShadowToast
import si.goat.mobile.DemoLaunch
import si.goat.mobile.app.MainActivity
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.designsystem.theme.GoatNativeTheme
import si.goat.mobile.navigation.GoatWorkspaceApp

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
        override val supportsNewTaskCatalog: Boolean,
        override val newTaskCatalog: StateFlow<NewTaskCatalog> = base.newTaskCatalog,
        private val rejection: String? = null,
    ) : GoatCoreClient by base {
        var createThreadCalls = 0

        override suspend fun createThread(title: String?, botId: String?): Pair<CoreActionResult, String?> {
            createThreadCalls += 1
            rejection?.let { return CoreActionResult.Rejected(it) to null }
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

    // One walk per JVM. Robolectric resets Compose's frame dispatcher between test methods.
    @Test
    fun dockAndRailNewThreadRespectsCatalogCapability() {
        // 1. Phone dock with catalog NOT attached (LiveGoatCoreClient today): calls createThread, never Choose project.
        val phoneLegacy = RecordingClient(supportsNewTaskCatalog = false, newTaskCatalog = NewTaskCatalog.notAttachedFlow)
        val phoneThreadsBefore = phoneLegacy.workspace.value.threads.size
        launchShell("w411dp-h891dp-xhdpi", phoneLegacy) {
            ui.click("Threads")
            ui.click("New thread")
            assertEquals("Expected dock New thread to call createThread when catalog is unattached", 1, phoneLegacy.createThreadCalls)
            assertEquals(phoneThreadsBefore + 1, phoneLegacy.workspace.value.threads.size)
            assertTrue("Choose project must not appear", ui.enabledStates("Choose project").isEmpty())
            assertTrue("Connect your hub must not appear", ui.enabledStates("Connect your computer").isEmpty())
        }

        // A populated snapshot cannot enable drafts when the client does not support them.
        val tabletLegacy = RecordingClient(supportsNewTaskCatalog = false)
        val tabletThreadsBefore = tabletLegacy.workspace.value.threads.size
        launchShell("w1024dp-h768dp-xhdpi", tabletLegacy) {
            ui.click("Threads")
            ui.click("New thread", occurrence = 0)
            assertEquals("Expected rail New thread to call createThread when catalog is unattached", 1, tabletLegacy.createThreadCalls)
            assertEquals(tabletThreadsBefore + 1, tabletLegacy.workspace.value.threads.size)
            assertTrue("Choose project must not appear", ui.enabledStates("Choose project").isEmpty())
            assertTrue("Connect your hub must not appear", ui.enabledStates("Connect your computer").isEmpty())
        }

        // 3. Phone dock with catalog attached (PreviewGoatCoreClient): opens draft and never calls createThread.
        val phoneCatalog = RecordingClient(supportsNewTaskCatalog = true)
        val catalogThreadsBefore = phoneCatalog.workspace.value.threads.size
        launchShell("w411dp-h891dp-xhdpi", phoneCatalog) {
            ui.click("Threads")
            ui.click("New thread")
            assertEquals(0, phoneCatalog.createThreadCalls)
            assertEquals(catalogThreadsBefore, phoneCatalog.workspace.value.threads.size)
            ui.assertShows("What should we build")
        }

        supportedRailWithNoCatalogDataOpensChooserWithoutCreatingAThread()
        rejectedCreationShowsHostReasonWithoutOpeningADraftOrRetrying()
    }

    private fun supportedRailWithNoCatalogDataOpensChooserWithoutCreatingAThread() {
        val client = RecordingClient(supportsNewTaskCatalog = true, newTaskCatalog = NewTaskCatalog.notAttachedFlow)
        launchShell("w1024dp-h768dp-xhdpi", client) {
            ui.click("Threads")
            ui.click("New thread", occurrence = 0)
            ui.assertShows("Choose project")
            assertEquals(0, client.createThreadCalls)
        }
    }

    private fun rejectedCreationShowsHostReasonWithoutOpeningADraftOrRetrying() {
        val client = RecordingClient(supportsNewTaskCatalog = false, rejection = "Thread creation denied")
        val before = client.workspace.value.threads.size
        launchShell("w411dp-h891dp-xhdpi", client) {
            ShadowToast.reset()
            ui.click("Threads")
            ui.click("New thread")
            assertEquals("Thread creation denied", ShadowToast.getTextOfLatestToast())
            assertEquals(1, client.createThreadCalls)
            assertEquals(before, client.workspace.value.threads.size)
            assertTrue(ui.enabledStates("Choose project").isEmpty())
            assertTrue(ui.enabledStates("What should we build").isEmpty())
        }
    }
}
