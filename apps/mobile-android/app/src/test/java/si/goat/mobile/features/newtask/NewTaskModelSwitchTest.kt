package si.goat.mobile.features.newtask

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.CoreValueResult
import si.goat.mobile.core.GoatCoreClient
import si.goat.mobile.core.NewTaskModelCatalog
import si.goat.mobile.core.NewTaskProjectRef
import si.goat.mobile.core.NewTaskStartRequest
import si.goat.mobile.core.NewTaskStarted
import si.goat.mobile.core.PreviewGoatCoreClient

/**
 * Parity pass 13 N14-101 (P1): switching projects must not send the previous project's model while
 * the new project's models are still loading, and must leave no effective selection after a failed load
 * (RN new-task-flow-provider.tsx:366-393, NewTaskDraftScreen.tsx:1180-1198).
 */
@OptIn(ExperimentalCoroutinesApi::class)
class NewTaskModelSwitchTest {
    private class PerProjectModelsClient(
        private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
    ) : GoatCoreClient by base {
        val starts = mutableListOf<NewTaskStartRequest>()
        var holdForProject: String? = null
        var failForProject: String? = null
        var pending = CompletableDeferred<Unit>()

        override suspend fun loadNewTaskModels(environmentId: String, projectId: String): CoreValueResult<NewTaskModelCatalog> {
            if (projectId == holdForProject) pending.await()
            if (projectId == failForProject) return CoreValueResult.Failure("This environment is offline.", isUnavailable = true)
            return base.loadNewTaskModels(environmentId, projectId)
        }

        override suspend fun startNewTask(request: NewTaskStartRequest): CoreValueResult<NewTaskStarted> {
            starts += request
            return base.startNewTask(request)
        }
    }

    @Test
    fun switchingProjectsDisablesSendWhileModelsLoadAndClearsEffectiveSelectionOnFailure() = runTest(UnconfinedTestDispatcher()) {
        val store = NewTaskFlowStore()
        val client = PerProjectModelsClient()
        val controller = NewTaskDraftController(client, store, this)
        val catalog = client.newTaskCatalog.value
        val projectA = catalog.project(NewTaskProjectRef("host-mac-lan", "goat"))!!
        val projectB = catalog.project(NewTaskProjectRef("host-mac-lan", "docs-site"))!!

        // Load Project A so selection is populated.
        controller.ensureLoaded("r1", projectA)
        controller.setText("r1", "Ship the change")
        assertTrue(newTaskSendGate(store.get("r1"), projectA, catalog).allowed)

        // Switch to Project B while Project B's models are still loading.
        client.holdForProject = "docs-site"
        store.resetWorkspace("r1")
        controller.ensureLoaded("r1", projectB)
        assertFalse(
            "Send must stay disabled while the new project's models load",
            newTaskSendGate(store.get("r1"), projectB, catalog).allowed,
        )
        assertEquals(NewTaskStartOutcome.Ignored, controller.start("r1", projectB))
        assertTrue("Must not send previous project's model while loading", client.starts.isEmpty())

        // Now fail Project B's model load: effective selection must be null and Send disabled.
        client.failForProject = "docs-site"
        client.pending.complete(Unit)
        assertTrue(store.get("r1").models is NewTaskLoad.Failed)
        assertNull(
            "Effective selection must be null when the new project's model load fails",
            store.get("r1").resolveEffectiveSelection(),
        )
        assertFalse(newTaskSendGate(store.get("r1"), projectB, catalog).allowed)
        assertEquals(NewTaskStartOutcome.Ignored, controller.start("r1", projectB))
        assertTrue(client.starts.isEmpty())
    }
}
