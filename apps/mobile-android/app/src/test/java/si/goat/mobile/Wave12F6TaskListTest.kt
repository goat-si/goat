package si.goat.mobile

import kotlinx.coroutines.*
import kotlinx.coroutines.test.*
import org.junit.*
import org.junit.Assert.*
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.scheduledtasks.ScheduledListController
import si.goat.mobile.features.settings.scheduledtasks.SettingsScheduledTaskEditorViewModel
import si.goat.mobile.features.settings.scheduledtasks.TaskOperation
import si.goat.mobile.features.settings.scheduledtasks.canManageTasks
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.bots.chat.*
import si.goat.mobile.preview.PreviewFixtures
import si.goat.mobile.navigation.GoatRoute

@OptIn(ExperimentalCoroutinesApi::class)
class Wave12F6TaskListTest {
    private val dispatcher = StandardTestDispatcher()
    @Before fun setup() = Dispatchers.setMain(dispatcher)
    @After fun done() = Dispatchers.resetMain()

    @Test fun scopedCreateAndReadOnlyOperation() = runTest(dispatcher) {
        val service = PreviewSettingsSuiteService()
        val snap = (service.loadSnapshot() as M4CResult.Success).value
        val host = snap.environments.first()
        assertTrue(host.canManageTasks)
        assertFalse(host.copy(settingsWrite = false).canManageTasks)
        assertFalse(host.copy(mobileRoutineCrud = false).canManageTasks)
        val editor = SettingsScheduledTaskEditorViewModel(service)
        editor.openNew("env-build")
        advanceUntilIdle()
        assertEquals("env-build", editor.uiState.value.environmentId)
        editor.discardSession()
        editor.openNew("gone")
        advanceUntilIdle()
        assertFalse(editor.uiState.value.canSave)
        val list = ScheduledListController(service, this)
        list.refresh()
        advanceUntilIdle()
        val task = list.state.value.tasks.first()
        val readonly = host.copy(settingsWrite = false)
        assertFalse(list.perform(readonly, task, TaskOperation.DELETE))
        assertFalse(list.perform(host.copy(id = "other"), task, TaskOperation.RUN))
        assertFalse(list.perform(host, list.state.value.tasks.last(), TaskOperation.RUN))
        assertTrue(list.perform(readonly, task, TaskOperation.TOGGLE))
        assertFalse(list.perform(host, task, TaskOperation.TOGGLE))
        advanceUntilIdle()
        assertFalse(list.state.value.tasks.first().enabled)
        assertFalse(list.perform(host, task, TaskOperation.DELETE))
        assertTrue(list.perform(host, list.state.value.tasks.first(), TaskOperation.DELETE))
        advanceUntilIdle()
        assertFalse(list.state.value.tasks.any { it.id == task.id })
    }

    @Test fun rosterTargetsARealBotAndNotASyntheticThread() {
        val member = PreviewFixtures.initialBots.first()
        assertEquals(GoatRoute.GoatBot(member.id, "host-mac-lan"), member.chatRoute())
    }
}
