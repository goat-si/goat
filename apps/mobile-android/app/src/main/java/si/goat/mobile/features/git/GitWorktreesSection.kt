package si.goat.mobile.features.git

import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.AccountTree
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.devtools.worktrees.LiveWorktreeInventoryCalls
import si.goat.mobile.features.devtools.worktrees.ThreadWorkspaceStatusCard
import si.goat.mobile.features.devtools.worktrees.WorktreeInventoryScreen
import si.goat.mobile.features.devtools.worktrees.WorktreeInventoryViewModel
import si.goat.mobile.features.devtools.worktrees.WorktreeThreadScope
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.navigation.GoatThreadRef

/** The thread's worktree as its machine reports it, and the way to all worktrees of that machine. */
@Composable
internal fun GitWorktreesSection(ref: GoatThreadRef, coreClient: GoatCoreClient, statusRevision: Long) {
    val rpc = coreClient as? LiveViewHostRpc ?: return
    val viewModel: WorktreeInventoryViewModel = viewModel(
        key = "git-worktrees:${System.identityHashCode(coreClient)}:${ref.environmentId}:${ref.threadId}",
    ) {
        val machine = decodeGitSubscriptionThread(ref.environmentId, ref.threadId).first
        val relayed = resolveGitSubscriptionRoute(coreClient, machine).second != null
        WorktreeInventoryViewModel(
            hostCalls = LiveWorktreeInventoryCalls(rpc) { target -> resolveGitSubscriptionRoute(coreClient, target) },
            environmentId = machine,
            thread = WorktreeThreadScope(ref.environmentId, ref.threadId, relayed),
        )
    }
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    var open by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(viewModel, statusRevision) { viewModel.inspectOwnThread() }

    state.threadWorkspaceStatus?.let { status -> ThreadWorkspaceStatusCard(status) }
    GitOverviewSectionCard {
        GitOverviewActionRow(
            label = stringResource(R.string.b22_git_worktrees),
            description = stringResource(if (viewModel.isRelayed) R.string.b22_git_worktrees_relayed_desc else R.string.b22_git_worktrees_desc),
            icon = Icons.Rounded.AccountTree,
            onClick = { open = true },
        )
    }
    if (open) {
        Dialog(
            onDismissRequest = { open = false },
            properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false),
        ) {
            WorktreeInventoryScreen(viewModel = viewModel, onNavigateBack = { open = false }, modifier = Modifier.fillMaxSize())
        }
    }
}
