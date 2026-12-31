package si.goat.mobile

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceUntilIdle
import kotlinx.coroutines.test.resetMain
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.coroutines.test.setMain
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Before
import org.junit.Test
import si.goat.mobile.features.bots.chat.GoatBotDraftAttachment
import si.goat.mobile.features.bots.chat.GoatBotFullFixtures
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotFullViewModel
import si.goat.mobile.features.bots.chat.PreviewGoatBotFullService
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.PreviewSettingsSuiteService
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskEditorCatalog
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskRecord
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskUpsertRequest
import si.goat.mobile.features.settings.scheduledtasks.SettingsScheduledTaskEditorViewModel
import si.goat.mobile.features.settings.SettingsSuiteService

/** C-Gate round 1 and 2 fixes: stale scheduled-task loads and attachments staged while a send runs. */
@OptIn(ExperimentalCoroutinesApi::class)
class Wave12F2ReviewFixesTest {
    private val dispatcher = StandardTestDispatcher()

    @Before
    fun setUp() = Dispatchers.setMain(dispatcher)

    @After
    fun tearDown() = Dispatchers.resetMain()

    /** Answers each editor load only when the test completes its gate, in any order. */
    private class GatedEditorService(private val delegate: SettingsSuiteService = PreviewSettingsSuiteService()) :
        SettingsSuiteService by delegate {
        val gates = mutableListOf<CompletableDeferred<Unit>>()
        override suspend fun loadScheduledTaskEditorData(): M4CResult<ScheduledTaskEditorCatalog> {
            val gate = CompletableDeferred<Unit>().also { gates += it }
            gate.await()
            return delegate.loadScheduledTaskEditorData()
        }
    }

    @Test
    fun aLateLoadOfAnEarlierTaskNeverReplacesTheTaskOpenNow() = runTest(dispatcher) {
        val service = GatedEditorService()
        val vm = SettingsScheduledTaskEditorViewModel(service)
        vm.openEdit("task-daily-checks")
        runCurrent()
        vm.openEdit("task-webhook-triage")
        runCurrent()
        assertEquals(2, service.gates.size)

        service.gates[1].complete(Unit)
        advanceUntilIdle()
        assertEquals("task-webhook-triage", vm.uiState.value.draft?.task?.id)

        service.gates[0].complete(Unit)
        advanceUntilIdle()
        assertEquals("task-webhook-triage", vm.uiState.value.editingTaskId)
        assertEquals("task-webhook-triage", vm.uiState.value.draft?.task?.id)

        // Opening a new task after an edit drops the edit's late answer too.
        vm.openEdit("task-daily-checks")
        runCurrent()
        vm.openNew()
        runCurrent()
        service.gates[3].complete(Unit)
        advanceUntilIdle()
        service.gates[2].complete(Unit)
        advanceUntilIdle()
        assertEquals(null, vm.uiState.value.draft?.task?.id)
    }

    @Test
    fun aFinishedSendRemovesOnlyTheAttachmentsItCarried() = runTest(dispatcher) {
        val upload = CompletableDeferred<Unit>()
        val delegate = PreviewGoatBotFullService(initial = GoatBotFullFixtures.snapshot(0L), clock = { 0L })
        val service = object : GoatBotFullService by delegate {
            override suspend fun uploadAttachments(attachments: List<GoatBotDraftAttachment>): M4CResult<List<GoatBotDraftAttachment>> {
                upload.await()
                return delegate.uploadAttachments(attachments)
            }
        }
        val vm = GoatBotFullViewModel(service = service, clock = { 0L })
        vm.load()
        advanceUntilIdle()
        val a = GoatBotDraftAttachment("a", "a.png", "image/png", 10, uriString = "content://media/a")
        val b = GoatBotDraftAttachment("b", "b.pdf", "application/pdf", 20, uriString = "content://docs/b")
        vm.addAttachments(listOf(a))
        vm.updateComposer("Here is the screenshot")
        vm.send()
        runCurrent()
        vm.removeAttachment(a.id)
        assertEquals(listOf(a), vm.uiState.value.attachments)
        vm.addAttachments(listOf(b))
        upload.complete(Unit)
        advanceUntilIdle()
        assertEquals(listOf("b"), vm.uiState.value.attachments.map { it.id })
    }

