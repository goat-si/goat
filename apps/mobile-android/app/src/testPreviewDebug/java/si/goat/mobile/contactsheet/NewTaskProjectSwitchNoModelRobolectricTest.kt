package si.goat.mobile.contactsheet

import android.os.Handler
import android.os.Looper
import kotlinx.coroutines.CompletableDeferred
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskModelCatalog
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.newtask.startNewTask

/**
 * Parity pass 13 N14-101 (P1) in the running app: switching projects disables Send while the new
 * project's models load and shows the no-model state when the new project's model load fails
 * (RN new-task-flow-provider.tsx:366-393, NewTaskDraftScreen.tsx:1180-1198).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [33], qualifiers = "w411dp-h891dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class NewTaskProjectSwitchNoModelRobolectricTest {
    private val ui = ComposeWindowDriver()

    private class SwitchModelsClient(
        private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
    ) : GoatCoreClient by base {
        var holdForProject: String? = null
        var failForProject: String? = null
        private var pending = CompletableDeferred<Unit>()

        override suspend fun loadNewTaskModels(environmentId: String, projectId: String): CoreValueResult<NewTaskModelCatalog> {
            if (projectId == holdForProject) pending.await()
            if (projectId == failForProject) return CoreValueResult.Failure("No models available.", isUnavailable = true)
            return base.loadNewTaskModels(environmentId, projectId)
        }

        fun releaseModels() {
            val current = pending
            pending = CompletableDeferred()
            Handler(Looper.getMainLooper()).post { current.complete(Unit) }
        }
    }

    @After
    fun closeWindows() = removeAllWindows(ui)

    @Test
    fun switchingProjectsDisablesSendWhileLoadingAndShowsNoModelStateOnFailure() {
        val client = SwitchModelsClient()
        val session = NewTaskUiSession(ui, client)
        try {
            assertTrue(session.nav.startNewTask(client.newTaskCatalog.value))
            ui.assertShows("What should we build")
            ui.typeInto("Ask anything", "Port the draft")
            assertEquals(listOf(true), ui.enabledStates("Send message"))

            // Switch to docs-site with models held: Send must be disabled while models load.
            client.holdForProject = "docs-site"
            ui.click("goat")
            ui.click("docs-site")
            ui.assertShows("What should we build")
            assertEquals("Send must be disabled while new project models load", listOf(false), ui.enabledStates("Send message"))

            // Fail docs-site model load: NoModelDraft must be shown instead of stale Project A model.
            client.failForProject = "docs-site"
            client.releaseModels()
            ui.settle()
            ui.assertShows("Your draft is saved on this device.")
        } finally {
            session.close()
        }
    }
}
