package si.goat.mobile.features.settings.projectoverview

import androidx.annotation.StringRes
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import java.util.UUID
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.R
import si.goat.mobile.core.rpc.HostLiveFeatureFrameBus
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.settings.SettingsEnvironment

/** Either copy this app owns, or the sentence the host refused with. */
internal sealed interface ProjectEditError {
    data class Copy(@StringRes val text: Int) : ProjectEditError
    data class Host(val message: String) : ProjectEditError
}

/** The card an edit belongs to, so its error shows beside the control that caused it. */
internal enum class ProjectEditArea { IDENTITY, DEFAULTS, ACTIONS, MEMBERS }

/** An open script editor. [scriptId] is null for a new script. */
internal data class ProjectScriptEditor(val scriptId: String?, val draft: ProjectScriptDraft)

/**
 * What this phone may change on one machine (`phone_policy.rs` `UpdateProject`): every edit needs
 * `orchestration:operate`; scripts, member folders and secrets also need `settings:write`.
 */
internal data class ProjectEditAccess(val canOperate: Boolean, val canWriteSettings: Boolean) {
    val canEditScripts: Boolean get() = canOperate && canWriteSettings

    companion object {
        fun of(environment: SettingsEnvironment?) = ProjectEditAccess(
            canOperate = environment?.connected == true && environment.canOperateRoutines,
            canWriteSettings = environment?.connected == true && environment.settingsWrite,
        )
    }
}

internal data class ProjectDetailsUiState(
    val projects: Map<ProjectRef, ProjectDetails> = emptyMap(),
    val repositoryActions: Map<ProjectRef, RepositoryActions> = emptyMap(),
    /** Machines whose project list arrived at least once. */
    val loaded: Set<String> = emptySet(),
    /** Machines whose project list did not arrive. */
    val unavailable: Set<String> = emptySet(),
    val saving: Set<ProjectRef> = emptySet(),
    val errors: Map<Pair<ProjectRef, ProjectEditArea>, ProjectEditError> = emptyMap(),
    /** At most one per project, so a draft on one machine never closes or replaces a draft on another. */
    val editors: Map<ProjectRef, ProjectScriptEditor> = emptyMap(),
    /** Machines that refused an edit for want of permission; their controls stay read-only until the list is asked for again. */
    val refusedScripts: Set<String> = emptySet(),
    val refusedAll: Set<String> = emptySet(),
) {
    fun access(environment: SettingsEnvironment?): ProjectEditAccess {
        val granted = ProjectEditAccess.of(environment)
        return ProjectEditAccess(
            canOperate = granted.canOperate && environment?.id !in refusedAll,
            canWriteSettings = granted.canWriteSettings && environment?.id !in refusedScripts,
        )
    }
}

/**
 * Full project rows for Settings > Project overview. The app-wide project list keeps only a name and a folder, so
 * this page follows `subscribe_projects` itself while it is open, and edits with `update_project` on the machine
 * that owns the project.
 */
internal class ProjectDetailsViewModel(private val rpc: LiveViewHostRpc) : ViewModel() {
    private val state = MutableStateFlow(ProjectDetailsUiState())
    val uiState: StateFlow<ProjectDetailsUiState> = state.asStateFlow()
    private val subscriptions = HashMap<String, String?>()
    private val timeouts = HashMap<String, Job>()
    private val fileReads = HashMap<ProjectRef, Job>()
    private var stopFrames: (() -> Unit)? = null

    /** Follows exactly [environmentIds]. A machine that left and came back is asked again. */
    fun follow(environmentIds: Set<String>) {
        if (stopFrames == null) stopFrames = HostLiveFeatureFrameBus.register(::onFrame)
        (subscriptions.keys - environmentIds).forEach(::unfollow)
        (environmentIds - subscriptions.keys).forEach(::subscribe)
    }

    fun retry(environmentId: String) {
        unfollow(environmentId)
        subscribe(environmentId)
    }

    private fun subscribe(environmentId: String) {
        state.update {
            it.copy(
                unavailable = it.unavailable - environmentId,
                refusedScripts = it.refusedScripts - environmentId,
                refusedAll = it.refusedAll - environmentId,
            )
        }
        val subscription = rpc.subscribeLiveViewTopicWithId(
            scopeId = "settings-project-details:$environmentId",
            environmentId = environmentId,
            topic = "subscribe_projects",
            params = null,
        )
        subscriptions[environmentId] = subscription
        timeouts[environmentId] = viewModelScope.launch {
            if (subscription != null) delay(LIST_TIMEOUT_MS)
            state.update { current ->
                if (environmentId in current.loaded) current
                else current.copy(unavailable = current.unavailable + environmentId)
            }
        }
    }

    private fun unfollow(environmentId: String) {
        timeouts.remove(environmentId)?.cancel()
        subscriptions.remove(environmentId)?.let { rpc.unsubscribeLiveViewTopic(environmentId, it) }
    }