    /** Records every write and lets a test fail or delay the editor loads one by one. */
    private class ScriptedEditorService(private val delegate: SettingsSuiteService = PreviewSettingsSuiteService()) :
        SettingsSuiteService by delegate {
        val gates = mutableListOf<CompletableDeferred<Boolean>>()
        val writes = mutableListOf<String>()
        var gateLoads = false
        override suspend fun loadScheduledTaskEditorData(): M4CResult<ScheduledTaskEditorCatalog> {
            if (gateLoads) {
                val gate = CompletableDeferred<Boolean>().also { gates += it }
                if (!gate.await()) return M4CResult.Failure(M4CServiceError.Offline("host unreachable"))
            }
            return delegate.loadScheduledTaskEditorData()
        }
        override suspend fun upsertScheduledTask(environmentId: String, input: ScheduledTaskUpsertRequest): M4CResult<ScheduledTaskRecord> {
            writes += "save:" + input.id
            return delegate.upsertScheduledTask(environmentId, input)
        }
        override suspend fun runScheduledTaskNow(environmentId: String, taskId: String): M4CResult<Unit> {
            writes += "run:$taskId"
            return delegate.runScheduledTaskNow(environmentId, taskId)
        }
        override suspend fun deleteScheduledTask(environmentId: String, taskId: String): M4CResult<Unit> {
            writes += "delete:$taskId"
            return delegate.deleteScheduledTask(environmentId, taskId)
        }
        override suspend fun rotateScheduledTaskWebhookToken(environmentId: String, taskId: String): M4CResult<ScheduledTaskRecord> {
            writes += "rotate:$taskId"
            return delegate.rotateScheduledTaskWebhookToken(environmentId, taskId)
        }
    }

    private fun SettingsScheduledTaskEditorViewModel.tryEveryWrite() {
        save()
        runNow()
        requestDelete()
        confirmDelete()
        confirmRotateWebhook()
    }

    @Test
    fun afterSystemBackOpeningAnotherTaskNeverShowsOrActsOnThePreviousOne() = runTest(dispatcher) {
        val service = ScriptedEditorService()
        val vm = SettingsScheduledTaskEditorViewModel(service)
        vm.openEdit("task-daily-checks")
        advanceUntilIdle()
        assertEquals("task-daily-checks", vm.uiState.value.draft?.task?.id)

        // System Back with no edits leaves the shared model as it was (no discardSession), then B opens slowly.
        service.gateLoads = true
        vm.openEdit("task-webhook-triage")
        runCurrent()
        assertEquals("task-webhook-triage", vm.uiState.value.editingTaskId)
        assertEquals(null, vm.uiState.value.draft)
        vm.tryEveryWrite()
        advanceUntilIdle()
        assertEquals(emptyList<String>(), service.writes)

        // B fails: still nothing of A to show or act on.
        service.gates.single().complete(false)
        advanceUntilIdle()
        assertEquals(null, vm.uiState.value.draft)
        vm.tryEveryWrite()
        advanceUntilIdle()
        assertEquals(emptyList<String>(), service.writes)
    }

    @Test
    fun discardingANewSessionDropsItsPendingLoad() = runTest(dispatcher) {
        val service = ScriptedEditorService().apply { gateLoads = true }
        val vm = SettingsScheduledTaskEditorViewModel(service)
        vm.openNew()
        runCurrent()
        vm.discardSession()
        service.gates.single().complete(true)
        advanceUntilIdle()
        assertEquals(null, vm.uiState.value.draft)
    }
}
