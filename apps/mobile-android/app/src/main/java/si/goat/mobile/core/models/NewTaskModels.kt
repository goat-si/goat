package si.goat.mobile.core.models

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.rpc.UnboundGoatCoreClient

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
    /** Connected environments whose project list has not arrived yet (RN `hasPendingShellSnapshot`). */
    val pendingProjectEnvironmentIds: Set<String> = emptySet(),
    val connectionError: String? = null,
    val environments: List<NewTaskEnvironment> = emptyList(),
    val projects: List<NewTaskProject> = emptyList(),
    /** The project of each known thread, so New thread from a thread starts in its project. */
    val threadProjects: Map<String, NewTaskProjectRef> = emptyMap(),
    /** RN `lastThreadProject` preference. */
    val lastProject: NewTaskProjectRef? = null,
    /** RN `useLastProjectForNewThreads`; false makes New thread ignore the current and last project. */
    val useLastProject: Boolean = true,
    /** Where a new thread starts when no project decides it: the connected computer's "Default machine" setting. */
    val defaultMachine: NewTaskDefaultMachine = NewTaskDefaultMachine.Unknown,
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

/** The "Default machine" of the connected computer, resolved to a machine of the catalog. */
sealed interface NewTaskDefaultMachine {
    /** The setting or the machine list has not arrived. */
    data object Unknown : NewTaskDefaultMachine

    /** [chosen] when the person named this machine or Hub; false for "Last used", which moves no project. */
    data class Ready(val environmentId: String, val chosen: Boolean = false) : NewTaskDefaultMachine

    /** The chosen machine is offline or gone; new work never moves to another machine by itself. */
    data class Unavailable(val label: String) : NewTaskDefaultMachine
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
    /** RN `defaultThreadEnvMode`: where the project's new threads start; null when the project does not say. */
    val defaultWorkspaceMode: NewTaskWorkspaceMode? = null,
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
    /** The last connection error; a machine that keeps failing does not hold prompt links (RN connectionError). */
    val connectionError: String? = null,
    /** When the next automatic reconnect runs (RN useConnectionDiagnosis state.retryAt), epoch milliseconds. */
    val nextReconnectAtEpochMs: Long? = null,
    /** This device may start work there (RN AuthOrchestrationOperateScope); without it a send is not made. */
    val canOperate: Boolean = true,
    /** This device may check out branches there (RN AuthSourceControlWriteScope, NewTaskContextPickerScreens.tsx:368-371). */
    val canWriteSourceControl: Boolean = true,
    /** Set for a machine of a paired host's fleet, reached through that host (RN NewTaskFleetMachine). */
    val fleet: NewTaskFleetMachine? = null,
    /** The computer's "Start from remote" setting (`newWorktreesStartFromOrigin`); null while it is not known. */
    val worktreesStartFromRemote: Boolean? = null,
)

/** RN NewTaskFleetMachineStatus (lib/fleetLaunchMachines.ts:9-14). */
enum class NewTaskFleetStatus(val label: String) {
    ONLINE("Online"),
    CONNECTING("Connecting"),
    OFFLINE("Offline"),
    SWITCHED_OFF("Switched off"),
    UPDATE_NEEDED("Needs a GOAT 2 update"),
    ;

    /** RN newTaskFleetMachineSelectable: only an online or connecting machine can be picked. */
    val selectable: Boolean get() = this == ONLINE || this == CONNECTING
}

/** A fleet machine: the paired host whose socket relays it, and the status that host reports. */
data class NewTaskFleetMachine(val transportEnvironmentId: String, val status: NewTaskFleetStatus)

/** A draft attachment uploaded to the relaying host (RN UploadedMobileAttachment). */
data class NewTaskUploadedAttachment(val attachmentId: String, val reference: String)

/** RN buildFleetThreadStart's start_thread input (use-new-task-fleet.ts:180-220). */
data class NewTaskFleetStartRequest(
    val transportEnvironmentId: String,
    val machineEnvironmentId: String,
    val projectId: String,
    val workspaceRoot: String,
    val workspaceMode: NewTaskWorkspaceMode,
    val branch: String?,
    val worktreePath: String?,
    val startFromOrigin: Boolean,
    val selection: ComposerSelection,
    val text: String,
    val uploadedAttachments: List<NewTaskUploadedAttachment>,
    /** RN creationMetadata.commandId: the host's idempotency key for this start. */
    val commandId: String,
    /** RN draft.runtimeMode ?? defaultRuntimeMode (use-new-task-fleet.ts:222). */
    val runtimeMode: NewTaskRuntimeMode = NewTaskRuntimeMode.DEFAULT,
    val interactionMode: NewTaskInteractionMode = NewTaskInteractionMode.DEFAULT,
)