    private fun onFrame(environmentId: String, frame: JSONObject) {
        val projects = ProjectDetailsCodec.parseFrame(frame) ?: return
        viewModelScope.launch {
            if (environmentId !in subscriptions) return@launch
            timeouts.remove(environmentId)?.cancel()
            state.update { current ->
                val others = current.projects.filterKeys { it.environmentId != environmentId }
                current.copy(
                    projects = others + projects.associateBy { ProjectRef(environmentId, it.id) },
                    loaded = current.loaded + environmentId,
                    unavailable = current.unavailable - environmentId,
                )
            }
        }
    }

    /** Reads what the checkout's own file declares. A newer read replaces an older one: the folder may have moved. */
    fun loadRepositoryActions(ref: ProjectRef, workspaceRoot: String) {
        fileReads.remove(ref)?.cancel()
        state.update { it.copy(repositoryActions = it.repositoryActions + (ref to RepositoryActions.Loading)) }
        fileReads[ref] = viewModelScope.launch {
            val found = readRepositoryActions(ref.environmentId, workspaceRoot)
            state.update { it.copy(repositoryActions = it.repositoryActions + (ref to found)) }
        }
    }

    private suspend fun readRepositoryActions(environmentId: String, workspaceRoot: String): RepositoryActions {
        for (file in RepositoryActions.FILES) {
            val params = JSONObject().put("cwd", workspaceRoot).put("relativePath", file).put("allowMissing", true)
            val answer = rpc.performLiveViewRpc(environmentId, "workspace_read_file", params, newRequestId())
            if (answer !is CoreValueResult.Success) return RepositoryActions.Unreadable
            RepositoryActions.parseFile(file, answer.value)?.let { return it }
        }
        return RepositoryActions.Missing
    }

    fun setRepositoryActionsEnabled(ref: ProjectRef, enabled: Boolean) =
        edit(ref, ProjectEditArea.ACTIONS) { JSONObject().put("repositoryActionsEnabled", enabled) }

    fun openEditor(ref: ProjectRef, script: ProjectScriptItem?) {
        val editor = ProjectScriptEditor(script?.id, script?.let(ProjectScriptDraft::of) ?: ProjectScriptDraft())
        state.update { it.copy(editors = it.editors + (ref to editor), errors = it.errors - (ref to ProjectEditArea.ACTIONS)) }
    }

    fun updateDraft(ref: ProjectRef, draft: ProjectScriptDraft) = state.update { current ->
        current.editors[ref]?.let { current.copy(editors = current.editors + (ref to it.copy(draft = draft))) } ?: current
    }

    fun closeEditor(ref: ProjectRef) =
        state.update { it.copy(editors = it.editors - ref, errors = it.errors - (ref to ProjectEditArea.ACTIONS)) }

    fun saveScript(ref: ProjectRef) {
        val (editingId, draft) = state.value.editors[ref] ?: return
        ProjectScripts.problem(draft)?.let { return fail(ref, ProjectEditArea.ACTIONS, it) }
        edit(ref, ProjectEditArea.ACTIONS, needsSettings = true, onSaved = { closeEditor(ref) }) { project ->
            // Built from the newest list, so a script added elsewhere since the editor opened is kept.
            if (editingId != null && project.scripts.none { it.id == editingId }) {
                fail(ref, ProjectEditArea.ACTIONS, R.string.settings_project_script_gone)
                null
            } else {
                scriptsPatch(ProjectScripts.upsert(project.scripts, draft, editingId, scriptIdsOn(ref.environmentId)))
            }
        }
    }

    fun removeScript(ref: ProjectRef, scriptId: String) =
        edit(ref, ProjectEditArea.ACTIONS, needsSettings = true) { project ->
            scriptsPatch(project.scripts.filter { it.id != scriptId })
        }

    fun saveIcon(ref: ProjectRef, icon: ProjectIconValue?, onSaved: () -> Unit = {}) {
        icon?.let(ProjectIcons::problem)?.let { return fail(ref, ProjectEditArea.IDENTITY, it) }
        edit(ref, ProjectEditArea.IDENTITY, onSaved = onSaved) {
            JSONObject().put("projectIcon", icon?.toJson() ?: JSONObject.NULL)
        }
    }

    /** Null clears the choice, so the computer decides again. */
    fun saveDefaultModel(ref: ProjectRef, model: ProjectModel?) = edit(ref, ProjectEditArea.DEFAULTS) {
        val selection = model?.let { JSONObject().put("instanceId", it.instanceId).put("model", it.model) }
        JSONObject().put("defaultModelSelection", selection ?: JSONObject.NULL)
    }

    fun saveWorkspaceMode(ref: ProjectRef, mode: ProjectWorkspaceMode?) = edit(ref, ProjectEditArea.DEFAULTS) {
        JSONObject().put("defaultThreadEnvMode", mode?.wire ?: JSONObject.NULL)
    }

    fun saveAutoPull(ref: ProjectRef, on: Boolean) = edit(ref, ProjectEditArea.DEFAULTS) { JSONObject().put("autoPull", on) }

