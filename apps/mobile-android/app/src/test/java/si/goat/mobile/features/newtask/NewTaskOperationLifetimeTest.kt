package si.goat.mobile.features.newtask

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.features.threads.newtask.BranchCheckout
import si.goat.mobile.features.threads.newtask.NewTaskDraftController
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.NewTaskStartOutcome

/** Review finding 3 & P2-7: a checkout and a held send run in the controller's scope, reject double taps, and record their results. */
@OptIn(ExperimentalCoroutinesApi::class)
class NewTaskOperationLifetimeTest {
    private val store = NewTaskFlowStore()

    @Test
    fun aCheckoutRunsInTheControllersScopeAndRecordsItsResult() = runTest(UnconfinedTestDispatcher()) {
        val client = DelayedNewTaskClient().apply { holdCheckout = true }
        val flowScope = CoroutineScope(coroutineContext + Job())
        val controller = NewTaskDraftController(client, store, flowScope)
        val project = client.newTaskCatalog.value.project(NewTaskProjectRef("host-mac-lan", "goat"))!!
        controller.ensureLoaded("r1", project)
        val main = store.get("r1").availableBranches.first { it.name == "main" }
        controller.checkoutBranch("r1", project, main)
        assertTrue(controller.isCheckingOut("r1"))
        controller.checkoutBranch("r1", project, main)
        assertEquals(1, client.checkoutRequests)
        client.releaseCheckout()
        assertEquals(BranchCheckout.Done("main"), store.get("r1").branchCheckout)
        assertEquals("main", store.get("r1").selectedBranch)
        assertEquals(false, controller.isCheckingOut("r1"))
        flowScope.cancel()
    }

    @Test
    fun aHeldSendBlocksDoubleTapsAndRecordsTheStartedThread() = runTest(UnconfinedTestDispatcher()) {
        val client = DelayedNewTaskClient().apply { holdStart = true }
        val flowScope = CoroutineScope(coroutineContext + Job())
        val controller = NewTaskDraftController(client, store, flowScope)
        val project = client.newTaskCatalog.value.project(NewTaskProjectRef("host-mac-lan", "goat"))!!
        controller.ensureLoaded("r1", project)
        controller.setText("r1", "hello")
        controller.send("r1", project)
        assertTrue(controller.isSending("r1"))
        assertTrue(store.get("r1").submitting)
        // A second tap while the first send is in flight must not start a duplicate thread.
        controller.send("r1", project)
        assertEquals(1, client.startRequests.size)

        client.releaseStart()
        val started = store.get("r1").startResult as NewTaskStartOutcome.Started
        assertEquals("host-mac-lan", started.thread.environmentId)
        assertFalse(store.get("r1").submitting)
        assertFalse(controller.isSending("r1"))
        controller.finishStart("r1")
        assertTrue("r1" !in store.all.value)
        flowScope.cancel()
    }
}
