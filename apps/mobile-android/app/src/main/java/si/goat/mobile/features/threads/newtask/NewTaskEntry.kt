package si.goat.mobile.features.threads.newtask

import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskDefaultMachine
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.navigation.GoatNavigator
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatThreadDraft
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget
import java.util.UUID

/** RN `GOAT2_NO_PROJECT_ROOT` (contracts-rs folderPlacement.ts:36). */
const val NO_PROJECT_ROOT = "~"

private const val FOLDER_PREFIX = "goat2-folder:"

/** RN `NO_PROJECT_START_LOCATION_ID` (lib/initialThreadProject.ts:3). */
const val NO_PROJECT_START_LOCATION_ID = FOLDER_PREFIX + NO_PROJECT_ROOT

/** An id of No project or Folder path. Only this app knows it, so it never goes to a host. */
internal fun isStartLocationId(projectId: String): Boolean = projectId.startsWith(FOLDER_PREFIX)

/** The folder a start location's id names, or null for the id of a project. */
internal fun startLocationPath(projectId: String): String? = projectId.takeIf(::isStartLocationId)?.removePrefix(FOLDER_PREFIX)

/** RN `noProjectStartLocation` (new-task-start-locations.ts:10-24). */
fun noProjectStartLocation(environmentId: String): NewTaskProject = NewTaskProject(
    environmentId = environmentId,
    id = NO_PROJECT_START_LOCATION_ID,
    title = "No project",
    workspaceRoot = NO_PROJECT_ROOT,
    isScratch = true,
    isGitRepo = false,
)

/** Why a typed folder path was refused (normalizeStartFolderPath, new-task-start-locations.ts:25-39). */
enum class FolderPathProblem { EMPTY, NOT_ABSOLUTE }

sealed interface FolderPathResult {
    data class Valid(val path: String) : FolderPathResult
    data class Invalid(val problem: FolderPathProblem) : FolderPathResult
}

private val HOME_RELATIVE = Regex("""^~[/\\]""")
private val DRIVE_PATH = Regex("""^[a-zA-Z]:[/\\]""")
private val UNC_PATH = Regex("""^\\\\[^\\/]+[/\\][^\\/]+""")
private val DRIVE_ROOT = Regex("""^([a-zA-Z]:)([/\\])[/\\]*$""")
private val TRAILING_SEPARATORS = Regex("""[/\\]+$""")
private val ROOT_ONLY = Regex("""^([a-zA-Z]:)?[/\\]+$""")

fun normalizeStartFolderPath(raw: String): FolderPathResult {
    val value = raw.trim()
    if (value.isEmpty()) return FolderPathResult.Invalid(FolderPathProblem.EMPTY)
    val absolute = value.startsWith("/") || value == "~" || HOME_RELATIVE.containsMatchIn(value) ||
        DRIVE_PATH.containsMatchIn(value) || UNC_PATH.containsMatchIn(value)
    if (!absolute) return FolderPathResult.Invalid(FolderPathProblem.NOT_ABSOLUTE)
    val path = when {
        DRIVE_ROOT.matches(value) -> value.substring(0, 3)
        value == "/" -> value
        else -> value.replace(TRAILING_SEPARATORS, "")
    }
    return FolderPathResult.Valid(path.ifEmpty { "/" })
}

/** RN `folderStartLocation` (new-task-start-locations.ts:40-54): the folder's last segment is its title. */
fun folderStartLocation(environmentId: String, path: String): NewTaskProject = NewTaskProject(
    environmentId = environmentId,
    id = FOLDER_PREFIX + path,
    title = if (ROOT_ONLY.matches(path)) path else path.split('/', '\\').lastOrNull { it.isNotEmpty() } ?: path,
    workspaceRoot = path,
    isGitRepo = false,
)

/** RN `startLocationFromRef` (new-task-start-locations.ts:55-65): No project and Folder path drafts. */
fun startLocationFromRef(ref: NewTaskProjectRef?): NewTaskProject? {
    if (ref == null || !ref.projectId.startsWith(FOLDER_PREFIX)) return null
    val path = ref.projectId.removePrefix(FOLDER_PREFIX)
    if (path == NO_PROJECT_ROOT) return noProjectStartLocation(ref.environmentId)
    val normalized = normalizeStartFolderPath(path)
    return if (normalized is FolderPathResult.Valid && normalized.path == path) {
        folderStartLocation(ref.environmentId, path)
    } else {
        null
    }
}

/** The project a draft names: a catalog project, else a No project or Folder path start location. */
fun resolveDraftProject(catalog: NewTaskCatalog, ref: NewTaskProjectRef?): NewTaskProject? =
    catalog.project(ref) ?: startLocationFromRef(ref)