    fun saveFolder(ref: ProjectRef, path: String, onSaved: () -> Unit) {
        val root = path.trim()
        if (!ProjectFolders.isFullPath(root)) return fail(ref, ProjectEditArea.IDENTITY, R.string.settings_project_folder_invalid)
        val project = state.value.projects[ref] ?: return
        if (root == project.workspaceRoot) return onSaved()
        edit(ref, ProjectEditArea.IDENTITY, needsSettings = project.members.isNotEmpty(), onSaved = onSaved) { current ->
            JSONObject().put("workspaceRoot", root).apply {
                if (current.members.isNotEmpty()) put("memberRoots", ProjectFolders.membersForRoot(current.members, root))
            }
        }
    }

    fun addMember(ref: ProjectRef, path: String, onSaved: () -> Unit) {
        val folder = path.trim()
        val project = state.value.projects[ref] ?: return
        val problem = when {
            !ProjectFolders.isFullPath(folder) -> R.string.settings_project_folder_invalid
            folder == project.workspaceRoot || project.members.any { it.path == folder } -> R.string.settings_project_task_duplicate
            project.members.size.coerceAtLeast(1) >= ProjectFolders.MAX_MEMBERS -> R.string.settings_project_task_full
            else -> null
        }
        if (problem != null) return fail(ref, ProjectEditArea.MEMBERS, problem)
        edit(ref, ProjectEditArea.MEMBERS, needsSettings = true, onSaved = onSaved) { current ->
            // The host adds the project's own folder as the primary member when none is listed.
            membersPatch(current.members).apply { getJSONArray("memberRoots").put(JSONObject().put("path", folder)) }
        }
    }

    fun removeMember(ref: ProjectRef, path: String) = edit(ref, ProjectEditArea.MEMBERS, needsSettings = true) { project ->
        val left = project.members.filter { it.primary || it.path != path }
        // A task folder down to its own folder is an ordinary project again, unless that folder carries overrides.
        membersPatch(left.takeUnless { it.size == 1 && it.single().carriesNothing }.orEmpty())
    }

    fun clearError(ref: ProjectRef, area: ProjectEditArea) = state.update { it.copy(errors = it.errors - (ref to area)) }

    private fun scriptsPatch(scripts: List<ProjectScriptItem>) =
        JSONObject().put("scripts", JSONArray(scripts.map { it.toJson() }))

    private fun membersPatch(members: List<ProjectMemberFolder>) =
        JSONObject().put("memberRoots", JSONArray(members.map { it.toInputJson() }))

    private fun scriptIdsOn(environmentId: String): Set<String> =
        state.value.projects.filterKeys { it.environmentId == environmentId }.values.flatMap { it.scripts }.mapTo(HashSet()) { it.id }

    private fun fail(ref: ProjectRef, area: ProjectEditArea, @StringRes text: Int) =
        state.update { it.copy(errors = it.errors + ((ref to area) to ProjectEditError.Copy(text))) }

    /** One edit at a time per project: each patch replaces a whole list, so two at once could undo each other. */
    private fun edit(
        ref: ProjectRef,
        area: ProjectEditArea,
        needsSettings: Boolean = false,
        onSaved: () -> Unit = {},
        patch: (ProjectDetails) -> JSONObject?,
    ) {
        val project = state.value.projects[ref] ?: return
        if (ref in state.value.saving) return
        val params = patch(project)?.put("projectId", ref.projectId) ?: return
        state.update { it.copy(saving = it.saving + ref, errors = it.errors - (ref to area)) }
        viewModelScope.launch {
            when (val answer = rpc.performLiveViewRpc(ref.environmentId, "update_project", params, newRequestId())) {
                is CoreValueResult.Success -> {
                    val updated = ProjectDetailsCodec.parseAnswer(answer.value)
                    state.update {
                        it.copy(
                            saving = it.saving - ref,
                            projects = if (updated != null) it.projects + (ref to updated) else it.projects,
                        )
                    }
                    onSaved()
                }
                is CoreValueResult.Failure ->
                    state.update { it.copy(saving = it.saving - ref).refused(ref, area, answer, needsSettings) }
            }
        }
    }

    private fun ProjectDetailsUiState.refused(
        ref: ProjectRef,
        area: ProjectEditArea,
        failure: CoreValueResult.Failure,
        needsSettings: Boolean,
    ): ProjectDetailsUiState = when {
        !failure.isPermissionRefusal() -> copy(errors = errors + ((ref to area) to ProjectEditError.Host(failure.message)))
        needsSettings -> copy(refusedScripts = refusedScripts + ref.environmentId)
        else -> copy(refusedAll = refusedAll + ref.environmentId)
    }

    private fun CoreValueResult.Failure.isPermissionRefusal(): Boolean =
        errorCode in PERMISSION_CODES || message.contains("not allowed on a phone connection", ignoreCase = true)

    private fun newRequestId() = "crq-${UUID.randomUUID()}"

    override fun onCleared() {
        stopFrames?.invoke()
        subscriptions.keys.toList().forEach(::unfollow)
    }

    private companion object {
        const val LIST_TIMEOUT_MS = 10_000L
        val PERMISSION_CODES = setOf("not_authorized", "permission_denied", "forbidden", "local_ui_only")
    }
}
