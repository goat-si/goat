package si.goat.mobile.features.newtask

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.features.threads.newtask.NewTaskDraftController
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.NewTaskLoad

/** Review finding 4: a model load that outlives or loses the screen that started it. */
@OptIn(ExperimentalCoroutinesApi::class)
class NewTaskLoadLifetimeTest {
    private val store = NewTaskFlowStore()

    @Test
    fun aLoadCancelledWithItsScopeIsRequestedAgain() = runTest(UnconfinedTestDispatcher()) {
        val client = DelayedNewTaskClient().apply { holdModels = true }
        val project = client.newTaskCatalog.value.project(NewTaskProjectRef("host-mac-lan", "goat"))!!
        val first = kotlinx.coroutines.CoroutineScope(coroutineContext + Job())
        NewTaskDraftController(client, store, first).ensureLoaded("r1", project)
        first.cancel()
        val second = kotlinx.coroutines.CoroutineScope(coroutineContext + Job())
        NewTaskDraftController(client, store, second).ensureLoaded("r1", project)
        assertEquals(2, client.modelRequests)
        client.releaseModels()
        assertTrue(store.get("r1").models is NewTaskLoad.Loaded)
        second.cancel()
    }

    @Test
    fun aRunningLoadIsNotRequestedTwiceAndAFailedOneIsRetried() = runTest(UnconfinedTestDispatcher()) {
        val client = DelayedNewTaskClient().apply { holdModels = true }
        val project = client.newTaskCatalog.value.project(NewTaskProjectRef("host-mac-lan", "goat"))!!
        val controller = NewTaskDraftController(client, store, this)
        controller.ensureLoaded("r1", project)
        controller.ensureLoaded("r1", project)
        assertEquals(1, client.modelRequests)
        client.releaseModels()
        store.update("r1") { it.copy(models = NewTaskLoad.Failed("offline")) }
        controller.ensureLoaded("r1", project)
        assertEquals(2, client.modelRequests)
        client.releaseModels()
        assertTrue(store.get("r1").models is NewTaskLoad.Loaded)
    }
}
