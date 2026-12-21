package si.goat.mobile.features.newtask

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskStartRequest
import si.goat.mobile.core.models.NewTaskStarted
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.newtask.NewTaskDraftController
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.NewTaskStartOutcome
import si.goat.mobile.features.threads.newtask.newTaskSendGate
import si.goat.mobile.features.threads.newtask.startNewTask

/**
 * Review P1-8: send races.
 * (a) Once Started is recorded (before finishStart), Send is disabled in the gate and start()/send() reject a second call.
 * (b) On a non-immediate dispatcher, two taps to send() before the coroutine runs only launch one startNewTask.
 * (c) A throw from startNewTask or rememberNewTaskExecutionMachine clears submitting in a finally block.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class NewTaskSendRaceTest {
    @Test
    fun aStartedDraftRejectsSecondSendBeforeFinishStart() = runTest(UnconfinedTestDispatcher()) {
        val store = NewTaskFlowStore()
        val client = DelayedNewTaskClient()
        val controller = NewTaskDraftController(client, store, this)
        val project = client.newTaskCatalog.value.project(NewTaskProjectRef("host-mac-lan", "goat"))!!
        controller.ensureLoaded("r1", project)
        controller.setText("r1", "Create once")

        val first = controller.start("r1", project)
        assertTrue(first is NewTaskStartOutcome.Started)
        assertFalse(
            "Send gate must stay disabled once Started is recorded",
            newTaskSendGate(store.get("r1"), project, client.newTaskCatalog.value).allowed,
        )
        assertEquals(NewTaskStartOutcome.Ignored, controller.start("r1", project))
        controller.send("r1", project)
        assertEquals(1, client.startRequests.size)
    }

    @Test
    fun doubleTapOnNonImmediateDispatcherStartsOnlyOnce() = runTest(StandardTestDispatcher()) {
        val store = NewTaskFlowStore()
        val client = DelayedNewTaskClient()
        val flowScope = CoroutineScope(coroutineContext + Job())
        val controller = NewTaskDraftController(client, store, flowScope)
        val project = client.newTaskCatalog.value.project(NewTaskProjectRef("host-mac-lan", "goat"))!!
        controller.ensureLoaded("r1", project)
        advanceUntilIdle()
        controller.setText("r1", "Only one thread")

        // Two taps before the non-immediate dispatcher executes the first coroutine.
        controller.send("r1", project)
        controller.send("r1", project)
        advanceUntilIdle()

        assertEquals(1, client.startRequests.size)
        flowScope.cancel()
    }

    @Test
    fun throwingStartOrRememberExecutionMachineClearsSubmitting() = runTest(UnconfinedTestDispatcher()) {
        val throwingLocal = object : GoatCoreClient by PreviewGoatCoreClient() {
            override suspend fun startNewTask(request: NewTaskStartRequest): CoreValueResult<NewTaskStarted> {
                throw IllegalStateException("host crashed")
            }
        }
        val localStore = NewTaskFlowStore()
        val localController = NewTaskDraftController(throwingLocal, localStore, this)
        val localProject = throwingLocal.newTaskCatalog.value.project(NewTaskProjectRef("host-mac-lan", "goat"))!!
        localController.ensureLoaded("r1", localProject)
        localController.setText("r1", "Crash test")
        val localError = runCatching { localController.start("r1", localProject) }.exceptionOrNull()
        assertTrue(localError is IllegalStateException)
        assertFalse("submitting must be cleared when startNewTask throws", localStore.get("r1").submitting)

        val throwingFleet = object : GoatCoreClient by FleetClient() {
            override suspend fun rememberNewTaskExecutionMachine(hostEnvironmentId: String, machineEnvironmentId: String): CoreActionResult {
                throw IllegalStateException("prefs write failed")
            }
        }
        val fleetStore = NewTaskFlowStore()
        val fleetController = NewTaskDraftController(throwingFleet, fleetStore, this)
        val studioProject = throwingFleet.newTaskCatalog.value.project(NewTaskProjectRef(FleetClient.STUDIO, "goat"))!!
        fleetController.ensureLoaded("r2", studioProject)
        fleetController.setText("r2", "Fleet crash test")
        val fleetError = runCatching { fleetController.start("r2", studioProject) }.exceptionOrNull()
        assertTrue(fleetError is IllegalStateException)
        assertFalse("submitting must be cleared when rememberNewTaskExecutionMachine throws", fleetStore.get("r2").submitting)
    }
}
