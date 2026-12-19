package si.goat.mobile.features.newtask

import org.junit.Assert.assertEquals
import org.junit.Test
import si.goat.mobile.core.ComposerSelection
import si.goat.mobile.core.NewTaskBranch
import si.goat.mobile.core.NewTaskCatalog
import si.goat.mobile.core.NewTaskConnectionPhase
import si.goat.mobile.core.NewTaskEnvironment
import si.goat.mobile.core.NewTaskFleetMachine
import si.goat.mobile.core.NewTaskFleetStatus
import si.goat.mobile.core.NewTaskProject
import si.goat.mobile.core.NewTaskWorkspaceMode

/** Pass 6 N7-201: the draft's Send follows RN canSend (ThreadComposer.tsx:433-444) and the draft's block reason. */
class NewTaskSendGateTest {
    private val project = NewTaskProject("mac", "goat", "goat", "/src/goat")
    private val mac = NewTaskEnvironment("mac", "Mac", NewTaskConnectionPhase.CONNECTED)
    private val ready = NewTaskDraftState(
        requestId = "r1",
        text = "hello",
        selection = ComposerSelection(),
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
        assertEquals(NewTaskSendGate(false, null), gate(ready, mac.copy(canOperate = false), studio, on = onStudio))
        assertEquals(NewTaskSendGate(true, null), gate(ready, mac, studio, on = onStudio))
    }

    @Test
    fun noModelYetOrAnUnavailableOneDisablesSend() {
        assertEquals(NewTaskSendGate(false, null), gate(ready.copy(selection = null)))
        assertEquals(NewTaskSendGate(true, null), gate(ready.copy(selection = null, defaultSelection = ComposerSelection())))
        assertEquals(NewTaskSendGate(false, null), gate(ready.copy(unavailableModelIds = setOf(ComposerSelection().modelId))))
    }
}
