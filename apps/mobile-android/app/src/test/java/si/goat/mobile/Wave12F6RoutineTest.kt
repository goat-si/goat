package si.goat.mobile

import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import org.junit.*
import org.junit.Assert.*
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskRuntimeMode
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskSchedule
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.bots.chat.*

@OptIn(ExperimentalCoroutinesApi::class)
class Wave12F6RoutineTest {
    private val dispatcher = StandardTestDispatcher()
    @Before fun setup() = Dispatchers.setMain(dispatcher)
    @After fun done() = Dispatchers.resetMain()

    @Test fun checkInIsBoundToThisBotAndVisibleInSettingsUntilConfirmedDeletion() = runTest(dispatcher) {
        val client = PreviewGoatCoreClient()
        val bot = client.goatBotFull("bot-android", "host-mac-lan")
        val vm = GoatBotFullViewModel(bot)
        vm.load()
        advanceUntilIdle()
        val controller = vm.routineEdits
        val before = vm.uiState.value.snapshot!!
        val context = before.routineContext!!
        assertTrue(before.canCheckIn)
        assertFalse(controller.createCheckIn("24:30", setOf(1)))
        assertFalse(controller.createCheckIn("09:00", emptySet()))
        assertTrue(controller.createCheckIn("08:05", setOf(5,1)))
        assertFalse(controller.createCheckIn("08:05", setOf(5,1)))
        advanceUntilIdle()
        val snapshot = vm.uiState.value.snapshot!!
        assertFalse(snapshot.canCheckIn)
        val routine = snapshot.routines.single { it.id == "goat-bot-check-in:" + context.threadId }
        val catalog = (client.settingsSuite.loadScheduledTaskEditorData() as M4CResult.Success).value
        val saved = catalog.tasks.single { it.id == routine.id }
        assertEquals(context.threadId, saved.threadId)
        assertEquals("important_updates", saved.notificationPolicy)
        assertEquals(ScheduledTaskRuntimeMode.APPROVAL_REQUIRED, saved.runtimeMode)
        assertEquals(ScheduledTaskSchedule.FixedTime("08:05", listOf(1,5)), saved.schedule)
        assertFalse(controller.confirmDelete(routine))
        controller.requestDelete(routine)
        assertFalse(controller.confirmDelete(routine.copy(id = "wrong")))
        assertTrue(controller.confirmDelete(routine))
        assertFalse(controller.confirmDelete(routine))
        advanceUntilIdle()
        assertTrue(vm.uiState.value.snapshot!!.canCheckIn)
        assertFalse((client.settingsSuite.loadScheduledTaskEditorData() as M4CResult.Success).value.tasks.any { it.id == routine.id })
    }

    @Test fun readOnlyOlderAndUnboundHostsDoNotGainStructuralWrites() {
        val preview = GoatBotFullFixtures.snapshot()
        val access = preview.routineContext!!
        assertTrue(access.canManage)
        assertFalse(preview.copy(routineContext = access.copy(canWrite = false)).canCheckIn)
        assertFalse(preview.copy(routineContext = access.copy(mobileRoutineCrud = false)).canCheckIn)
        assertFalse(preview.copy(routineContext = null).canCheckIn)
        assertFalse(preview.copy(isOnline = false).canCheckIn)
        assertTrue(preview.copy(routineContext = access.copy(goat2 = false, mobileRoutineCrud = false)).canCheckIn)
    }
}
