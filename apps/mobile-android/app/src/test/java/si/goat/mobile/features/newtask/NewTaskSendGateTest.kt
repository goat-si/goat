package si.goat.mobile.features.newtask

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.models.NewTaskBranch
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskFleetMachine
import si.goat.mobile.core.models.NewTaskFleetStatus
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.features.threads.newtask.NewTaskDraftState
import si.goat.mobile.features.threads.newtask.NewTaskLoad
import si.goat.mobile.features.threads.newtask.NewTaskSendGate
import si.goat.mobile.features.threads.newtask.defaultSelection
import si.goat.mobile.features.threads.newtask.newTaskSendGate

/** Pass 6 N7-201: the draft's Send follows RN canSend (ThreadComposer.tsx:433-444) and the draft's block reason. */
class NewTaskSendGateTest {
    private val project = NewTaskProject("mac", "goat", "goat", "/src/goat")
    private val mac = NewTaskEnvironment("mac", "Mac", NewTaskConnectionPhase.CONNECTED)
    private val defaultModel = ComposerModelOption("claude-sonnet-4", "Claude Sonnet 4", "Anthropic", listOf("High"), listOf("Code"))
    private val defaultSelection = defaultModel.defaultSelection()
    private val ready = NewTaskDraftState(
        requestId = "r1",
        text = "hello",
        selection = defaultSelection,
        models = NewTaskLoad.Loaded(listOf(defaultModel)),
        modelsFor = project.ref,
        branches = NewTaskLoad.Loaded(listOf(NewTaskBranch("main", current = true, isDefault = true))),
    )

    private fun gate(state: NewTaskDraftState = ready, vararg environments: NewTaskEnvironment = arrayOf(mac), on: NewTaskProject = project) =
        newTaskSendGate(state, on, NewTaskCatalog(attached = true, environments = environments.toList()))

    @Test
    fun aReadyDraftMaySend() = assertEquals(NewTaskSendGate(allowed = true, reason = null), gate())

    @Test
    fun aWorktreeWithoutABaseBranchSaysWhy() {
        val noBranch = ready.copy(workspaceMode = NewTaskWorkspaceMode.WORKTREE, branches = NewTaskLoad.Failed("no git"))
        assertEquals(NewTaskSendGate(false, "Choose a base branch before creating a worktree."), gate(noBranch))
        assertEquals(NewTaskSendGate(false, "Starting the thread…"), gate(ready.copy(submitting = true)))
    }

    @Test
    fun aConnectedMachineThisDeviceMayNotOperateDisablesSendWithoutText() {
        assertEquals(NewTaskSendGate(false, null), gate(ready, mac.copy(canOperate = false)))
        // RN: an offline machine still queues, whatever its scopes.
        assertEquals(NewTaskSendGate(true, null), gate(ready, mac.copy(canOperate = false, phase = NewTaskConnectionPhase.OFFLINE)))
    }

    @Test
    fun aFleetMachineUsesItsRelayingHostsScopes() {
        val studio = NewTaskEnvironment("studio", "Studio", NewTaskConnectionPhase.CONNECTED, fleet = NewTaskFleetMachine("mac", NewTaskFleetStatus.ONLINE))
        val onStudio = project.copy(environmentId = "studio")
        val studioReady = ready.copy(modelsFor = onStudio.ref)
        assertEquals(NewTaskSendGate(false, null), gate(studioReady, mac.copy(canOperate = false), studio, on = onStudio))
        assertEquals(NewTaskSendGate(true, null), gate(studioReady, mac, studio, on = onStudio))
    }

    @Test
    fun noModelYetOrAnUnavailableOneDisablesSend() {
        assertEquals(NewTaskSendGate(false, null), gate(ready.copy(selection = null)))
        assertEquals(NewTaskSendGate(true, null), gate(ready.copy(selection = null, defaultSelection = defaultSelection)))
        assertEquals(NewTaskSendGate(false, null), gate(ready.copy(unavailableModelIds = setOf(defaultSelection.modelId))))
        // N14-101: unresolved models (Idle/Loading/Failed) or models from another project disable Send even with a prior selection.
        assertEquals(NewTaskSendGate(false, null), gate(ready.copy(models = NewTaskLoad.Idle)))
        assertEquals(NewTaskSendGate(false, null), gate(ready.copy(models = NewTaskLoad.Loading)))
        assertEquals(NewTaskSendGate(false, null), gate(ready.copy(models = NewTaskLoad.Failed("offline"))))
    }

    @Test
    fun turnedOffModelsAndDroppedSelectionsFollowEffectiveSelection() {
        val offered = ComposerModelOption("gpt-6.3-astra", "GPT-6.3 Astra", "OpenAI", listOf("High"), listOf("Standard"))
        val astra = ComposerSelection("gpt-6.3-astra", "GPT-6.3 Astra")
        val gone = ComposerSelection("removed-model", "Removed")

        // Turned-off model on a connected host disables Send, matching controller.start().
        assertEquals(NewTaskSendGate(false, null), gate(ready.copy(turnedOffModelIds = setOf(defaultSelection.modelId))))

        // A selection no longer offered by loaded models falls back to defaultSelection (or disables when none).
        val loadedOnlyAstra = ready.copy(models = NewTaskLoad.Loaded(listOf(offered)), selection = gone, defaultSelection = null)
        assertEquals(NewTaskSendGate(false, null), gate(loadedOnlyAstra))

        val fallbackToTurnedOff = loadedOnlyAstra.copy(defaultSelection = astra, turnedOffModelIds = setOf(astra.modelId))
        assertEquals(NewTaskSendGate(false, null), gate(fallbackToTurnedOff))

        val fallbackToAvailable = loadedOnlyAstra.copy(defaultSelection = astra, unavailableModelIds = setOf(gone.modelId))
        assertEquals(NewTaskSendGate(true, null), gate(fallbackToAvailable))
    }
}
