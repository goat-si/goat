package si.goat.mobile.core

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/**
 * What the new-task flow reads from the host: the RN `useProjects`, `workspaceConnections.environmentsAtom`,
 * `useWorkspaceState` and saved new-thread preferences (AdaptiveWorkspaceLayout.tsx:504-566,
 * NewTaskRouteScreen.tsx:60-115). The live client (M3-INT) fills it; until then [NotAttached].
 */
data class NewTaskCatalog(
    /** False while no live core runtime is linked: every new-task host call fails as not attached. */
    val attached: Boolean,
    val isLoadingConnections: Boolean = false,
    /** At least one saved environment (RN `hasConnections`). */
    val hasConnections: Boolean = false,
    /** The connected environments reported their projects (RN `hasLoadedShellSnapshot`). */
    val hasLoadedProjects: Boolean = false,
    val connectionError: String? = null,
    val environments: List<NewTaskEnvironment> = emptyList(),
    val projects: List<NewTaskProject> = emptyList(),
    /** The project of each known thread, so New thread from a thread starts in its project. */
    val threadProjects: Map<String, NewTaskProjectRef> = emptyMap(),
    /** RN `lastThreadProject` preference. */
    val lastProject: NewTaskProjectRef? = null,
    /** RN `useLastProjectForNewThreads`; false makes New thread ignore the current and last project. */
    val useLastProject: Boolean = true,
) {
    val connectedEnvironments: List<NewTaskEnvironment>
        get() = environments.filter { it.phase == NewTaskConnectionPhase.CONNECTED }

    /** RN `hasReadyEnvironment`: a connected environment can add a project. */
    val hasReadyEnvironment: Boolean get() = connectedEnvironments.isNotEmpty()

    fun environment(environmentId: String?): NewTaskEnvironment? =
        environments.firstOrNull { it.environmentId == environmentId }

    fun project(ref: NewTaskProjectRef?): NewTaskProject? =
        ref?.let { wanted -> projects.firstOrNull { it.environmentId == wanted.environmentId && it.id == wanted.projectId } }

    companion object {
        val NotAttached = NewTaskCatalog(attached = false)
        internal val notAttachedFlow: StateFlow<NewTaskCatalog> = MutableStateFlow(NotAttached).asStateFlow()
    }
}

data class NewTaskProjectRef(val environmentId: String, val projectId: String)

/** RN `EnvironmentProject`, the fields the new-task screens read. */
data class NewTaskProject(
    val environmentId: String,
    val id: String,
    val title: String,
    val workspaceRoot: String,
    /** The host's project scope key (RN `buildHomeProjectScopes`): copies of one project on several machines share it. */
    val scopeKey: String = "$environmentId:$id",
    /** RN `repositoryGroupingKeyOf(repositoryIdentity)`, e.g. `github.com/owner/name`; null when unknown. */
    val repositoryKey: String? = null,
    val isScratch: Boolean = false,
    val isArchived: Boolean = false,
    val isGitRepo: Boolean = true,
) {
    val ref: NewTaskProjectRef get() = NewTaskProjectRef(environmentId, id)
}

/** RN `EnvironmentConnectionPhase`. */
enum class NewTaskConnectionPhase {
    CONNECTED,
    CONNECTING,
    AVAILABLE,
    RECONNECTING,
    OFFLINE,
    ERROR,
    UNSUPPORTED,
}

data class NewTaskEnvironment(
    val environmentId: String,
    val label: String,
    val phase: NewTaskConnectionPhase,
    /** RN `environmentStatusText` or the connection diagnosis headline. */
    val statusText: String = "",
)

/** RN `VcsRef`. */
data class NewTaskBranch(
    val name: String,
    val current: Boolean = false,
    val isDefault: Boolean = false,
    val isRemote: Boolean = false,
    val worktreePath: String? = null,
)

enum class NewTaskWorkspaceMode { LOCAL, WORKTREE }

/** The models a project's environment offers and the selection a new thread starts with. */
data class NewTaskModelCatalog(
    val models: List<ComposerModelOption>,
    val defaultSelection: ComposerSelection?,
)

/** Everything RN's `buildPendingTaskMessage` puts in the first message of a new thread. */
data class NewTaskStartRequest(
    val requestId: String,
    val environmentId: String,
    val projectId: String,
    val workspaceRoot: String,
    val workspaceMode: NewTaskWorkspaceMode,
    val branch: String?,
    val worktreePath: String?,
    val startFromOrigin: Boolean,
    val selection: ComposerSelection,
    val text: String,
    val attachments: List<ComposerAttachment>,
)

/** The thread a start created. [queued] when the host was offline and the message waits in the outbox. */
data class NewTaskStarted(
    val environmentId: String,
    val threadId: String,
    val queued: Boolean = false,
)

internal fun newTaskNotAttached(): CoreValueResult<Nothing> =
    CoreValueResult.Failure(UnboundGoatCoreClient.DEFAULT_UNBOUND_REASON, isUnavailable = true)
