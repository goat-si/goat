package si.goat.mobile.features.threads.list

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.threads.newtask.NewTaskDraftState
import si.goat.mobile.features.threads.newtask.rememberNewTaskPendingDrafts

/** The saved new-task drafts that match the machine, project and search the list is showing. */
@Composable
internal fun rememberFilteredNewTaskDrafts(coreClient: GoatCoreClient, state: ThreadsUiState): List<NewTaskDraftState> {
    val drafts = rememberNewTaskPendingDrafts(coreClient)
    val catalog by coreClient.newTaskCatalog.collectAsStateWithLifecycle()
    return remember(drafts, catalog, state.selectedMachineId, state.selectedProjectKey, state.searchQuery, state.projectGrouping) {
        filterNewTaskDrafts(drafts, catalog, state.selectedMachineId, state.selectedProjectKey, state.searchQuery, state.projectGrouping)
    }
}
