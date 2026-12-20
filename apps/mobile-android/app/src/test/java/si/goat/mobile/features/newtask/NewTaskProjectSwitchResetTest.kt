package si.goat.mobile.features.newtask

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.UnconfinedTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskModelCatalog
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskStartRequest
import si.goat.mobile.core.models.NewTaskStarted
import si.goat.mobile.preview.PreviewGoatCoreClient
import si.goat.mobile.features.threads.newtask.NewTaskDraftController
import si.goat.mobile.features.threads.newtask.NewTaskFlowStore
import si.goat.mobile.features.threads.newtask.NewTaskLoad
import si.goat.mobile.features.threads.newtask.NewTaskStartOutcome
import si.goat.mobile.features.threads.newtask.defaultSelection
import si.goat.mobile.features.threads.newtask.folderStartLocation
import si.goat.mobile.features.threads.newtask.noProjectStartLocation
import si.goat.mobile.features.threads.newtask.startNewTask

/**
 * Review P1-5: switching a draft from a Git project to No project or a non-Git folder clears
 * the previous project's branches, branch search, default selection, and model availability flags,
 * and never sends a branch name for a non-Git project.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class NewTaskProjectSwitchResetTest {
    private class FlaggedModelsClient(
        private val base: PreviewGoatCoreClient = PreviewGoatCoreClient(),
    ) : GoatCoreClient by base {
        val starts = mutableListOf<NewTaskStartRequest>()
        var failModelsForProject: String? = null

        override suspend fun loadNewTaskModels(environmentId: String, projectId: String): CoreValueResult<NewTaskModelCatalog> {
            if (projectId == failModelsForProject) return CoreValueResult.Failure("offline")
            val result = base.loadNewTaskModels(environmentId, projectId)
            return if (result is CoreValueResult.Success && projectId == "goat") {
                CoreValueResult.Success(
                    result.value.copy(
                        unavailableModelIds = setOf("claude-sonnet-4"),
                        turnedOffModelIds = setOf("gpt-6.3-astra"),
                    ),
                )
            } else {
                result
            }
        }

        override suspend fun startNewTask(request: NewTaskStartRequest): CoreValueResult<NewTaskStarted> {
            starts += request
            return base.startNewTask(request)
        }
    }

    @Test
    fun resetWorkspaceClearsBranchesAndStaleModelFlagsAndNonGitStartSendsNoBranch() = runTest(UnconfinedTestDispatcher()) {
        val store = NewTaskFlowStore()
        val client = FlaggedModelsClient()
        val controller = NewTaskDraftController(client, store, this)
        val gitProject = client.newTaskCatalog.value.project(NewTaskProjectRef("host-mac-lan", "goat"))!!

        controller.ensureLoaded("r1", gitProject)
        controller.searchBranches("r1", gitProject.ref, "main")
        assertTrue(store.get("r1").availableBranches.isNotEmpty())
        assertTrue(store.get("r1").unavailableModelIds.isNotEmpty())
        assertTrue(store.get("r1").turnedOffModelIds.isNotEmpty())

        // Switch from Git project to No project (isGitRepo = false).
        store.resetWorkspace("r1")
        val afterReset = store.get("r1")
        assertEquals(NewTaskLoad.Idle, afterReset.branches)
        assertNull(afterReset.branchesFor)
        assertNull(afterReset.branchSearch)
        assertNull(afterReset.defaultSelection)
        assertTrue(afterReset.unavailableModelIds.isEmpty())
        assertTrue(afterReset.turnedOffModelIds.isEmpty())

        val noProject = noProjectStartLocation("host-mac-lan")
        controller.ensureLoaded("r1", noProject)
        controller.setText("r1", "Start without a repo")
        val outcome = controller.start("r1", noProject)
        assertTrue("Expected Started on No project, got $outcome", outcome is NewTaskStartOutcome.Started)
        assertNull("Non-Git project must not send previous repo's branch", client.starts.single().branch)

        // Even if branches were populated on a draft directly, starting a non-Git folder sends branch = null.
        val folder = folderStartLocation("host-mac-lan", "/tmp/plain")
        controller.ensureLoaded("r2", gitProject)
        controller.ensureLoaded("r2", folder)
        controller.setText("r2", "Start in plain folder")
        val folderOutcome = controller.start("r2", folder)
        assertTrue(folderOutcome is NewTaskStartOutcome.Started)
        assertNull("Non-Git folder must send branch = null", client.starts.last().branch)
    }
}