/** The projects that are copies of one project on several machines (RN HomeProjectScope.projects). */
fun projectScopeOf(catalog: NewTaskCatalog, project: NewTaskProject): List<NewTaskProject> =
    catalog.projects.filter { it.scopeKey == project.scopeKey }.ifEmpty { listOf(project) }

/**
 * RN `getProjectScopeSelectionTarget` (new-task-project-selection.ts:21-37): the copy on the preferred
 * machine first, and a connected copy before a disconnected one.
 */
fun projectScopeSelectionTarget(
    scope: List<NewTaskProject>,
    preferredEnvironmentId: String?,
    connectedEnvironmentIds: Set<String>,
): NewTaskProject {
    val ordered = scope.sortedBy { if (it.environmentId == preferredEnvironmentId) 0 else 1 }
    return ordered.firstOrNull { it.environmentId in connectedEnvironmentIds } ?: ordered.first()
}

/**
 * RN switchEnvironment + resolveEnvironmentProjectMatch (new-task-flow-provider.tsx, new-task-project-selection.ts:44-84):
 * the draft's project on another machine. A No project draft stays No project; otherwise the same repository,
 * then the same folder name, then the same title, then that machine's first project. With no project there,
 * the draft starts with No project on that machine.
 */
fun projectOnEnvironment(catalog: NewTaskCatalog, selected: NewTaskProject, environmentId: String): NewTaskProject {
    if (selected.isScratch) return noProjectStartLocation(environmentId)
    val onTarget = catalog.projects.filter { it.environmentId == environmentId && !it.isArchived && !it.isScratch }
    val folder = workspaceFolderName(selected.workspaceRoot)
    fun knownMismatch(project: NewTaskProject) =
        selected.repositoryKey != null && project.repositoryKey != null && project.repositoryKey != selected.repositoryKey
    return selected.repositoryKey?.let { key -> onTarget.firstOrNull { it.repositoryKey == key } }
        ?: folder?.let { name -> onTarget.firstOrNull { !knownMismatch(it) && workspaceFolderName(it.workspaceRoot) == name } }
        ?: onTarget.firstOrNull { !knownMismatch(it) && it.title == selected.title }
        ?: onTarget.firstOrNull()
        ?: noProjectStartLocation(environmentId)
}

/** Where New thread goes: a draft, or the project chooser when no project can be chosen. */
sealed interface NewTaskEntry {
    data class Draft(val draft: GoatThreadDraft) : NewTaskEntry
    data object ChooseProject : NewTaskEntry

    /** [suggested] belongs on the default machine, which has to be opened first or cannot be used now. */
    data class OpenDefaultMachine(val suggested: NewTaskProjectRef) : NewTaskEntry
}

/**
 * The Threads list's filters New thread starts from (RN threadListFilters, AdaptiveWorkspaceLayout.tsx:515-534): the
 * list's machine (by its name, as the native list filters) and, when the list shows one project, that project's scope.
 */
data class NewTaskListFilters(val machineName: String? = null, val projectScopeKey: String? = null)

/**
 * RN `newTaskFilteredProject` (new-task-project-selection.ts:231-251): the live copy of the filtered project, the
 * remembered one if it is a copy, else the one on the list's machine or a connected one.
 */
fun newTaskFilteredProject(catalog: NewTaskCatalog, scopeKey: String, listEnvironmentId: String?): NewTaskProjectRef? {
    val live = catalog.projects.filter { it.scopeKey == scopeKey && !it.isArchived }
    if (live.isEmpty()) return null
    val connected = catalog.connectedEnvironments.mapTo(HashSet()) { it.environmentId }
    val last = live.firstOrNull { it.ref == catalog.lastProject }
    return (last ?: projectScopeSelectionTarget(live, listEnvironmentId, connected)).ref
}

/**
 * RN `handleStartNewTask` (AdaptiveWorkspaceLayout.tsx:504-548) with `newTaskDestination` and
 * `newTaskNoProjectDefault` (new-task-project-selection.ts:253-305). The current thread's project wins,
 * then the thread list's filtered project, then the last project; with none, an empty catalog starts a
 * No project draft on the default machine, and otherwise the person chooses a project. A default machine the person
 * chose, or Hub, takes the project along when it has a copy of it.
 */
