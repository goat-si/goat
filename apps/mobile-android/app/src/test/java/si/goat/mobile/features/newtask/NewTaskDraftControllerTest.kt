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
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskModelCatalog
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.core.rpc.UnboundGoatCoreClient
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.features.threads.newtask.LinkedModelResolution
import si.goat.mobile.features.threads.newtask.NewTaskDraftController
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.NewTaskLoad
import si.goat.mobile.features.threads.newtask.NewTaskStartOutcome
import si.goat.mobile.features.threads.newtask.PendingPromptNotice
import si.goat.mobile.features.threads.newtask.defaultSelection
import si.goat.mobile.features.threads.newtask.noProjectStartLocation
import si.goat.mobile.features.threads.newtask.resolveEffectiveSelection
import si.goat.mobile.features.threads.newtask.resolveLinkedModel

/** The draft's host work against the preview and the unattached clients. */
@OptIn(ExperimentalCoroutinesApi::class)
class NewTaskDraftControllerTest {
    private val store = NewTaskFlowStore()

    private fun previewProject(client: PreviewGoatCoreClient, id: String = "goat") =
        client.newTaskCatalog.value.project(NewTaskProjectRef("host-mac-lan", id))!!

    @Test
    fun aProjectLoadsItsModelsAndBranchesAndPicksTheDefaultModel() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val controller = NewTaskDraftController(client, store, this)
        controller.ensureLoaded("r1", previewProject(client))
        val state = store.get("r1")
        assertEquals("claude-sonnet-4", state.selection?.modelId)
        assertEquals(3, state.availableModels.size)
        assertEquals("goat2", state.effectiveBranch)
    }

    @Test
    fun sendingCreatesTheThreadOnTheDraftsMachineAndClearsTheDraft() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val controller = NewTaskDraftController(client, store, this)
        val project = previewProject(client)
        controller.ensureLoaded("r1", project)
        controller.setText("r1", "  Port the draft screen  ")
        val outcome = controller.start("r1", project) as NewTaskStartOutcome.Started
        assertEquals("host-mac-lan", outcome.thread.environmentId)
        val created = client.workspace.value.threads.first { it.id == outcome.thread.threadId }
        assertEquals("Port the draft screen", created.title)
        assertEquals("host-mac-lan", created.environmentId)
        assertEquals(outcome, store.get("r1").startResult)
        controller.finishStart("r1")
        assertTrue("r1" !in store.all.value)
    }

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

    @Test
    fun aLinkedModelIsUsedWhenOfferedAndTheNoticeSaysWhenItIsNot() = runTest(UnconfinedTestDispatcher()) {
        val client = PreviewGoatCoreClient()
        val controller = NewTaskDraftController(client, store, this)
        store.prefill("r1", "Hi", PendingPromptNotice(hiddenCharacters = 0, provider = "openai", model = "GPT-6.3 Astra"))
        controller.ensureLoaded("r1", previewProject(client))
        assertEquals("gpt-6.3-astra", store.get("r1").selection?.modelId)
        assertEquals(PendingPromptNotice(0, modelUnavailable = false), store.get("r1").pendingNotice)
        store.prefill("r2", "Hi", PendingPromptNotice(hiddenCharacters = 1, provider = "mistral"))
        controller.ensureLoaded("r2", previewProject(client))
        assertEquals("claude-sonnet-4", store.get("r2").selection?.modelId)
        assertTrue(store.get("r2").pendingNotice!!.modelUnavailable)
        assertTrue(store.get("r2").pendingNotice!!.isReady)
    }

    @Test
    fun linkedModelsResolveByProviderThenName() {
        val models = listOf(
            ComposerModelOption("a1", "Alpha", "Acme", listOf("High"), listOf("Code")),
            ComposerModelOption("a2", "Beta", "Acme", emptyList(), emptyList()),
        )
        assertEquals(LinkedModelResolution(models[1].defaultSelection(), exact = true), resolveLinkedModel(models, "acme", "beta"))
        assertEquals(LinkedModelResolution(models[0].defaultSelection(), exact = true), resolveLinkedModel(models, "acme", null))
        assertEquals(false, resolveLinkedModel(models, "acme", "gamma").exact)
        assertEquals(LinkedModelResolution(null, exact = false), resolveLinkedModel(models, "other", null))
        assertEquals("High", models[0].defaultSelection().effort)
    }

    @Test
    fun blankDefaultSelectionFallsBackToFirstOfferedModel() = runTest(UnconfinedTestDispatcher()) {
        val base = PreviewGoatCoreClient()
        val blankDefaultClient = object : GoatCoreClient by base {
            override suspend fun loadNewTaskModels(environmentId: String, projectId: String): CoreValueResult<NewTaskModelCatalog> {
                val res = base.loadNewTaskModels(environmentId, projectId) as CoreValueResult.Success
                return CoreValueResult.Success(res.value.copy(defaultSelection = ComposerSelection()))
            }
        }
        val controller = NewTaskDraftController(blankDefaultClient, store, this)
        val project = previewProject(base)
        controller.ensureLoaded("r-blank", project)
        val state = store.get("r-blank")
        assertEquals("claude-sonnet-4", state.resolveEffectiveSelection(project.ref)?.modelId)
    }
}
