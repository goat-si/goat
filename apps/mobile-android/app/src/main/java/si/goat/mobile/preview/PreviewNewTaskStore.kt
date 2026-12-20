package si.goat.mobile.preview

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import si.goat.mobile.features.threads.AttachmentKind
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.auth.HostConnectionSummary
import si.goat.mobile.core.models.NewTaskBranch
import si.goat.mobile.core.models.NewTaskBranchPage
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskFleetMachine
import si.goat.mobile.core.models.NewTaskFleetStartRequest
import si.goat.mobile.core.models.NewTaskFleetStartResult
import si.goat.mobile.core.models.NewTaskFleetStatus
import si.goat.mobile.core.models.NewTaskModelCatalog
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskPullRequestHead
import si.goat.mobile.core.models.NewTaskStartRequest
import si.goat.mobile.core.models.NewTaskStarted
import si.goat.mobile.core.models.NewTaskUploadedAttachment

/**
 * Demo projects, branches and models for the new-task flow in Preview/Demo mode only. Starting a task creates a
 * demo thread through [createThread] and sends the first message with [sendFirstMessage].
 */
internal class PreviewNewTaskStore(
    hosts: List<HostConnectionSummary>,
    private val createThread: suspend (title: String) -> String?,
    private val sendFirstMessage: suspend (threadId: String, text: String, selection: ComposerSelection, attachments: List<ComposerAttachment>) -> CoreActionResult,
    private val placeThread: (threadId: String, environmentId: String, environmentName: String, projectName: String) -> Unit,
) {
    private val projects = listOf(
        project("host-mac-lan", "goat", "goat", "/Users/dev/src/goat", "github.com/goat-si/goat"),
        project("host-mac-lan", "docs-site", "docs-site", "/Users/dev/src/docs-site", "github.com/goat-si/docs-site"),
        project("host-mac-lan", "goat-fix-relay", "fix-relay", "/Users/dev/.goat2/worktrees/goat/fix-relay", null),
        project("host-cc03-ts", "goat", "goat", "/home/dev/goat", "github.com/goat-si/goat"),
        project("host-cc03-ts", "pen", "pen", "/home/dev/pen", "github.com/goat-si/pen"),
        // A machine of the Mac's fleet, reached through the Mac.
        project(STUDIO_FLEET_ID, "goat", "goat", "/Users/studio/goat", "github.com/goat-si/goat"),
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
            } + NewTaskEnvironment(
                environmentId = STUDIO_FLEET_ID,
                label = "Studio 2",
                phase = NewTaskConnectionPhase.CONNECTED,
                fleet = NewTaskFleetMachine("host-mac-lan", NewTaskFleetStatus.ONLINE),
            ),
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
        val defaultSelection = models.firstOrNull()?.let { first ->
            ComposerSelection(
                modelId = first.id,
                modelLabel = first.label,
                effort = first.efforts.firstOrNull().orEmpty(),
                mode = first.modes.firstOrNull().orEmpty(),
            )
        }
        return CoreValueResult.Success(NewTaskModelCatalog(models, defaultSelection))
    }

    fun branches(environmentId: String, projectId: String, query: String, cursor: String?): CoreValueResult<NewTaskBranchPage> {
        val project = find(environmentId, projectId)
            ?: return CoreValueResult.Failure("This project is not on that environment.")
        val current = currentBranches[project.environmentId + "/" + project.id] ?: "goat2"
        val names = listOf("main", "goat2", "goat2_native_android_trunk", "feature/new-task-drafts")
        val all = names.map { NewTaskBranch(name = it, current = it == current, isDefault = it == "main") } +
            NewTaskBranch(name = "origin/main", isRemote = true)
        val matching = all.filter { query.isEmpty() || it.name.contains(query, ignoreCase = true) }
        val start = cursor?.toIntOrNull() ?: 0
        val page = matching.drop(start).take(PAGE_SIZE)
        val next = (start + PAGE_SIZE).takeIf { it < matching.size }?.toString()
        return CoreValueResult.Success(NewTaskBranchPage(page, next))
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
        return when (val sent = sendFirstMessage(threadId, request.text, request.selection, request.attachments)) {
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

    /** Demo Reconnect now: the machine comes back. */
    fun reconnect(environmentId: String): CoreActionResult {
        _catalog.update { catalog ->
            catalog.copy(environments = catalog.environments.map { if (it.environmentId == environmentId) it.copy(phase = NewTaskConnectionPhase.CONNECTED, connectionError = null) else it })
        }
        return CoreActionResult.Accepted
    }

    /** Demo fleet machine options: its projects are already in the catalog. */
    fun openFleetMachine(machineEnvironmentId: String): CoreValueResult<Unit> =
        if (_catalog.value.environment(machineEnvironmentId)?.fleet != null) {
            CoreValueResult.Success(Unit)
        } else {
            CoreValueResult.Failure("That machine is not in this host's fleet.")
        }

    /** Demo uploads: every attachment gets a relay reference. */
    fun uploadForFleet(attachments: List<ComposerAttachment>): CoreValueResult<List<NewTaskUploadedAttachment>> =
        CoreValueResult.Success(attachments.map { NewTaskUploadedAttachment(it.id, "relay/" + it.id) })

    /** Demo relayed start: a demo thread on the relaying host's side with its first message. */
    suspend fun startOnFleet(request: NewTaskFleetStartRequest): NewTaskFleetStartResult {
        val transport = _catalog.value.environment(request.transportEnvironmentId)
            ?: return NewTaskFleetStartResult.Refused("That machine's relay is not paired with this device.")
        val title = request.text.lineSequence().firstOrNull { it.isNotBlank() }?.trim()?.take(80) ?: "New thread"
        val threadId = createThread(title) ?: return NewTaskFleetStartResult.UnknownOutcome("The relay did not answer.")
        placeThread(threadId, transport.environmentId, transport.label, find(request.machineEnvironmentId, request.projectId)?.title ?: "No project")
        val attachments = request.uploadedAttachments.map {
            ComposerAttachment(it.attachmentId, it.attachmentId, AttachmentKind.FILE, "")
        }
        return when (val sent = sendFirstMessage(threadId, request.text, request.selection, attachments)) {
            CoreActionResult.Accepted, is CoreActionResult.QueuedOffline -> NewTaskFleetStartResult.Started(threadId)
            is CoreActionResult.Unavailable -> NewTaskFleetStartResult.UnknownOutcome(sent.reason)
            is CoreActionResult.Rejected -> NewTaskFleetStartResult.Refused(sent.message)
        }
    }

    /** Demo: thread-m3b on the Mac is linked to goat-si/goat#6423. */
    fun pullRequestThread(environmentId: String, repository: String, number: Int): CoreValueResult<String?> =
        CoreValueResult.Success("thread-m3b".takeIf { environmentId == "host-mac-lan" && repository == "goat-si/goat" && number == 6423 })

    /** Demo: goat-si/goat pull requests have a head branch; other repositories are not found. */
    fun pullRequestHead(repository: String, number: Int): CoreValueResult<NewTaskPullRequestHead> =
        if (repository == "goat-si/goat") {
            CoreValueResult.Success(NewTaskPullRequestHead("pr-$number", "https://github.com/$repository/pull/$number"))
        } else {
            CoreValueResult.Failure("Pull request #$number was not found.")
        }

    private companion object {
        const val PAGE_SIZE = 50
        const val STUDIO_FLEET_ID = "fleet:host-mac-lan:studio2"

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
