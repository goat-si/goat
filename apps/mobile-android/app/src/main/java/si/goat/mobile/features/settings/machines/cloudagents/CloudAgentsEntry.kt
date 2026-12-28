package si.goat.mobile.features.settings.machines.cloudagents

import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.list.ThreadHostAccessStore

/** Null for a machine that does not run cloud agents, and for one this phone does not reach itself ([hostRpc] is null). */
@Composable
internal fun rememberCloudAgents(environmentId: String, coreClient: GoatCoreClient, hostRpc: LiveViewHostRpc?): CloudAgentsViewModel? {
    val hosts by ThreadHostAccessStore.snapshot.collectAsStateWithLifecycle()
    if (hostRpc == null || hosts.byEnvironment[environmentId]?.runsCloudAgents != true) return null
    val context = LocalContext.current
    return viewModel(
        key = "cloud-agents-$environmentId",
        factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST") // Builds only CloudAgentsViewModel.
            override fun <T : ViewModel> create(modelClass: Class<T>): T = CloudAgentsViewModel(
                send = { method, params, requestId -> hostRpc.performLiveViewRpc(environmentId, method, params, requestId) },
                held = CloudAgentsHeldSteps.of(environmentId, context),
                projects = { cloudStartProjects(coreClient.newTaskCatalog.value, environmentId) },
            ) as T
        },
    )
}

/** The projects of one machine that have a repository. */
internal fun cloudStartProjects(catalog: NewTaskCatalog, environmentId: String): List<CloudStartProject> =
    catalog.projects.filter { it.environmentId == environmentId && !it.isArchived && !it.isScratch }
        .mapNotNull { project -> project.repositoryKey?.let { CloudStartProject(project.id, project.title, it) } }
