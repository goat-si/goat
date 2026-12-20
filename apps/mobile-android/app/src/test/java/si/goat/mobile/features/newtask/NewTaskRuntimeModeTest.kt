package si.goat.mobile.features.newtask

import android.content.Context
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import si.goat.mobile.core.models.NewTaskInteractionMode
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskRuntimeMode
import si.goat.mobile.features.threads.newtask.NewTaskDraftController
import si.goat.mobile.features.threads.newtask.NewTaskDraftState
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.SharedPreferencesNewTaskDraftPersistence

/**
 * Pass 6 N7-205: the draft's Runtime choice is saved with the draft and sent with the start (RN
 * NewTaskDraftScreen.tsx:1323-1324, use-new-task-fleet.ts:222); Plan mode is off, so every start is default.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class NewTaskRuntimeModeTest {
    @Test
    fun theRuntimeChoiceRidesWithBothStartsAndPlanStaysOff() = runTest(UnconfinedTestDispatcher()) {
        val client = FleetClient()
        val store = NewTaskFlowStore()
        val controller = NewTaskDraftController(client, store, this)
        val paired = client.catalog.value.project(NewTaskProjectRef("host-mac-lan", "goat"))!!
        controller.ensureLoaded("r1", paired)
        store.update("r1") { it.copy(text = "Profile", interactionMode = NewTaskInteractionMode.PLAN) }
        controller.setRuntimeMode("r1", NewTaskRuntimeMode.APPROVAL_REQUIRED)
        controller.start("r1", paired)
        assertEquals(NewTaskRuntimeMode.APPROVAL_REQUIRED, client.pairedStarts.single().runtimeMode)
        assertEquals(NewTaskInteractionMode.DEFAULT, client.pairedStarts.single().interactionMode)

        val studio = client.catalog.value.project(NewTaskProjectRef(FleetClient.STUDIO, "goat"))!!
        controller.ensureLoaded("r2", studio)
        store.update("r2") { it.copy(text = "Profile", runtimeMode = NewTaskRuntimeMode.AUTO) }
        controller.start("r2", studio)
        assertEquals(NewTaskRuntimeMode.AUTO, client.fleetStarts.single().runtimeMode)
        assertEquals(NewTaskInteractionMode.DEFAULT, client.fleetStarts.single().interactionMode)
    }

    @Test
    fun theRuntimeChoiceComesBackInANewProcessAndDefaultsToFullAccess() {
        val prefs = ApplicationProvider.getApplicationContext<Context>()
            .getSharedPreferences("new-task-runtime-test", Context.MODE_PRIVATE)
            .also { it.edit().clear().commit() }
        NewTaskFlowStore(SharedPreferencesNewTaskDraftPersistence(prefs))
            .update("r1") { it.copy(project = NewTaskProjectRef("mac", "goat"), text = "x", runtimeMode = NewTaskRuntimeMode.AUTO_ACCEPT_EDITS) }
        assertEquals(NewTaskRuntimeMode.AUTO_ACCEPT_EDITS, NewTaskFlowStore(SharedPreferencesNewTaskDraftPersistence(prefs)).get("r1").runtimeMode)
        assertEquals(NewTaskRuntimeMode.FULL_ACCESS, NewTaskDraftState("r9").runtimeMode)
        assertEquals(NewTaskRuntimeMode.FULL_ACCESS, NewTaskRuntimeMode.fromWire("unknown"))
    }
}
