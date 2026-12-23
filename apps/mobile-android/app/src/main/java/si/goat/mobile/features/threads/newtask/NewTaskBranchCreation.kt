package si.goat.mobile.features.threads.newtask

import java.util.UUID
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskBranch
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.git.LiveGitHostCalls
import si.goat.mobile.features.liveview.LiveViewHostRpc

/**
 * The branch the picker offers to create for what was typed (web BranchToolbarBranchSelector.tsx:315-326), or null. Only a
 * Local draft on a computer this phone may write to: a new worktree chooses its base here, and a relayed machine keeps its
 * own checkout.
 */
internal fun newBranchName(rawQuery: String, search: BranchSearch?, mode: NewTaskWorkspaceMode?, environment: NewTaskEnvironment?): String? {
    val name = branchSearchQuery(rawQuery)
    val mayWrite = environment != null && environment.fleet == null && environment.canWriteSourceControl &&
        environment.phase == NewTaskConnectionPhase.CONNECTED
    if (name.isEmpty() || mode != NewTaskWorkspaceMode.LOCAL || !mayWrite) return null
    // Until the search answers, nobody knows whether the name is taken.
    if (search?.load !is NewTaskLoad.Loaded || search.branches.any { it.name == name }) return null
    return name
}

/** Creates [branch] from the commit checked out in [cwd] and switches to it, as the web picker does. */
internal suspend fun createNewTaskBranch(client: GoatCoreClient, environmentId: String, cwd: String, branch: String): CoreValueResult<NewTaskBranch> {
    val rpc = client as? LiveViewHostRpc ?: return CoreValueResult.Failure("Connect a live host to create branches.", isUnavailable = true)
    val folder = cwd.trim().takeIf { it.isNotEmpty() && it != "." } ?: return CoreValueResult.Failure(FOLDER_NOT_LOADED)
    val params = draftGitWrite(folder, branch).put("checkout", true)
    return when (val res = rpc.performLiveViewRpc(environmentId, LiveGitHostCalls.METHOD_GIT_CREATE_BRANCH, params, "crq-${UUID.randomUUID()}")) {
        is CoreValueResult.Failure -> res
        is CoreValueResult.Success -> CoreValueResult.Success(currentBranch(res.value, "gitCreateBranch", branch))
    }
}

@Composable
internal fun CreateBranchCard(name: String, creating: Boolean, enabled: Boolean, onCreate: () -> Unit) {
    val colors = GoatTheme.colors
    NewTaskGroupedCard {
        NewTaskSelectionRow(
            title = stringResource(R.string.gitwrite_create_branch),
            subtitle = name,
            selected = false,
            enabled = enabled,
            leading = { Icon(Icons.Rounded.Add, null, tint = colors.foregroundMuted, modifier = Modifier.size(18.dp)) },
            trailing = if (creating) {
                { CircularProgressIndicator(color = colors.foregroundMuted, strokeWidth = 2.dp, modifier = Modifier.size(16.dp)) }
            } else {
                null
            },
            onClick = onCreate,
        )
    }
}
