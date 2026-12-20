package si.goat.mobile.core.auth

import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.library.projects.ApprovalKeyBindResult
import si.goat.mobile.features.library.projects.ApproveQrPayload
import si.goat.mobile.features.library.projects.BindApprovalKeyRequest
import si.goat.mobile.features.library.projects.CheckoutKey
import si.goat.mobile.features.library.projects.CloudAccountSnapshot
import si.goat.mobile.features.library.projects.CloudAccountStatus
import si.goat.mobile.features.library.projects.CloudRunCard
import si.goat.mobile.features.library.projects.CloudRunPhase
import si.goat.mobile.features.library.projects.IncomingShareDraft
import si.goat.mobile.features.library.projects.MeshApprovalRequest
import si.goat.mobile.features.library.projects.MeshInspect
import si.goat.mobile.features.library.projects.PhoneApprovalContext
import si.goat.mobile.features.library.projects.ProjectCheckout
import si.goat.mobile.features.library.projects.ProjectGroup
import si.goat.mobile.features.library.projects.ProjectThreadRef
import si.goat.mobile.features.library.projects.TempWebApprovalRequest
import si.goat.mobile.features.library.projects.WebInspect
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.features.threads.ComposerAttachHostCalls
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerFileAttachmentCapability
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.git.LiveGitHostCalls
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientActions
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog
import si.goat.mobile.features.notes.LiveNotesHostCalls
import si.goat.mobile.core.models.NewTaskBranch
import si.goat.mobile.core.models.NewTaskBranchPage
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskConnectionPhase
import si.goat.mobile.core.models.NewTaskEnvironment
import si.goat.mobile.core.models.NewTaskFleetStartRequest
import si.goat.mobile.core.models.NewTaskFleetStartResult
import si.goat.mobile.core.models.NewTaskModelCatalog
import si.goat.mobile.core.models.NewTaskProject
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskPullRequestHead
import si.goat.mobile.core.models.NewTaskStartRequest
import si.goat.mobile.core.models.NewTaskStarted
import si.goat.mobile.core.models.NewTaskUploadedAttachment
import si.goat.mobile.core.models.NewTaskWorkspaceMode
import si.goat.mobile.core.models.PaletteProject
import si.goat.mobile.features.usage.ScopedLedgerResultStatus
import si.goat.mobile.features.usage.ScopedUsageLedgerData
import si.goat.mobile.core.models.ThreadMessageSearchMatch
import si.goat.mobile.features.threads.ThreadPersistenceState
import si.goat.mobile.features.usage.UsageFleetMachine
import si.goat.mobile.features.usage.UsageFleetOverview
import si.goat.mobile.features.usage.UsageFleetThread
import si.goat.mobile.features.usage.UsageFleetThreadState
import si.goat.mobile.features.usage.UsageMachineLedgerReport
import si.goat.mobile.features.usage.UsageMachineLedgerStatus
import si.goat.mobile.features.usage.UsageResetCreditOutcome
import si.goat.mobile.features.usage.UsageScopedTarget
import si.goat.mobile.features.usage.UsageSnapshotData
import si.goat.mobile.features.usage.UsageWindowRequest
import si.goat.mobile.core.models.resolveNewTaskInteractionMode

/**
 * Live implementation of [Wave12GCloudCoreCalls], [ComposerAttachHostCalls], NewTask catalog + 12
 * host calls, Command Palette calls, extended Usage calls, and thread history/fork RPCs.
 */