fun resolveNewTaskEntry(
    catalog: NewTaskCatalog,
    requestId: String,
    currentThread: GoatThreadRef? = null,
    filteredProject: NewTaskProjectRef? = null,
    listEnvironmentId: String? = null,
    filters: NewTaskListFilters = NewTaskListFilters(),
): NewTaskEntry {
    val listEnvironment = listEnvironmentId
        ?: filters.machineName?.let { name -> catalog.environments.firstOrNull { it.label == name }?.environmentId }
    val filtered = filteredProject ?: filters.projectScopeKey?.let { newTaskFilteredProject(catalog, it, listEnvironment) }
    val connectedIds = catalog.connectedEnvironments.mapTo(HashSet()) { it.environmentId }
    val current = currentThread?.let { catalog.threadProjects[it.threadId] }
    val last = catalog.project(catalog.lastProject)
    val matched = if (!catalog.useLastProject) {
        null
    } else {
        catalog.project(current) ?: catalog.project(filtered) ?: last?.takeIf { !it.isArchived }
    }
    val default = catalog.defaultMachine
    val chosenMachine = (default as? NewTaskDefaultMachine.Ready)?.takeIf { it.chosen }?.environmentId
    if (matched != null) {
        val opened = chosenMachine == null || catalog.projects.any { it.environmentId == chosenMachine } ||
            (catalog.environment(chosenMachine)?.fleet == null && chosenMachine !in catalog.pendingProjectEnvironmentIds)
        if (default is NewTaskDefaultMachine.Unavailable || !opened) return NewTaskEntry.OpenDefaultMachine(matched.ref)
        val project = if (chosenMachine != null) projectOnDefaultMachine(catalog, matched, chosenMachine) else projectScopeSelectionTarget(projectScopeOf(catalog, matched), matched.environmentId, connectedIds)
        return NewTaskEntry.Draft(
            GoatThreadDraft(requestId = requestId, environmentId = project.environmentId, projectId = project.id),
        )
    }
    val hasProjects = catalog.projects.any { !it.isScratch && !it.isArchived }
    val environment = if (hasProjects) {
        null
    } else {
        catalog.connectedEnvironments.firstOrNull { it.environmentId == listEnvironment && chosenMachine == null && default !is NewTaskDefaultMachine.Unavailable }?.environmentId ?: when (default) {
            // A relayed machine is opened by the chooser first, and an unavailable one is named there.
            is NewTaskDefaultMachine.Ready -> default.environmentId.takeIf { catalog.environment(it)?.fleet == null }
            is NewTaskDefaultMachine.Unavailable -> null
            NewTaskDefaultMachine.Unknown -> catalog.fallbackEnvironment?.environmentId
        }
    }
    return if (environment != null) {
        NewTaskEntry.Draft(
            GoatThreadDraft(requestId = requestId, environmentId = environment, projectId = NO_PROJECT_START_LOCATION_ID),
        )
    } else {
        NewTaskEntry.ChooseProject
    }
}

/**
 * The New thread action RN's dock pill, keyboard Ctrl+N and the New task shortcut run: it pushes the draft,
 * or the project chooser with `defaultMachine`, and never creates a host thread. Entry points (lane A1's dock,
 * lane 12H's keyboard and launcher shortcuts) call this; false when the destination is not registered.
 * [openDraft] is where the draft opens: the workspace detail by default; a split window's detail pane passes its own
 * (RN selectDetail into the split, AdaptiveWorkspaceLayout.tsx:547-566), drawing [NewTaskDraftDestination] there.
 */
fun GoatNavigator.startNewTask(
    catalog: NewTaskCatalog,
    filters: NewTaskListFilters = NewTaskListFilters(),
    currentThread: GoatThreadRef? = (topRoute as? GoatRoute.Thread)?.threadRef,
    requestId: String = UUID.randomUUID().toString(),
    openDraft: (GoatThreadDraft) -> Boolean = { selectDetail(GoatRoute.Thread(GoatThreadTarget.Draft(it))) },
): Boolean = when (val entry = resolveNewTaskEntry(catalog, requestId, currentThread, filters = filters)) {
    is NewTaskEntry.Draft -> openDraft(entry.draft)
    NewTaskEntry.ChooseProject -> navigate(GoatRoute.NewTaskProject(defaultMachine = true))
    is NewTaskEntry.OpenDefaultMachine -> navigate(defaultMachineRoute(entry.suggested))
}

/** Whether the phase lets a machine answer now (RN UNREACHABLE_PHASES, NewTaskRouteScreen.tsx:53). */
internal fun NewTaskConnectionPhase.canAnswer(): Boolean = this !in setOf(
    NewTaskConnectionPhase.OFFLINE,
    NewTaskConnectionPhase.ERROR,
    NewTaskConnectionPhase.RECONNECTING,
    NewTaskConnectionPhase.UNSUPPORTED,
)