/** How a relayed start ended. [UnknownOutcome] is RN's unknown_outcome: the start may have happened. */
sealed interface NewTaskFleetStartResult {
    data class Started(val threadId: String) : NewTaskFleetStartResult
    data class Refused(val message: String) : NewTaskFleetStartResult
    data class UnknownOutcome(val message: String) : NewTaskFleetStartResult
}

/** RN `VcsRef`. */
data class NewTaskBranch(
    val name: String,
    val current: Boolean = false,
    val isDefault: Boolean = false,
    val isRemote: Boolean = false,
    val worktreePath: String? = null,
)

enum class NewTaskWorkspaceMode { LOCAL, WORKTREE }

/** RN RuntimeMode (contracts providerPolicy.ts:25-32) with RN's choices (thread-settings-options.ts:3-28). */
enum class NewTaskRuntimeMode(val wire: String, val label: String, val description: String) {
    APPROVAL_REQUIRED("approval-required", "Supervised", "Ask before commands and file changes."),
    AUTO_ACCEPT_EDITS("auto-accept-edits", "Auto-accept edits", "Auto-approve edits, ask before other actions."),
    AUTO("auto", "Auto", "Supported providers approve routine actions; others still ask."),
    FULL_ACCESS("full-access", "Full access", "Allow commands and edits without prompts."),
    ;

    companion object {
        /** RN DEFAULT_RUNTIME_MODE (docs/DECISIONS.md: full-access across every engine). */
        val DEFAULT = FULL_ACCESS

        fun fromWire(value: String?): NewTaskRuntimeMode = entries.firstOrNull { it.wire == value } ?: DEFAULT
    }
}

/** RN ProviderInteractionMode (contracts providerPolicy.ts:34-36). */
enum class NewTaskInteractionMode(val wire: String) {
    DEFAULT("default"),
    PLAN("plan"),
    ;

    companion object {
        fun fromWire(value: String?): NewTaskInteractionMode = entries.firstOrNull { it.wire == value } ?: DEFAULT
    }
}

/** RN PLAN_MODE_ENABLED (packages/goat2-client/src/planMode.ts:7, owner 2026-12-05): Plan mode is off. */
const val NEW_TASK_PLAN_MODE_ENABLED = false

/** RN resolveProviderInteractionMode (state/legacy-plan-mode.ts:24-31) while Plan mode is off: every start is default. */
fun resolveNewTaskInteractionMode(requested: NewTaskInteractionMode): NewTaskInteractionMode =
    if (NEW_TASK_PLAN_MODE_ENABLED) requested else NewTaskInteractionMode.DEFAULT

/** One page of a branch search; [nextCursor] asks for the next one (RN usePaginatedBranches). */
data class NewTaskBranchPage(val branches: List<NewTaskBranch>, val nextCursor: String?)

/** A pull request's head branch and URL (RN composerPullRequests.detail: headBranch, url). */
data class NewTaskPullRequestHead(val headBranch: String, val url: String)

/** The models a project's environment offers and the selection a new thread starts with. */
data class NewTaskModelCatalog(
    val models: List<ComposerModelOption>,
    val defaultSelection: ComposerSelection?,
    /** Models the host cannot run now (RN isModelSelectionUnavailable, e.g. Antigravity not set up). */
    val unavailableModelIds: Set<String> = emptySet(),
    /** Models whose provider is turned off for this project (RN isDisabledForProject). */
    val turnedOffModelIds: Set<String> = emptySet(),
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
    /** The pull request a worktree draft starts from (RN workspaceSelection.pullRequestReference). */
    val pullRequestReference: String? = null,
    val selection: ComposerSelection,
    val text: String,
    val attachments: List<ComposerAttachment>,
    /** RN buildPendingTaskMessage runtimeMode and interactionMode (NewTaskDraftScreen.tsx:1323-1324). */
    val runtimeMode: NewTaskRuntimeMode = NewTaskRuntimeMode.DEFAULT,
    val interactionMode: NewTaskInteractionMode = NewTaskInteractionMode.DEFAULT,
)

/** The thread a start created. [queued] when the host was offline and the message waits in the outbox. */
data class NewTaskStarted(
    val environmentId: String,
    val threadId: String,
    val queued: Boolean = false,
)

internal fun newTaskNotAttached(): CoreValueResult<Nothing> =
    CoreValueResult.Failure(UnboundGoatCoreClient.DEFAULT_UNBOUND_REASON, isUnavailable = true)
