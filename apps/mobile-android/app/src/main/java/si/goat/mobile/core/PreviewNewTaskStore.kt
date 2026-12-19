package si.goat.mobile.core

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update

/**
 * Demo projects, branches and models for the new-task flow in Preview/Demo mode only. Starting a task creates a
 * demo thread through [createThread] and sends the first message with [sendFirstMessage].
 */
internal class PreviewNewTaskStore(
    hosts: List<HostConnectionSummary>,
    private val createThread: suspend (title: String) -> String?,
    private val sendFirstMessage: suspend (NewTaskStartRequest, String) -> CoreActionResult,
    private val placeThread: (threadId: String, environmentId: String, environmentName: String, projectName: String) -> Unit,
) {
    private val projects = listOf(
        project("host-mac-lan", "goat", "goat", "/Users/dev/src/goat", "github.com/goat-si/goat"),
        project("host-mac-lan", "docs-site", "docs-site", "/Users/dev/src/docs-site", "github.com/goat-si/docs-site"),
        project("host-mac-lan", "goat-fix-relay", "fix-relay", "/Users/dev/.goat2/worktrees/goat/fix-relay", null),
        project("host-cc03-ts", "goat", "goat", "/home/dev/goat", "github.com/goat-si/goat"),
        project("host-cc03-ts", "pen", "pen", "/home/dev/pen", "github.com/goat-si/pen"),
    )

    private val _catalog = MutableStateFlow(
        NewTaskCatalog(
            attached = true,
            hasConnections = hosts.isNotEmpty(),
            hasLoadedProjects = true,
            environments = hosts.map {
                NewTaskEnvironment(
                    environmentId = it.id,
                    label = it.name,
                    phase = if (it.isOnline) NewTaskConnectionPhase.CONNECTED else NewTaskConnectionPhase.OFFLINE,
                )
            },
            projects = projects,
            threadProjects = mapOf(
                "thread-m3b" to NewTaskProjectRef("host-mac-lan", "goat"),
                "thread-fold-layout" to NewTaskProjectRef("host-mac-lan", "goat"),
                "thread-pen-relay" to NewTaskProjectRef("host-cc03-ts", "goat"),
                "thread-memory-trim" to NewTaskProjectRef("host-cc03-ts", "pen"),
            ),
            lastProject = NewTaskProjectRef("host-mac-lan", "goat"),
        ),
    )
    val catalog: StateFlow<NewTaskCatalog> = _catalog.asStateFlow()

    private val currentBranches = HashMap<String, String>()

    private fun find(environmentId: String, projectId: String) =
        projects.firstOrNull { it.environmentId == environmentId && it.id == projectId }

    fun models(environmentId: String, projectId: String): CoreValueResult<NewTaskModelCatalog> {
        if (_catalog.value.environment(environmentId)?.phase != NewTaskConnectionPhase.CONNECTED) {
            return CoreValueResult.Failure("This environment is offline.", isUnavailable = true)
        }
        val models = PreviewFixtures.defaultModels
        return CoreValueResult.Success(NewTaskModelCatalog(models, ComposerSelection()))
    }

    fun branches(environmentId: String, projectId: String): CoreValueResult<List<NewTaskBranch>> {
        val project = find(environmentId, projectId)
            ?: return CoreValueResult.Failure("This project is not on that environment.")
        val current = currentBranches[project.environmentId + "/" + project.id] ?: "goat2"
        val names = listOf("main", "goat2", "goat2_native_android_trunk", "feature/new-task-drafts")
        return CoreValueResult.Success(
            names.map { NewTaskBranch(name = it, current = it == current, isDefault = it == "main") } +
                NewTaskBranch(name = "origin/main", isRemote = true),
        )
    }

    fun checkout(environmentId: String, projectId: String, branch: String): CoreValueResult<NewTaskBranch> {
        val project = find(environmentId, projectId)
            ?: return CoreValueResult.Failure("This project is not on that environment.")
        currentBranches[project.environmentId + "/" + project.id] = branch
        return CoreValueResult.Success(NewTaskBranch(name = branch, current = true, isDefault = branch == "main"))
    }

    suspend fun start(request: NewTaskStartRequest): CoreValueResult<NewTaskStarted> {
        val environment = _catalog.value.environment(request.environmentId)
            ?: return CoreValueResult.Failure("That environment is not paired with this device.")
        val title = request.text.lineSequence().firstOrNull { it.isNotBlank() }?.trim()?.take(80) ?: "New thread"
        val threadId = createThread(title) ?: return CoreValueResult.Failure("The host returned no thread ID.")
        val projectName = find(request.environmentId, request.projectId)?.title ?: "No project"
        placeThread(threadId, environment.environmentId, environment.label, projectName)
        return when (val sent = sendFirstMessage(request, threadId)) {
            CoreActionResult.Accepted -> CoreValueResult.Success(NewTaskStarted(environment.environmentId, threadId))
            is CoreActionResult.QueuedOffline -> CoreValueResult.Success(NewTaskStarted(environment.environmentId, threadId, queued = true))
            is CoreActionResult.Unavailable -> CoreValueResult.Failure(sent.reason, isUnavailable = true)
            is CoreActionResult.Rejected -> CoreValueResult.Failure(sent.message)
        }
    }

    fun remember(ref: NewTaskProjectRef): CoreActionResult {
        _catalog.update { it.copy(lastProject = ref) }
        return CoreActionResult.Accepted
    }

    private companion object {
        fun project(environmentId: String, id: String, title: String, root: String, repository: String?) = NewTaskProject(
            environmentId = environmentId,
            id = id,
            title = title,
            workspaceRoot = root,
            scopeKey = repository ?: "$environmentId:$id",
            repositoryKey = repository,
        )
    }
}
