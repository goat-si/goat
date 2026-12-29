package si.goat.mobile.features.newtask

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.features.threads.newtask.NewTaskDraftController
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.NewTaskLoad
import si.goat.mobile.features.threads.newtask.NewTaskStartOutcome
import si.goat.mobile.features.threads.newtask.noProjectStartLocation

/** The draft's host work against the preview and the unattached clients. */
@OptIn(ExperimentalCoroutinesApi::class)
class NewTaskDraftControllerTest {
    private val store = NewTaskFlowStore()

    private fun previewProject(client: PreviewGoatCoreClient, id: String = "goat") =
        client.newTaskCatalog.value.project(NewTaskProjectRef("host-mac-lan", id))!!

    @Test
    fun anEmptyDraftOrAWorktreeWithoutABaseBranchDoesNotSend() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val controller = NewTaskDraftController(client, store, this)
        val project = previewProject(client)
        controller.ensureLoaded("r1", project)
        assertEquals(NewTaskStartOutcome.Ignored, controller.start("r1", project))
        controller.setText("r1", "hi")
        store.update("r1") { it.copy(branches = NewTaskLoad.Loaded(emptyList()), workspaceMode = NewTaskWorkspaceMode.WORKTREE) }
        assertEquals(NewTaskStartOutcome.Ignored, controller.start("r1", project))
    }

    @Test
    fun withoutTheLiveCoreTheDraftKeepsItsTextAndSaysWhy() = runTest(UnconfinedTestDispatcher()) {
        val client = UnboundGoatCoreClient()
        val controller = NewTaskDraftController(client, store, this)
        assertEquals(NewTaskCatalog.NotAttached, client.newTaskCatalog.value)
        val project = noProjectStartLocation("env-1")
        controller.ensureLoaded("r1", project)
        assertTrue(store.get("r1").models is NewTaskLoad.Failed)
        val staleSelection = si.goat.mobile.features.threads.ComposerSelection()
        store.update("r1") { it.copy(selection = staleSelection, text = "hello") }
        assertEquals(NewTaskStartOutcome.Ignored, controller.start("r1", project))
        val loadedModel = ComposerModelOption(staleSelection.modelId, "Model", "Acme", emptyList(), emptyList())
        store.update("r1") {
            it.copy(
                models = NewTaskLoad.Loaded(listOf(loadedModel)),
                modelsFor = project.ref,
                selection = staleSelection,
                text = "hello",
            )
        }
        val refused = controller.start("r1", project) as NewTaskStartOutcome.Refused
        assertEquals("Could not queue task", refused.title)
        assertEquals(UnboundGoatCoreClient.DEFAULT_UNBOUND_REASON, refused.message)
        assertEquals("hello", store.get("r1").text)
        assertEquals(false, store.get("r1").submitting)
    }

    @Test
    fun aLocalDraftChecksOutTheChosenBranchAndAWorktreeOnlyRemembersIt() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val controller = NewTaskDraftController(client, store, this)
        val project = previewProject(client)
        controller.ensureLoaded("r1", project)
        val main = store.get("r1").availableBranches.first { it.name == "main" }
        assertNull(controller.selectBranch("r1", project, main))
        assertEquals("main", store.get("r1").selectedBranch)
        controller.loadBranches("r1", project.ref)
        assertEquals("main", store.get("r1").availableBranches.first { it.current }.name)
        controller.setWorkspaceMode("r1", NewTaskWorkspaceMode.WORKTREE)
        assertEquals("main", store.get("r1").selectedBranch)
        controller.setWorkspaceMode("r1", NewTaskWorkspaceMode.LOCAL)
        assertNull(store.get("r1").selectedBranch)
    }
}
