package si.goat.mobile.features.newtask

import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import si.goat.mobile.core.models.NewTaskBranch
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.features.threads.newtask.BranchPick
import si.goat.mobile.features.threads.newtask.NewTaskDraftController
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.planNewTaskBranchPick

/** Pass 6 N7-203: a fleet machine keeps its checkout (use-new-task-fleet.ts:227-229, NewTaskContextPickerScreens.tsx:372-425). */
class NewTaskFleetBranchTest {
    private val store = NewTaskFlowStore()
    private val main = NewTaskBranch("main", isDefault = true)
    private val current = NewTaskBranch("goat2", current = true)

    @Test
    fun aLocalFleetStartSendsNoBranchUnlessItRunsInAWorktree() = runTest(UnconfinedTestDispatcher()) {
        val client = FleetClient()
        val controller = NewTaskDraftController(client, store, this)
        val project = client.catalog.value.project(NewTaskProjectRef(FleetClient.STUDIO, "goat"))!!
        controller.ensureLoaded("r1", project)
        store.update("r1") { it.copy(text = "Profile", selectedBranch = "main") }
        controller.start("r1", project)
        assertNull(client.fleetStarts.last().branch)
        // An existing worktree runs as it is, on its branch (each start uses its own draft since Started is non-reentrant).
        controller.ensureLoaded("r2", project)
        store.update("r2") { it.copy(text = "Profile", selectedBranch = "main", worktreePath = "/Users/studio/.goat2/worktrees/goat/x") }
        controller.start("r2", project)
        assertEquals("main", client.fleetStarts.last().branch)
        controller.ensureLoaded("r3", project)
        store.update("r3") { it.copy(text = "Profile", selectedBranch = "main", workspaceMode = NewTaskWorkspaceMode.WORKTREE, worktreePath = null) }
        controller.start("r3", project)
        assertEquals("main", client.fleetStarts.last().branch)
    }

    @Test
    fun aBranchPickOnAFleetMachineNeverChecksOut() {
        val catalog = FleetClient().catalog.value
        val studio = catalog.project(NewTaskProjectRef(FleetClient.STUDIO, "goat"))!!
        assertEquals(BranchPick.FleetStaysOnBranch("Studio 2"), planNewTaskBranchPick(catalog, studio, main, NewTaskWorkspaceMode.LOCAL))
        assertEquals(BranchPick.Select, planNewTaskBranchPick(catalog, studio, current, NewTaskWorkspaceMode.LOCAL))
        assertEquals(BranchPick.Select, planNewTaskBranchPick(catalog, studio, main, NewTaskWorkspaceMode.WORKTREE))
    }

    @Test
    fun aPairedCheckoutNeedsSourceControlWriteRights() {
        val catalog = FleetClient().catalog.value
        val mac = catalog.project(NewTaskProjectRef("host-mac-lan", "goat"))!!
        assertEquals(BranchPick.Checkout, planNewTaskBranchPick(catalog, mac, main, NewTaskWorkspaceMode.LOCAL))
        val readOnly = catalog.copy(environments = catalog.environments.map { it.copy(canWriteSourceControl = false) })
        assertEquals(BranchPick.NotAllowed, planNewTaskBranchPick(readOnly, mac, main, NewTaskWorkspaceMode.LOCAL))
        // Picking the current branch or a worktree base writes nothing.
        assertEquals(BranchPick.Select, planNewTaskBranchPick(readOnly, mac, current, NewTaskWorkspaceMode.LOCAL))
        assertEquals(BranchPick.Select, planNewTaskBranchPick(readOnly, mac, main, NewTaskWorkspaceMode.WORKTREE))
    }
}
