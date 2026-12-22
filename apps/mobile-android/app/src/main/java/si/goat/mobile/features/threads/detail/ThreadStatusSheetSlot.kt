package si.goat.mobile.features.threads.detail

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import si.goat.mobile.core.models.GoatCoreClient

private data class ThreadStatusSheetSlice(
    val snapshot: ThreadSessionStatusSnapshot?,
    val followUpBehavior: ComposerDispatchMode,
    val canSteerActiveTurn: Boolean,
)

private fun ThreadUiState.statusSheetSlice() = ThreadStatusSheetSlice(
    snapshot = statusSnapshot.takeIf { showStatusSheet },
    followUpBehavior = followUpBehavior,
    canSteerActiveTurn = canSteerActiveTurn,
)

/** Mounts [ThreadStatusSheet] while /status or /usage has it open. */
@Composable
internal fun ThreadStatusSheetSlot(
    viewModel: ThreadViewModel,
    coreClient: GoatCoreClient,
    threadKey: String,
    branchDispatcher: ThreadMessageBranchDispatcher,
) {
    val sliceFlow = remember(viewModel) { viewModel.uiState.map { it.statusSheetSlice() }.distinctUntilChanged() }
    val slice by sliceFlow.collectAsStateWithLifecycle(initialValue = viewModel.uiState.value.statusSheetSlice())
    val snapshot = slice.snapshot ?: return

    // Built when the sheet opens, because the live client may not exist yet when the screen does.
    val source = remember(coreClient, threadKey) { ThreadContextUsageSource(coreClient, threadKey) }
    val usageFlow = remember(source) { source.observe() }
    val usage by usageFlow.collectAsStateWithLifecycle(initialValue = null)
    LaunchedEffect(source, snapshot.isStreaming) { source.loadStored() }

    ThreadStatusSheet(
        snapshot = usage?.summary()?.let { snapshot.copy(contextUsage = it) } ?: snapshot,
        followUpBehavior = slice.followUpBehavior,
        canSteerActiveTurn = slice.canSteerActiveTurn,
        onSelectFollowUpBehavior = viewModel::setFollowUpBehavior,
        onForceStop = { viewModel.forceStopRun() },
        contextFraction = usage?.fraction,
        onPreCompactFork = if (usage?.preCompactForkRecommended == true && branchDispatcher.isAvailable) {
            {
                viewModel.dismissStatusSheet()
                branchDispatcher.preCompactFork()
            }
        } else {
            null
        },
        onDismiss = viewModel::dismissStatusSheet,
    )
}
