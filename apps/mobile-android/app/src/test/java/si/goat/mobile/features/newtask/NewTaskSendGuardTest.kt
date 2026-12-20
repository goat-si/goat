package si.goat.mobile.features.newtask

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskModelCatalog
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskStartRequest
import si.goat.mobile.core.models.NewTaskStarted
import si.goat.mobile.preview.PreviewGoatCoreClient
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.features.threads.newtask.NEW_TASK_MAX_ATTACHMENTS
import si.goat.mobile.features.threads.newtask.NewTaskDraftController
import si.goat.mobile.features.threads.newtask.NewTaskDraftState
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.NewTaskStartOutcome
import si.goat.mobile.features.threads.newtask.startNewTask

/** Review finding 8: RN handleStart's guards (NewTaskDraftScreen.tsx:780-877); a blocked send makes no request. */
@OptIn(ExperimentalCoroutinesApi::class)
class NewTaskSendGuardTest {
    private class GuardClient(private val base: PreviewGoatCoreClient = PreviewGoatCoreClient()) : GoatCoreClient by base {
        val starts = mutableListOf<NewTaskStartRequest>()
        var turnedOff = emptySet<String>()
        var unavailable = emptySet<String>()
        val catalog = MutableStateFlow(base.newTaskCatalog.value)
        override val newTaskCatalog: StateFlow<NewTaskCatalog> get() = catalog

        override suspend fun loadNewTaskModels(environmentId: String, projectId: String): CoreValueResult<NewTaskModelCatalog> =
            when (val result = base.loadNewTaskModels(environmentId, projectId)) {
                is CoreValueResult.Success -> CoreValueResult.Success(
                    result.value.copy(unavailableModelIds = unavailable, turnedOffModelIds = turnedOff),
                )
                is CoreValueResult.Failure -> result
            }

        override suspend fun startNewTask(request: NewTaskStartRequest): CoreValueResult<NewTaskStarted> {
            starts += request
            return base.startNewTask(request)
        }
    }

    private suspend fun kotlinx.coroutines.test.TestScope.sendWith(client: GuardClient, edit: (NewTaskDraftState) -> NewTaskDraftState): NewTaskStartOutcome {
        val store = NewTaskFlowStore()
        val controller = NewTaskDraftController(client, store, this)
        val project = client.newTaskCatalog.value.project(NewTaskProjectRef("host-mac-lan", "goat"))!!
        controller.ensureLoaded("r1", project)
        store.update("r1") { edit(it.copy(text = "hello")) }
        return controller.start("r1", project)
    }

    @Test
    fun aModelTurnedOffForTheProjectIsRefusedWithRnsWords() = runTest(UnconfinedTestDispatcher()) {
        val client = GuardClient().apply { turnedOff = setOf("claude-sonnet-4") }
        val outcome = sendWith(client) { it }
        assertEquals(NewTaskStartOutcome.Refused("Model turned off for this project", "Turn it back on from web or desktop, or choose another model."), outcome)
        assertTrue(client.starts.isEmpty())
    }

    @Test
    fun anUnavailableModelIsRefusedAndAnUnknownOneFallsBackToTheDefault() = runTest(UnconfinedTestDispatcher()) {
        val client = GuardClient().apply { unavailable = setOf("claude-sonnet-4") }
        val refused = NewTaskStartOutcome.Refused("Antigravity model unavailable", "Set up Antigravity on web or desktop, or choose another model.")
        assertEquals(refused, sendWith(client) { it })
        assertTrue(client.starts.isEmpty())
        // RN resolveSelectableModelSelection: a selection the host no longer offers gives way to the draft's default.
        val unknown = GuardClient()
        assertTrue(sendWith(unknown) { it.copy(selection = ComposerSelection("gone-model", "Gone")) } is NewTaskStartOutcome.Started)
        assertEquals("claude-sonnet-4", unknown.starts.single().selection.modelId)
    }

    @Test
    fun tooManyAttachmentsAreRefused() = runTest(UnconfinedTestDispatcher()) {
        val client = GuardClient()
        val many = (1..NEW_TASK_MAX_ATTACHMENTS + 1).map { ComposerAttachment("a$it", "f$it.png", AttachmentKind.IMAGE, "1 KB") }
        assertEquals(
            NewTaskStartOutcome.Refused("Too many attachments", "Remove attachments until there are at most 100."),
            sendWith(client) { it.copy(attachments = many) },
        )
        assertTrue(client.starts.isEmpty())
    }

    @Test
    fun aMachineThisDeviceMayNotOperateSendsNothing() = runTest(UnconfinedTestDispatcher()) {
        val client = GuardClient()
        client.catalog.value = client.catalog.value.let { catalog ->
            catalog.copy(environments = catalog.environments.map { it.copy(canOperate = it.environmentId != "host-mac-lan") })
        }
        assertEquals(NewTaskStartOutcome.Ignored, sendWith(client) { it })
        assertTrue(client.starts.isEmpty())
    }

    @Test
    fun anAllowedSendStillGoesOut() = runTest(UnconfinedTestDispatcher()) {
        val client = GuardClient()
        assertTrue(sendWith(client) { it } is NewTaskStartOutcome.Started)
        assertEquals(1, client.starts.size)
    }
}