internal class LiveCloudAndNewTaskCalls(
    private val runtime: LiveGoatCoreClientRuntime,
    private val actions: LiveGoatCoreClientActions,
    private val cloudAuth: LiveCloudAuthAndQrController,
    private val reconnectHost: suspend (String) -> CoreActionResult,
    private val loadUsageSummary: suspend (UsageWindowRequest, Set<String>?, Boolean) -> CoreValueResult<UsageSnapshotData>,
) : Wave12GCloudCoreCalls, ComposerAttachHostCalls {

    private val lastProjectFlow = MutableStateFlow<NewTaskProjectRef?>(null)
    private val persistenceByThread = ConcurrentHashMap<String, Boolean>()
    private val pendingShares = ConcurrentHashMap<String, IncomingShareDraft>()
    private val oldestLoadedSeqByThread = ConcurrentHashMap<String, Long>()
    private val inFlightOlderHistoryThreads = ConcurrentHashMap.newKeySet<String>()
    private val fleetProjectsVersion = MutableStateFlow(0L)
    private val fleetProjectsByEnv = ConcurrentHashMap<String, List<NewTaskProject>>()
    private val fleetModelsByEnv = ConcurrentHashMap<String, List<ComposerModelOption>>()
    private val fleetDefaultSelectionByEnv = ConcurrentHashMap<String, ComposerSelection>()

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    // ---- NewTask Catalog + 12 Calls ----

    val newTaskCatalog: StateFlow<NewTaskCatalog> = combine(
        runtime.workspaceFlow,
        runtime.frames.projectsVersion,
        runtime.newTaskCatalogFlow,
        lastProjectFlow,
        fleetProjectsVersion,
    ) { workspace, _, runtimeCatalog, lastProject, _ ->
        val fleetByEnvId = runtimeCatalog.environments.associateBy { it.environmentId }
        val envs = workspace.hosts.map { host ->
            val phase = when {
                host.isOnline || runtime.isConnected(host.id) -> NewTaskConnectionPhase.CONNECTED
                host.authExpired -> NewTaskConnectionPhase.ERROR
                else -> NewTaskConnectionPhase.OFFLINE
            }
            NewTaskEnvironment(
                environmentId = host.id,
                label = host.name,
                phase = phase,
                statusText = fleetByEnvId[host.id]?.statusText ?: host.routeKind.label,
                fleet = fleetByEnvId[host.id]?.fleet,
                canOperate = phase == NewTaskConnectionPhase.CONNECTED,
                canWriteSourceControl = phase == NewTaskConnectionPhase.CONNECTED,
            )
        }
        val frameProjects = runtime.frames.allProjects().map { (envId, proj) ->
            NewTaskProject(
                environmentId = envId,
                id = proj.id,
                title = proj.title,
                workspaceRoot = proj.workspaceRoot,
                isArchived = proj.archived,
            )
        }
        val seenKeys = frameProjects.mapTo(HashSet()) { it.environmentId to it.id }
        val hydratedFleetProjects = fleetProjectsByEnv.values.flatten().filter { (it.environmentId to it.id) !in seenKeys }
        val projects = frameProjects + hydratedFleetProjects
        val threadProjects = buildMap<String, NewTaskProjectRef> {
            for (thread in workspace.threads) {
                val parsed = HostScopedThreadId.parse(thread.id, thread.environmentId)
                val match = projects.firstOrNull {
                    it.environmentId == parsed.environmentId && it.title == thread.projectName
                }
                if (match != null) put(parsed.threadId, match.ref)
            }
        }
        NewTaskCatalog(
            attached = true,
            isLoadingConnections = workspace.isLoading,
            hasConnections = envs.isNotEmpty(),
            hasLoadedProjects = projects.isNotEmpty() || envs.none { it.phase == NewTaskConnectionPhase.CONNECTED },
            environments = envs,
            projects = projects,
            threadProjects = threadProjects,
            lastProject = lastProject,
            useLastProject = true,
        )
    }.stateIn(runtime.scope, SharingStarted.Eagerly, NewTaskCatalog(attached = true))

    suspend fun loadNewTaskModels(environmentId: String, projectId: String): CoreValueResult<NewTaskModelCatalog> {
        val models = runtime.frames.usageAndCatalog.availableModels(environmentId)
            .ifEmpty { fleetModelsByEnv[environmentId].orEmpty() }
        val defaultSelection = fleetDefaultSelectionByEnv[environmentId]
            ?.takeIf { sel -> models.any { it.id == sel.modelId } }
            ?: models.firstOrNull()?.let {
                ComposerSelection(modelId = it.id, modelLabel = it.label, providerInstanceId = it.providerInstanceId)
            }
        return CoreValueResult.Success(NewTaskModelCatalog(models = models, defaultSelection = defaultSelection))
    }

    private fun resolveAbsoluteProjectCwd(environmentId: String, projectId: String): String? =
        runtime.frames.projectsForEnvironment(environmentId)
            .firstOrNull { it.id == projectId }?.workspaceRoot?.trim()?.takeIf { it.isNotEmpty() && it != "." }
            ?: fleetProjectsByEnv[environmentId]?.firstOrNull { it.id == projectId }?.workspaceRoot?.trim()?.takeIf { it.isNotEmpty() && it != "." }

    suspend fun loadNewTaskBranches(
        environmentId: String,
        projectId: String,
        query: String,
        cursor: String?,
    ): CoreValueResult<NewTaskBranchPage> {
        val cwd = resolveAbsoluteProjectCwd(environmentId, projectId)
            ?: return CoreValueResult.Failure("Project workspace path is not loaded yet.")
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(environmentId)
        val params = JSONObject().apply {
            put("cwd", cwd)
            machineRef?.let { put("machine", it) }
            if (query.isNotBlank()) put("query", query)
            cursor?.toIntOrNull()?.let { put("cursor", it) }
            put("limit", 100)
        }
        return when (val res = runtime.performCanonicalRpc(transportEnv, LiveGitHostCalls.METHOD_LIST_REFS, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val payload = root.optJSONObject("listRefs") ?: root
                val arr = payload.optJSONArray("refs") ?: payload.optJSONArray("branches") ?: JSONArray()
                val branches = buildList(arr.length()) {
                    for (i in 0 until arr.length()) {
                        val b = arr.optJSONObject(i) ?: continue
                        val name = b.optString("name").ifBlank { continue }
                        add(
                            NewTaskBranch(
                                name = name,
                                current = b.optBoolean("current", false),
                                isDefault = b.optBoolean("isDefault", false),
                                isRemote = b.optBoolean("isRemote", false),
                                worktreePath = if (b.isNull("worktreePath")) null else b.optString("worktreePath").ifBlank { null },
                            ),
                        )
                    }
                }
                val next = if (payload.isNull("nextCursor")) null else payload.optString("nextCursor").ifBlank { null }
                CoreValueResult.Success(NewTaskBranchPage(branches = branches, nextCursor = next))
            }
        }
    }

    suspend fun checkoutNewTaskBranch(
        environmentId: String,
        projectId: String,
        branch: String,
    ): CoreValueResult<NewTaskBranch> {
        val cwd = resolveAbsoluteProjectCwd(environmentId, projectId)
            ?: return CoreValueResult.Failure("Project workspace path is not loaded yet.")
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(environmentId)
        val params = JSONObject().apply {
            put("cwd", cwd)
            put("branch", branch)
            machineRef?.let { put("machine", it) }
        }
        return when (val res = runtime.performCanonicalRpc(transportEnv, LiveGitHostCalls.METHOD_GIT_CHECKOUT_BRANCH, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(NewTaskBranch(name = branch, current = true))
        }
    }

    private fun buildStartModelSelectionJson(
        environmentId: String,
        fallbackEnvironmentId: String?,
        selection: ComposerSelection,
    ): JSONObject? {
        val modelId = selection.modelId.trim()
        if (modelId.isEmpty()) return null
        val inst = selection.providerInstanceId?.takeIf { it.isNotBlank() }
            ?: runtime.frames.usageAndCatalog.providerInstanceId(environmentId, modelId)
            ?: fleetModelsByEnv[environmentId]?.firstOrNull { it.id == modelId }?.providerInstanceId
            ?: fallbackEnvironmentId?.let { runtime.frames.usageAndCatalog.providerInstanceId(it, modelId) }
        if (inst.isNullOrBlank()) return null
        return JSONObject().apply {
            put("instanceId", inst)
            put("model", modelId)
            val effortWire = LiveGoatCoreClientUsageAndCatalog.mapEffortToWire(selection.effort)
            if (effortWire != null) {
                put(
                    "options",
                    JSONArray().put(
                        JSONObject()
                            .put("id", "reasoningEffort")
                            .put("value", effortWire),
                    ),
                )
            }
        }
    }

    private fun buildStartWorkspaceStrategyJson(
        mode: NewTaskWorkspaceMode,
        branch: String?,
        startFromOrigin: Boolean,
    ): JSONObject = JSONObject().apply {
        val cleanBranch = branch?.trim()?.takeIf { it.isNotEmpty() }
        if (mode == NewTaskWorkspaceMode.WORKTREE) {
            put("type", "worktree")
            // S9-03: Rust WorkspaceStrategy::Worktree expects baseRef for the base branch, not branch.
            cleanBranch?.let { put("baseRef", it) }
            put("startFromOrigin", startFromOrigin)
        } else {
            put("type", "root")
            cleanBranch?.let { put("branch", it) }
        }
    }

    suspend fun startNewTask(request: NewTaskStartRequest): CoreValueResult<NewTaskStarted> {
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(request.environmentId)
        val effectiveCwd = request.worktreePath?.trim()?.takeIf { it.isNotEmpty() }
            ?: request.workspaceRoot.trim().takeIf { it.isNotEmpty() && it != "." }
        val encodedAttachments = request.attachments.mapNotNull { LiveGoatCoreClientUsageAndCatalog.encodeAttachmentWire(it) }
        val baseText = request.text.trim()
        val effectiveText = if (
            request.workspaceMode == NewTaskWorkspaceMode.WORKTREE &&
            !request.pullRequestReference.isNullOrBlank() &&
            !baseText.contains(request.pullRequestReference.trim())
        ) {
            val ref = request.pullRequestReference.trim()
            if (baseText.isEmpty()) ref else "$baseText\n\nPR: $ref"
        } else {
            baseText
        }
        val params = JSONObject().apply {
            put("kind", "user")
            machineRef?.let { put("machine", it) }
            if (request.projectId.isNotBlank()) put("projectId", request.projectId)
            if (!effectiveCwd.isNullOrBlank()) put("cwd", effectiveCwd)
            if (effectiveText.isNotBlank()) put("text", effectiveText)
            if (encodedAttachments.isNotEmpty()) put("attachments", JSONArray(encodedAttachments))
            put("runtimeMode", request.runtimeMode.wire)
            put("interactionMode", resolveNewTaskInteractionMode(request.interactionMode).wire)
            put(
                "workspaceStrategy",
                buildStartWorkspaceStrategyJson(
                    mode = request.workspaceMode,
                    branch = request.branch,
                    startFromOrigin = request.startFromOrigin,
                ),
            )
            buildStartModelSelectionJson(request.environmentId, transportEnv, request.selection)
                ?.let { put("modelSelection", it) }
        }
        return when (val res = runtime.performCanonicalRpc(transportEnv, LiveGoatCoreClient.METHOD_START_THREAD, params, request.requestId)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val tid = runCatching { JSONObject(res.value).optString("threadId") }.getOrDefault("")
                if (tid.isBlank()) CoreValueResult.Failure("Host returned no thread ID.")
                else CoreValueResult.Success(NewTaskStarted(request.environmentId, tid))
            }
        }
    }

    suspend fun rememberNewTaskProject(ref: NewTaskProjectRef): CoreActionResult {
        lastProjectFlow.value = ref
        return CoreActionResult.Accepted
    }

    suspend fun findPullRequestThread(
        environmentId: String,
        projectId: String,
        repository: String,
        number: Int,
    ): CoreValueResult<String?> {
        val cwd = resolveAbsoluteProjectCwd(environmentId, projectId)
            ?: return CoreValueResult.Failure("Project workspace path is not loaded yet.")
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(environmentId)
        val params = JSONObject().apply {
            put("cwd", cwd)
            put("pullRequest", JSONObject().put("host", "github.com").put("repository", repository).put("number", number))
            machineRef?.let { put("machine", it) }
        }
        return when (val res = runtime.performCanonicalRpc(transportEnv, "pull_request_linked_threads", params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull()
                val payload = root?.optJSONObject("pullRequestLinkedThreads") ?: root
                val arr = payload?.optJSONArray("threads")
                val id = (0 until (arr?.length() ?: 0)).firstNotNullOfOrNull { idx ->
                    val t = arr?.optJSONObject(idx) ?: return@firstNotNullOfOrNull null
                    if (t.isNull("archivedAt") || t.optString("archivedAt").isBlank()) t.optString("id").ifBlank { null } else null
                }
                CoreValueResult.Success(id)
            }
        }
    }

    suspend fun loadPullRequestHead(
        environmentId: String,
        projectId: String,
        repository: String,
        number: Int,
    ): CoreValueResult<NewTaskPullRequestHead> {
        val cwd = resolveAbsoluteProjectCwd(environmentId, projectId)
            ?: return CoreValueResult.Failure("Project workspace path is not loaded yet.")
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(environmentId)
        val params = JSONObject().apply {
            put("cwd", cwd)
            put("pullRequest", JSONObject().put("host", "github.com").put("repository", repository).put("number", number))
            put("includeDetail", true)
            machineRef?.let { put("machine", it) }
        }
        return when (val res = runtime.performCanonicalRpc(transportEnv, LiveGoatCoreClientDevSurfaces.METHOD_PR_GET, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val detailObj = root.optJSONObject("pullRequestDetail")
                val summaryObj = detailObj?.optJSONObject("summary")
                    ?: root.optJSONObject("pullRequest")
                    ?: root.optJSONObject("detail")
                    ?: detailObj
                    ?: root
                val headBranch = summaryObj.optString("headBranch").ifBlank {
                    detailObj?.optString("headBranch").orEmpty().ifBlank { "main" }
                }
                val url = summaryObj.optString("url").ifBlank {
                    detailObj?.optString("url").orEmpty()
                }
                CoreValueResult.Success(
                    NewTaskPullRequestHead(
                        headBranch = headBranch,
                        url = url,
                    ),
                )
            }
        }
    }

    suspend fun prepareFleetStartAttachments(
        transportEnvironmentId: String,
        requestId: String,
        attachments: List<ComposerAttachment>,
    ): CoreValueResult<List<NewTaskUploadedAttachment>> =
        if (attachments.isEmpty()) {
            CoreValueResult.Success(emptyList())
        } else {
            val alreadyUploaded = attachments.mapNotNull { att ->
                val id = att.id.trim()
                val name = att.name.trim()
                val mime = att.mimeType?.trim().orEmpty()
                val size = att.sizeBytes ?: 0L
                if (id.isNotEmpty() && name.isNotEmpty() && mime.isNotEmpty() && size > 0L) {
                    val encoded = LiveGoatCoreClientUsageAndCatalog.encodeAttachmentWire(att)?.toString() ?: ""
                    NewTaskUploadedAttachment(attachmentId = id, reference = encoded)
                } else {
                    null
                }
            }
            if (alreadyUploaded.size == attachments.size) {
                CoreValueResult.Success(alreadyUploaded)
            } else {
                CoreValueResult.Failure(
                    "Uploading uncached attachments for remote fleet thread starts requires an uploaded attachment reference.",
                    isUnavailable = false,
                )
            }
        }

    suspend fun startFleetThread(request: NewTaskFleetStartRequest): NewTaskFleetStartResult {
        val effectiveCwd = request.worktreePath?.trim()?.takeIf { it.isNotEmpty() }
            ?: request.workspaceRoot.trim().takeIf { it.isNotEmpty() && it != "." }
        val attachmentsArr = JSONArray().apply {
            for (att in request.uploadedAttachments) {
                val parsedObj = runCatching { JSONObject(att.reference) }.getOrNull()
                if (parsedObj != null && parsedObj.has("id") && parsedObj.has("type")) {
                    put(parsedObj)
                } else if (att.attachmentId.isNotBlank()) {
                    put(JSONObject().put("type", "file").put("id", att.attachmentId).put("name", att.attachmentId))
                }
            }
        }
        val params = JSONObject().apply {
            put("kind", "user")
            put("machine", runtime.machineRefJson(request.machineEnvironmentId))
            if (request.projectId.isNotBlank()) put("projectId", request.projectId)
            if (!effectiveCwd.isNullOrBlank()) put("cwd", effectiveCwd)
            if (request.text.isNotBlank()) put("text", request.text.trim())
            if (attachmentsArr.length() > 0) put("attachments", attachmentsArr)
            put("runtimeMode", request.runtimeMode.wire)
            put("interactionMode", resolveNewTaskInteractionMode(request.interactionMode).wire)
            put(
                "workspaceStrategy",
                buildStartWorkspaceStrategyJson(
                    mode = request.workspaceMode,
                    branch = request.branch,
                    startFromOrigin = request.startFromOrigin,
                ),
            )
            buildStartModelSelectionJson(
                environmentId = request.machineEnvironmentId,
                fallbackEnvironmentId = request.transportEnvironmentId,
                selection = request.selection,
            )?.let { put("modelSelection", it) }
        }
        return when (val res = runtime.performCanonicalRpc(request.transportEnvironmentId, LiveGoatCoreClient.METHOD_START_THREAD, params, request.commandId)) {
            is CoreValueResult.Failure -> if (res.isUnavailable) NewTaskFleetStartResult.UnknownOutcome(res.message) else NewTaskFleetStartResult.Refused(res.message)
            is CoreValueResult.Success -> {
                val tid = runCatching { JSONObject(res.value).optString("threadId") }.getOrDefault("")
                if (tid.isBlank()) NewTaskFleetStartResult.UnknownOutcome("Host did not return thread ID.")
                else NewTaskFleetStartResult.Started(tid)
            }
        }
    }

    suspend fun reconnectNewTaskEnvironment(environmentId: String): CoreActionResult = reconnectHost(environmentId)

    suspend fun openNewTaskFleetMachine(transportEnvironmentId: String, machineEnvironmentId: String): CoreValueResult<Unit> {
        val params = JSONObject().put("machine", runtime.machineRefJson(machineEnvironmentId))
        return when (val res = runtime.performCanonicalRpc(transportEnvironmentId, LiveNotesHostCalls.METHOD_GET_MACHINE_NEW_THREAD_OPTIONS, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                hydrateFleetMachineOptions(machineEnvironmentId, res.value)
                CoreValueResult.Success(Unit)
            }
        }
    }

    internal fun hydrateFleetMachineOptions(machineEnvironmentId: String, rawJson: String) {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return
        val options = root.optJSONObject("machineNewThreadOptions")
            ?: root.optJSONObject("options")
            ?: root
        val projectsArr = options.optJSONArray("projects")
        if (projectsArr != null) {
            val parsedProjects = buildList(projectsArr.length()) {
                for (i in 0 until projectsArr.length()) {
                    val p = projectsArr.optJSONObject(i) ?: continue
                    val id = p.optString("id", "").trim()
                    if (id.isEmpty()) continue
                    add(
                        NewTaskProject(
                            environmentId = machineEnvironmentId,
                            id = id,
                            title = p.optString("title", id).trim().ifEmpty { id },
                            workspaceRoot = p.optString("workspaceRoot", "").trim(),
                            isArchived = p.optBoolean("archived", false),
                        ),
                    )
                }
            }
            fleetProjectsByEnv[machineEnvironmentId] = parsedProjects
            fleetProjectsVersion.value += 1L
        }
        val providersArr = options.optJSONArray("providers")
        if (providersArr != null) {
            runtime.frames.usageAndCatalog.handleProvidersFrame(
                machineEnvironmentId,
                JSONObject().put("providers", providersArr),
            )
            val catalogModels = runtime.frames.usageAndCatalog.availableModels(machineEnvironmentId)
            if (catalogModels.isNotEmpty()) {
                fleetModelsByEnv[machineEnvironmentId] = catalogModels
            }
        }
        val modelsArr = options.optJSONArray("models")
        if (modelsArr != null && fleetModelsByEnv[machineEnvironmentId].isNullOrEmpty()) {
            val parsedModels = buildList(modelsArr.length()) {
                for (i in 0 until modelsArr.length()) {
                    val m = modelsArr.optJSONObject(i) ?: continue
                    val slug = m.optString("slug", m.optString("id", "")).trim()
                    if (slug.isEmpty()) continue
                    val label = m.optString("name", m.optString("displayName", slug)).trim().ifEmpty { slug }
                    val providerLabel = m.optString("provider", m.optString("driver", "")).trim().ifEmpty { "Provider" }
                    val instanceId = m.optString("providerInstanceId", m.optString("instanceId", "")).trim().ifEmpty { null }
                    add(
                        ComposerModelOption(
                            id = slug,
                            label = label,
                            provider = providerLabel,
                            providerInstanceId = instanceId,
                            efforts = emptyList(),
                            modes = listOf("Code", "Plan", "Auto"),
                        ),
                    )
                }
            }
            if (parsedModels.isNotEmpty()) {
                fleetModelsByEnv[machineEnvironmentId] = parsedModels
            }
        }
        val defaultObj = options.optJSONObject("defaultModelSelection") ?: options.optJSONObject("defaultSelection")
        if (defaultObj != null) {
            val modelId = defaultObj.optString("model", defaultObj.optString("modelId", "")).trim()
            val instanceId = defaultObj.optString("instanceId", defaultObj.optString("providerInstanceId", "")).trim().ifEmpty { null }
            if (modelId.isNotEmpty()) {
                fleetDefaultSelectionByEnv[machineEnvironmentId] = ComposerSelection(
                    modelId = modelId,
                    modelLabel = modelId,
                    providerInstanceId = instanceId,
                )
            }
        }
    }

    suspend fun rememberNewTaskExecutionMachine(hostEnvironmentId: String, machineEnvironmentId: String): CoreActionResult =
        actions.rpcToAction(
            hostEnvironmentId,
            "update_settings",
            JSONObject().put("defaultExecutionMachine", machineEnvironmentId),
        )

    // ---- Command Palette, Extended Usage & Thread Fork / History ----

    suspend fun loadPaletteProjects(): CoreValueResult<List<PaletteProject>> {
        val projects = runtime.frames.allProjects().map { (envId, proj) ->
            PaletteProject(
                environmentId = envId,
                id = proj.id,
                title = proj.title,
                workspaceRoot = proj.workspaceRoot,
                pinned = proj.pinned,
                archived = proj.archived,
            )
        }
        return CoreValueResult.Success(projects)
    }

    suspend fun searchThreadMessages(
        environmentIds: List<String>,
        query: String,
    ): CoreValueResult<List<ThreadMessageSearchMatch>> =
        searchThreadMessagesScoped(
            environmentIds = environmentIds,
            query = query,
            scope = null,
            threadId = null,
            projectIds = null,
        )

    suspend fun searchThreadMessagesScoped(
        environmentIds: List<String>,
        query: String,
        scope: String? = null,
        threadId: String? = null,
        projectIds: List<String>? = null,
    ): CoreValueResult<List<ThreadMessageSearchMatch>> {
        val targets = environmentIds.ifEmpty { runtime.workspaceFlow.value.hosts.map { it.id } }.distinct()
        if (targets.isEmpty()) return CoreValueResult.Success(emptyList())
        val trimmedQuery = query.trim().take(200)
        if (trimmedQuery.codePointCount(0, trimmedQuery.length) < 2) {
            return CoreValueResult.Success(emptyList())
        }
        val cleanScope = scope?.trim()?.lowercase()?.takeIf { it in setOf("thread", "subtree", "project", "all") }
        val rawThreadId = threadId?.takeIf { it.isNotBlank() }?.let { HostScopedThreadId.parse(it).threadId }
        val perHostMatches = coroutineScope {
            targets.map { envId ->
                async {
                    val (transportEnv, _) = runtime.resolveTransportAndMachine(envId)
                    val params = JSONObject().apply {
                        put("query", trimmedQuery)
                        put("limit", 30)
                        if (cleanScope != null) put("scope", cleanScope)
                        if ((cleanScope == "thread" || cleanScope == "subtree") && !rawThreadId.isNullOrBlank()) {
                            put("threadId", rawThreadId)
                        }
                        if (cleanScope == "project" && !projectIds.isNullOrEmpty()) {
                            put("projectIds", JSONArray(projectIds.take(200)))
                        }
                    }
                    val res = runtime.performCanonicalRpc(transportEnv ?: envId, "search_threads", params, freshCid())
                    if (res !is CoreValueResult.Success) return@async emptyList<ThreadMessageSearchMatch>()
                    val root = runCatching { JSONObject(res.value) }.getOrNull() ?: return@async emptyList()
                    val wrapper = root.optJSONObject("searchThreads") ?: root
                    val arr = wrapper.optJSONArray("matches")
                        ?: wrapper.optJSONArray("hits")
                        ?: root.optJSONArray("matches")
                        ?: root.optJSONArray("hits")
                        ?: return@async emptyList()
                    buildList(arr.length()) {
                        for (i in 0 until arr.length()) {
                            val h = arr.optJSONObject(i) ?: continue
                            val matchEnv = h.optString("host").ifBlank { envId }
                            add(
                                ThreadMessageSearchMatch(
                                    environmentId = matchEnv,
                                    threadId = h.optString("threadId"),
                                    messageId = h.optString("messageId").ifBlank { "hit-$i" },
                                    source = h.optString("source", "assistant"),
                                    snippet = h.optString("snippet"),
                                    quality = if (h.has("quality")) h.optDouble("quality") else null,
                                    hits = if (h.has("hits")) h.optInt("hits") else null,
                                    messageCreatedAt = if (h.isNull("messageCreatedAt")) null else h.optString("messageCreatedAt").ifBlank { null },
                                ),
                            )
                        }
                    }
                }
            }.awaitAll()
        }
        return CoreValueResult.Success(perHostMatches.flatten())
    }

    suspend fun hostMemoryAvailable(environmentId: String): CoreValueResult<Boolean> =
        when (runtime.performCanonicalRpc(environmentId, "memory_list_files", JSONObject(), freshCid())) {
            is CoreValueResult.Success -> CoreValueResult.Success(true)
            is CoreValueResult.Failure -> CoreValueResult.Success(false)
        }

    suspend fun loadScopedUsageLedger(
        target: UsageScopedTarget,
        refresh: Boolean,
    ): CoreValueResult<ScopedUsageLedgerData> {
        val directEnvId = (target as? UsageScopedTarget.Machine)?.nodeId?.takeIf { runtime.isConnected(it) }
        val params = JSONObject().apply {
            if (refresh) put("refresh", true)
            when (target) {
                UsageScopedTarget.Fleet -> put("fleet", true)
                // P1-15: Omit `machine` when querying a directly connected host.
                is UsageScopedTarget.Machine -> if (directEnvId == null) {
                    put("machine", runtime.machineRefJson(target.nodeId))
                }
            }
        }
        val viaHostLabel = directEnvId?.let { id ->
            runtime.workspaceFlow.value.hosts.firstOrNull { it.id == id }?.name
        } ?: runtime.workspaceFlow.value.activeEnvironmentName ?: "Host"
        return when (val res = runtime.performCanonicalRpc(directEnvId, LiveGoatCoreClient.METHOD_QUERY_USAGE, params, null)) {
            is CoreValueResult.Failure -> {
                val lower = res.message.lowercase()
                val unsupported = lower.contains("unknown_frame") ||
                    lower.contains("not_available") ||
                    lower.contains("unsupported") ||
                    lower.contains("invalid_request")
                if (unsupported) {
                    CoreValueResult.Success(
                        ScopedUsageLedgerData(
                            status = ScopedLedgerResultStatus.UNSUPPORTED,
                            viaHostLabel = viaHostLabel,
                        ),
                    )
                } else {
                    res
                }
            }
            is CoreValueResult.Success -> {
                // S10-05: Parse canonical query_usage response (`usageLedger` + `usageLedgerScope`).
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val ledger = root.optJSONObject("usageLedger")
                    ?: root.optJSONObject("value")?.optJSONObject("usageLedger")
                    ?: root.optJSONObject("snapshot")
                val reportObj = root.optJSONObject("usageLedgerScope")
                    ?: root.optJSONObject("value")?.optJSONObject("usageLedgerScope")
                val window = UsageWindowRequest("1970-01-01", "2099-12-31", "UTC")
                val targetEnvId = when (target) {
                    UsageScopedTarget.Fleet -> directEnvId ?: runtime.activeEnvironmentId ?: "fleet"
                    is UsageScopedTarget.Machine -> target.nodeId
                }
                val targetLabel = when (target) {
                    UsageScopedTarget.Fleet -> "All machines"
                    is UsageScopedTarget.Machine -> target.name.ifBlank { target.nodeId }
                }
                val summary = if (ledger != null) {
                    runtime.frames.usageAndCatalog.parseLedgerToEnvironmentSummary(
                        environmentId = targetEnvId,
                        label = targetLabel,
                        localNodeId = targetEnvId,
                        connected = directEnvId != null || runtime.workspaceFlow.value.hosts.any { it.isOnline },
                        ledger = ledger,
                        window = window,
                    )
                } else {
                    null
                }
                val machineReports = parseScopedMachineReports(reportObj?.optJSONArray("machines"))
                val omittedMachines = reportObj?.optInt("omittedMachines", 0)?.coerceAtLeast(0) ?: 0
                CoreValueResult.Success(
                    ScopedUsageLedgerData(
                        status = ScopedLedgerResultStatus.READY,
                        viaHostLabel = viaHostLabel,
                        summary = summary,
                        machines = machineReports,
                        omittedMachines = omittedMachines,
                    ),
                )
            }
        }
    }

    private fun parseScopedMachineReports(arr: JSONArray?): List<UsageMachineLedgerReport> {
        if (arr == null) return emptyList()
        return buildList(arr.length()) {
            for (i in 0 until arr.length()) {
                val obj = arr.optJSONObject(i) ?: continue
                // Canonical Rust UsageLedgerMachineReport (`crates/goat2-contracts/src/usage.rs:835-872`):
                // { machine: { nodeId, name }, status: "reporting"|"unreachable"|"unsupported",
                //   totals?: { today, week7d, month30d, quarter90d?, all: { totalTokens, effectiveCostUsd, ... } } }
                val machineObj = obj.optJSONObject("machine")
                val nodeId = machineObj?.optString("nodeId", "")?.trim().orEmpty()
                if (nodeId.isEmpty()) continue
                val name = machineObj?.optString("name", nodeId)?.trim().orEmpty().ifEmpty { nodeId }
                val status = when (obj.optString("status", "").trim().lowercase()) {
                    "reporting" -> UsageMachineLedgerStatus.REPORTING
                    "unsupported" -> UsageMachineLedgerStatus.UNSUPPORTED
                    else -> UsageMachineLedgerStatus.UNREACHABLE
                }
                val totalsAll = obj.optJSONObject("totals")?.optJSONObject("all")
                val totalTokens = totalsAll
                    ?.takeIf { it.has("totalTokens") && !it.isNull("totalTokens") }
                    ?.optLong("totalTokens")
                val costUsd = totalsAll
                    ?.takeIf { it.has("effectiveCostUsd") && !it.isNull("effectiveCostUsd") }
                    ?.optDouble("effectiveCostUsd")
                    ?.takeIf { !it.isNaN() }
                add(UsageMachineLedgerReport(nodeId = nodeId, name = name, status = status, totalTokens = totalTokens, costUsd = costUsd))
            }
        }
    }

    suspend fun consumeUsageResetCredit(
        environmentId: String,
        accountId: String,
        creditId: String?,
    ): CoreValueResult<UsageResetCreditOutcome> =
        CoreValueResult.Failure(
            "Usage reset credit redemption is not supported on this host.",
            isUnavailable = false,
        )

    // S10-05: Rust `ClientFrame::UpdateSettings` does not expose a Cursor keychain usage toggle;
    // return Unavailable instead of dispatching a fabricated field that silently succeeds as a no-op.
    suspend fun enableCursorKeychainUsage(environmentId: String): CoreActionResult =
        CoreActionResult.Unavailable("Cursor keychain usage is not supported on this host.")

    suspend fun loadFleetUsageSnapshot(): CoreValueResult<UsageFleetOverview> {
        val workspace = runtime.workspaceFlow.value
        val hosts = workspace.hosts
        val threadsByEnv = workspace.threads.groupBy { HostScopedThreadId.parse(it.id, it.environmentId).environmentId }
        val fleetResp = if (hosts.any { it.isOnline || runtime.isConnected(it.id) }) {
            runtime.performCanonicalRpc(null, LiveGoatCoreClient.METHOD_QUERY_USAGE, JSONObject().put("fleet", true), null)
        } else {
            null
        }
        val reportByNode = HashMap<String, UsageMachineLedgerReport>()
        if (fleetResp is CoreValueResult.Success) {
            val root = runCatching { JSONObject(fleetResp.value) }.getOrNull()
            val reportObj = root?.optJSONObject("usageLedgerScope")
                ?: root?.optJSONObject("value")?.optJSONObject("usageLedgerScope")
            parseScopedMachineReports(reportObj?.optJSONArray("machines")).forEach { reportByNode[it.nodeId] = it }
        }
        val machines = hosts.map { host ->
            val report = reportByNode[host.id]
            val envThreads = threadsByEnv[host.id].orEmpty()
                .filter { it.isRunning || it.needsAttention }
                .map { t ->
                    UsageFleetThread(
                        threadId = t.id,
                        environmentId = host.id,
                        title = t.title.ifBlank { t.id },
                        state = if (t.needsAttention) UsageFleetThreadState.ATTENTION else UsageFleetThreadState.RUNNING,
                        agentLabel = t.projectName.ifBlank { host.name },
                    )
                }
            val answering = when (report?.status) {
                UsageMachineLedgerStatus.REPORTING -> true
                UsageMachineLedgerStatus.UNREACHABLE -> false
                else -> host.isOnline || runtime.isConnected(host.id)
            }
            UsageFleetMachine(
                id = host.id,
                environmentId = host.id,
                label = host.name,
                answering = answering,
                connectionLabel = host.routeKind.label,
                threads = envThreads,
            )
        }
        return CoreValueResult.Success(UsageFleetOverview(machines = machines))
    }

    suspend fun forkThreadFromMessage(threadId: String, messageId: String): Pair<CoreActionResult, String?> {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject().put("threadId", scoped.threadId).apply {
            if (messageId.isNotBlank()) put("runId", messageId)
        }
        return when (val res = runtime.performCanonicalRpc(scoped.environmentId.ifBlank { null }, "fork_thread", params, freshCid())) {
            is CoreValueResult.Failure -> CoreActionResult.Unavailable(res.message) to null
            is CoreValueResult.Success -> {
                val created = runCatching { JSONObject(res.value).optString("threadId") }.getOrDefault("")
                val env = scoped.environmentId.ifBlank { runtime.activeEnvironmentId.orEmpty() }
                CoreActionResult.Accepted to created.takeIf { it.isNotBlank() }?.let { HostScopedThreadId.format(env, it) }
            }
        }
    }

    suspend fun loadOlderThreadHistory(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        if (!inFlightOlderHistoryThreads.add(scoped.compositeId)) {
            return CoreActionResult.Accepted
        }
        try {
            val minExistingSeq = runtime.threadFlows[scoped.compositeId]?.value?.items
                ?.mapNotNull { it.seq?.takeIf { s -> s > 0L } }
                ?.minOrNull()
            val trackedOldest = listOfNotNull(
                oldestLoadedSeqByThread[scoped.compositeId],
                runtime.oldestLoadedSeqForThread(scoped.compositeId),
            ).minOrNull()
            val beforeSeq = listOfNotNull(trackedOldest, minExistingSeq).minOrNull()
                ?: runtime.latestSeqForThread(scoped.compositeId).takeIf { it > 0L }
                ?: 9_007_199_254_740_991L
            if (beforeSeq <= 1L) {
                runtime.threadFlows[scoped.compositeId]?.update { it?.copy(hasMoreHistory = false) }
                return CoreActionResult.Accepted
            }
            val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(scoped.environmentId.ifBlank { null })
            val params = JSONObject()
                .put("threadId", scoped.threadId)
                .put("before", beforeSeq)
                .put("limit", 50)
                .apply { machineRef?.let { put("machine", it) } }
            return when (val res = runtime.performCanonicalRpc(transportEnv, LiveGoatCoreClient.METHOD_READ_PAGE, params, null)) {
                is CoreValueResult.Failure -> CoreActionResult.Unavailable(res.message)
                is CoreValueResult.Success -> {
                    val page = LiveGoatCoreClientProjections.parseThreadPage(res.value)
                    val minSeq = page.oldestSeq ?: page.minSeq.takeIf { it > 0L } ?: Long.MAX_VALUE
                    val cursorAdvanced = minSeq < Long.MAX_VALUE && minSeq < beforeSeq
                    if (minSeq < Long.MAX_VALUE) {
                        oldestLoadedSeqByThread.merge(scoped.compositeId, minSeq, ::minOf)
                        runtime.recordOldestLoadedSeq(scoped.compositeId, minSeq)
                    }
                    page.items.forEach { item ->
                        item.attachments.forEach { att ->
                            runtime.frames.recordAttachmentThread(scoped.environmentId, scoped.threadId, att.id)
                        }
                    }
                    val nextHasMore = when {
                        !page.hasMore -> false
                        page.items.isEmpty() && minSeq == Long.MAX_VALUE -> false
                        minSeq <= 1L -> false
                        minSeq < Long.MAX_VALUE && !cursorAdvanced -> false
                        else -> true
                    }
                    val flow = runtime.threadFlows.getOrPut(scoped.compositeId) {
                        MutableStateFlow(runtime.defaultThreadSnapshot(scoped.compositeId))
                    }
                    flow.update { current ->
                        val base = current ?: runtime.defaultThreadSnapshot(scoped.compositeId)
                        val existingIds = base.items.mapTo(HashSet()) { it.id }
                        val olderUnique = page.items.filterNot { it.id in existingIds }
                        val nextItems = if (olderUnique.isNotEmpty()) {
                            val hasSeq = base.items.any { (it.seq ?: 0L) > 0L } && olderUnique.any { (it.seq ?: 0L) > 0L }
                            if (hasSeq) {
                                LiveGoatCoreClientFeedParser.mergeFeedItemsNewestFirst(
                                    existingNewestFirst = base.items,
                                    incomingChronological = olderUnique.asReversed(),
                                    evictStreamingPlaceholders = false,
                                )
                            } else {
                                base.items + olderUnique
                            }
                        } else {
                            base.items
                        }
                        base.copy(
                            items = nextItems,
                            hasMoreHistory = nextHasMore,
                        )
                    }
                    CoreActionResult.Accepted
                }
            }
        } finally {
            inFlightOlderHistoryThreads.remove(scoped.compositeId)
        }
    }

    // ---- Wave12GCloudCoreCalls ----

    override suspend fun refreshCloudAccount(): CoreValueResult<CloudAccountSnapshot> =
        cloudAuth.refreshCloudAccount()

    override suspend fun signInCloudAccount(): CoreValueResult<CloudAccountSnapshot> =
        when (val res = cloudAuth.beginAccountSignIn()) {
            CoreActionResult.Accepted -> CoreValueResult.Success(cloudAuth.toCloudAccountSnapshot())
            is CoreActionResult.QueuedOffline -> CoreValueResult.Success(cloudAuth.toCloudAccountSnapshot())
            is CoreActionResult.Unavailable -> CoreValueResult.Failure(res.reason, isUnavailable = true)
            is CoreActionResult.Rejected -> CoreValueResult.Failure(res.message)
        }

    override suspend fun cancelCloudSignIn(): CoreValueResult<CloudAccountSnapshot> {
        cloudAuth.cancelAccountSignIn()
        return CoreValueResult.Success(cloudAuth.toCloudAccountSnapshot())
    }

    override suspend fun continueCloudSignIn(): CoreValueResult<CloudAccountSnapshot> =
        when (val res = cloudAuth.continueAccountSignIn()) {
            CoreActionResult.Accepted -> CoreValueResult.Success(cloudAuth.toCloudAccountSnapshot())
            is CoreActionResult.QueuedOffline -> CoreValueResult.Success(cloudAuth.toCloudAccountSnapshot())
            is CoreActionResult.Unavailable -> CoreValueResult.Failure(res.reason, isUnavailable = true)
            is CoreActionResult.Rejected -> CoreValueResult.Failure(res.message)
        }

    override suspend fun signOutCloudAccount(): CoreActionResult =
        cloudAuth.signOutAccount()

    override suspend fun requestCloudMachineApproval(nodeId: String): CoreValueResult<CloudAccountSnapshot> =
        when (val res = cloudAuth.connectAccountMachine(nodeId)) {
            CoreActionResult.Accepted -> CoreValueResult.Success(cloudAuth.toCloudAccountSnapshot())
            is CoreActionResult.QueuedOffline -> CoreValueResult.Success(cloudAuth.toCloudAccountSnapshot())
            is CoreActionResult.Unavailable -> CoreValueResult.Failure(res.reason, isUnavailable = true)
            is CoreActionResult.Rejected -> CoreValueResult.Failure(res.message)
        }

    override suspend fun loadLatestCloudRun(threadId: String): CoreValueResult<CloudRunCard?> {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val snap = runtime.threadFlows[scoped.compositeId]?.value
        val summary = runtime.workspaceFlow.value.threads.firstOrNull {
            val parsed = HostScopedThreadId.parse(it.id, it.environmentId)
            parsed.compositeId == scoped.compositeId || parsed.threadId == scoped.threadId
        }
        val cloudItem = snap?.items?.firstOrNull { item ->
            item.body.contains("cloud run", ignoreCase = true) ||
                item.authorLabel.contains("cloud", ignoreCase = true)
        } ?: return CoreValueResult.Success(null)
        val phase = when {
            snap.isStreaming -> CloudRunPhase.RUNNING
            cloudItem.body.contains("failed", ignoreCase = true) -> CloudRunPhase.FAILED
            cloudItem.body.contains("cancelled", ignoreCase = true) -> CloudRunPhase.CANCELLED
            else -> CloudRunPhase.SUCCEEDED
        }
        val canOperate = runtime.isConnected(scoped.environmentId.ifBlank { runtime.activeEnvironmentId.orEmpty() })
        return CoreValueResult.Success(
            CloudRunCard(
                provider = cloudItem.authorLabel.ifBlank { "Cloud" },
                phase = phase,
                title = summary?.title?.ifBlank { scoped.threadId } ?: scoped.threadId,
                message = cloudItem.body.take(240).ifBlank { null },
                stages = emptyList(),
                startedAtMs = cloudItem.createdAtEpochMs,
                endedAtMs = if (phase == CloudRunPhase.RUNNING) null else cloudItem.createdAtEpochMs,
                taskUrl = null,
                prUrl = null,
                hasRetryMetadata = true,
                canOperate = canOperate,
                retryAllowed = phase == CloudRunPhase.FAILED || phase == CloudRunPhase.CANCELLED,
            ),
        )
    }

    override suspend fun retryCloudRun(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(scoped.environmentId.ifBlank { null })
        val params = JSONObject().put("threadId", scoped.threadId).apply {
            machineRef?.let { put("machine", it) }
        }
        return actions.rpcToAction(transportEnv, "retry_thread", params)
    }

    override suspend fun loadManagedProjects(): CoreValueResult<List<ProjectGroup>> {
        val hostsById = runtime.workspaceFlow.value.hosts.associateBy { it.id }
        val byTitle = runtime.frames.allProjects().groupBy { (_, proj) -> proj.title.ifBlank { proj.id } }
        val groups = byTitle.map { (name, items) ->
            val firstId = items.first().second.id
            ProjectGroup(
                id = firstId,
                name = name,
                members = items.map { (envId, proj) ->
                    ProjectCheckout(
                        projectId = proj.id,
                        title = proj.title,
                        environmentId = envId,
                        environmentLabel = hostsById[envId]?.name ?: envId,
                        workspaceRoot = proj.workspaceRoot,
                    )
                },
            )
        }
        return CoreValueResult.Success(groups)
    }

    override suspend fun loadManagedProjectThreads(
        groupId: String,
        members: Set<CheckoutKey>,
    ): CoreValueResult<ProjectThreadsSummary> {
        val envIds = members.map { it.environmentId }.toSet()
        val projectIds = members.map { it.projectId }.toSet()
        val matchingTitles = runtime.frames.allProjects()
            .filter { (envId, proj) ->
                (envIds.isEmpty() || envId in envIds) &&
                    (projectIds.isEmpty() || proj.id in projectIds || proj.id == groupId)
            }
            .map { (envId, proj) -> envId to proj.title.trim().lowercase() }
            .filter { it.second.isNotEmpty() }
            .toSet()
        val threads = runtime.workspaceFlow.value.threads
            .filter { thread ->
                val envMatch = envIds.isEmpty() || thread.environmentId in envIds
                if (!envMatch) return@filter false
                val normalizedName = thread.projectName.trim().lowercase()
                when {
                    matchingTitles.isNotEmpty() -> (thread.environmentId to normalizedName) in matchingTitles
                    projectIds.isNotEmpty() -> normalizedName in projectIds.map { it.lowercase() }
                    else -> true
                }
            }
            .map { ProjectThreadRef(it.id, groupId, it.environmentId) }
        return CoreValueResult.Success(ProjectThreadsSummary(threads = threads, unloadedCount = 0))
    }

    override suspend fun deleteManagedProject(
        environmentId: String,
        projectId: String,
        force: Boolean,
    ): CoreActionResult = actions.rpcToAction(
        environmentId,
        "delete_project",
        JSONObject().put("projectId", projectId).put("force", force),
    )

    override suspend fun updateManagedProject(
        environmentId: String,
        projectId: String,
        update: ProjectMetadataUpdate,
    ): CoreActionResult {
        val params = JSONObject().put("projectId", projectId).apply {
            update.title?.let { put("title", it) }
            update.pinned?.let { put("pinned", it) }
            update.archived?.let { put("archived", it) }
        }
        return actions.rpcToAction(environmentId, "update_project", params)
    }

    override suspend fun setManagedProjectActionsEnabled(
        environmentId: String,
        projectId: String,
        enabled: Boolean,
    ): CoreActionResult = actions.rpcToAction(
        environmentId,
        "update_project",
        JSONObject().put("projectId", projectId).put("repositoryActionsEnabled", enabled),
    )

    override suspend fun inspectMeshJoinQr(payload: ApproveQrPayload.MeshJoin): CoreValueResult<MeshInspect> =
        cloudAuth.inspectMeshJoinQr(payload)

    override suspend fun inspectTempWebQr(payload: ApproveQrPayload.TempWeb): CoreValueResult<WebInspect> =
        cloudAuth.inspectTempWebQr(payload)

    override suspend fun resolvePhoneApprovalContext(nodeId: String): CoreValueResult<PhoneApprovalContext> =
        cloudAuth.resolvePhoneApprovalContext(nodeId)

    override suspend fun approveMeshJoinQr(nodeId: String, body: MeshApprovalRequest): CoreActionResult =
        cloudAuth.approveMeshJoinQr(nodeId, body)

    override suspend fun approveTempWebQr(body: TempWebApprovalRequest): CoreActionResult =
        cloudAuth.approveTempWebQr(body)

    override suspend fun requestApprovalKeyBinding(
        nodeId: String,
        body: BindApprovalKeyRequest,
    ): CoreValueResult<ApprovalKeyBindResult> =
        cloudAuth.requestApprovalKeyBinding(nodeId, body)

    override suspend fun loadPendingIncomingShares(ingestNative: Boolean): CoreValueResult<List<IncomingShareDraft>> =
        CoreValueResult.Success(pendingShares.values.toList())

    override suspend fun consumeIncomingShare(id: String): CoreActionResult {
        pendingShares.remove(id)
        return CoreActionResult.Accepted
    }

    // ---- ComposerAttachHostCalls ----

    override suspend fun getComposerFileAttachmentCapability(
        environmentId: String,
    ): CoreValueResult<ComposerFileAttachmentCapability> = CoreValueResult.Success(
        ComposerFileAttachmentCapability(
            supported = runtime.isConnected(environmentId),
            maxUploadBytes = ComposerFileAttachmentCapability.DEFAULT_FILE_UPLOAD_MAX_BYTES,
            attachmentUploadsEnabled = runtime.isConnected(environmentId),
        ),
    )

    override suspend fun getQuestionAttachmentsCapability(environmentId: String): CoreValueResult<Boolean> =
        CoreValueResult.Success(false)

    override suspend fun getThreadPersistenceState(threadId: String): CoreValueResult<ThreadPersistenceState> =
        CoreValueResult.Success(
            ThreadPersistenceState(
                supported = true,
                enabled = persistenceByThread[threadId] ?: false,
                disabled = false,
            ),
        )

    override suspend fun setThreadPersistenceEnabled(
        threadId: String,
        enabled: Boolean,
    ): CoreValueResult<ThreadPersistenceState> {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val envId = scoped.environmentId.ifBlank { runtime.activeEnvironmentId.orEmpty() }
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(envId.ifBlank { null })
        val currentSel = runtime.frames.threadModels.current(scoped.compositeId)
        val modelId = currentSel.modelId.trim()
        val instanceId = currentSel.providerInstanceId?.takeIf { it.isNotBlank() }
            ?: if (modelId.isNotEmpty()) runtime.frames.usageAndCatalog.providerInstanceId(envId, modelId) else null
            ?: runtime.frames.usageAndCatalog.availableModels(envId).firstOrNull()?.providerInstanceId
        val resolvedModelId = modelId.ifEmpty {
            runtime.frames.usageAndCatalog.availableModels(envId).firstOrNull()?.id.orEmpty()
        }
        // S2-01: Never send followUpMode="queue" (rejected by Rust FollowUpModeKnown).
        // Persistence mode is an option inside modelSelection.options: { id: "persistenceMode", value: bool }.
        val options = JSONArray().apply {
            LiveGoatCoreClientUsageAndCatalog.mapEffortToWire(currentSel.effort)?.let { effort ->
                put(JSONObject().put("id", "reasoningEffort").put("value", effort))
            }
            put(JSONObject().put("id", "persistenceMode").put("value", enabled))
        }
        val params = JSONObject().apply {
            put("threadId", scoped.threadId)
            machineRef?.let { put("machine", it) }
            if (!instanceId.isNullOrBlank() && resolvedModelId.isNotEmpty()) {
                put(
                    "modelSelection",
                    JSONObject()
                        .put("instanceId", instanceId)
                        .put("model", resolvedModelId)
                        .put("options", options),
                )
            } else {
                // Keep followUpMode strictly within Rust FollowUpModeKnown ("steer" | "followup" | "collect")
                // when no model catalog is loaded yet.
                put("followUpMode", if (enabled) "steer" else "followup")
            }
        }
        return when (
            val res = runtime.performCanonicalRpc(
                transportEnv,
                LiveGoatCoreClient.METHOD_CHANGE_THREAD,
                params,
                freshCid(),
            )
        ) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                persistenceByThread[threadId] = enabled
                CoreValueResult.Success(ThreadPersistenceState(supported = true, enabled = enabled, disabled = false))
            }
        }
    }

    companion object {
        private const val CLOUD_UNAVAILABLE_MESSAGE = "GOAT Cloud account transport is not configured on this build."
    }
}
