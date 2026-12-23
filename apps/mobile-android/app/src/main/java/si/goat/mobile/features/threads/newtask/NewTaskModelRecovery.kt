package si.goat.mobile.features.threads.newtask

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.GoatCoreClient

/**
 * Changes once the models a computer sent can be read. The slash commands' version changes earlier in the same frame, when
 * the old models are still listed.
 */
internal object NewTaskModelLists {
    private val changes = MutableStateFlow(0L)
    val version: StateFlow<Long> = changes.asStateFlow()

    fun changed() = changes.update { it + 1 }
}

private const val ASK_AGAIN_MS = 5_000L

/** Whether the draft's machine listed its models and the draft has none of them that can run. */
internal fun NewTaskDraftState.waitsForModel(project: NewTaskProject): Boolean =
    models is NewTaskLoad.Loaded && modelsFor == project.ref && resolveEffectiveSelection(project.ref)?.optionIn(availableModels)?.isUnavailable != false

/**
 * A relayed machine sends its providers only when it is asked. While its draft waits for a model and is on screen, it is asked
 * again, so signing in there turns Send back on.
 */
@Composable
internal fun RelayedModelRecovery(client: GoatCoreClient, state: NewTaskDraftState, project: NewTaskProject?, catalog: NewTaskCatalog) {
    val fleet = catalog.environment(project?.environmentId)?.fleet
    val waits = project != null && fleet != null && fleet.status.selectable && state.waitsForModel(project)
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(client, lifecycle, waits, project?.environmentId, fleet?.transportEnvironmentId) {
        if (!waits || project == null || fleet == null) return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            while (true) {
                client.openNewTaskFleetMachine(fleet.transportEnvironmentId, project.environmentId)
                delay(ASK_AGAIN_MS)
            }
        }
    }
}
