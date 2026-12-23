package si.goat.mobile.core.auth

import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import si.goat.mobile.core.models.ALL_TIME_USAGE_WINDOW
import si.goat.mobile.core.models.usageTotalsKey
import si.goat.mobile.features.threads.newtask.LiveNewTaskDefaults
import si.goat.mobile.features.threads.newtask.NewTaskStartJournal
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.ffi.RustBackfillMachineRef
import si.goat.mobile.core.media.LiveAttachmentUpload
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.HostScopedThreadId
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
import si.goat.mobile.core.models.ThreadMessageSearchMatch
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.models.resolveNewTaskInteractionMode
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientActions
import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.core.rpc.optNonNullString
import si.goat.mobile.core.rpc.stateInWhileSubscribedOnDemand
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.features.git.GitPreparePullRequestThreadMode
import si.goat.mobile.features.git.LiveGitHostCalls
import si.goat.mobile.features.notes.LiveNotesHostCalls
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.ThreadProjectLabel
import si.goat.mobile.features.threads.find.ThreadSearchAnswer
import si.goat.mobile.features.threads.find.ThreadSearchMatches
import si.goat.mobile.features.threads.find.ThreadSearchReply
import si.goat.mobile.features.threads.find.ThreadSearchTarget
import si.goat.mobile.features.threads.find.unavailableSearchHostNames
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog
import si.goat.mobile.features.usage.ScopedLedgerResultStatus
import si.goat.mobile.features.usage.ScopedUsageLedgerData
import si.goat.mobile.features.usage.UsageFleetMachine
import si.goat.mobile.features.usage.UsageFleetOverview
import si.goat.mobile.features.usage.UsageFleetThread
import si.goat.mobile.features.usage.UsageFleetThreadState
import si.goat.mobile.features.usage.UsageMachineLedgerReport
import si.goat.mobile.features.usage.UsageMachineLedgerStatus
import si.goat.mobile.features.usage.UsageScopedTarget
import si.goat.mobile.features.usage.UsageWindowRequest
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/**
 * Extracted NewTask catalog/RPCs, Command Palette search, extended Usage ledger, and Thread
 * fork/history pagination helper backing [LiveCloudAndNewTaskCalls], wired to Rust R-17B
 * `ThreadSessionHandle` `replayGap` / `history_backfill` reconciliation.
 */
internal class LiveNewTaskAndHistoryCalls(
    private val runtime: LiveGoatCoreClientRuntime,
    private val actions: LiveGoatCoreClientActions,
    private val uploader: ((String) -> LiveAttachmentUpload)? = null,
) {
    private val lastProjectFlow = MutableStateFlow<NewTaskProjectRef?>(null)
    private val oldestLoadedSeqByThread = ConcurrentHashMap<String, Long>()
    private val inFlightOlderHistoryThreads = ConcurrentHashMap.newKeySet<String>()
    private val fleetProjectsVersion = MutableStateFlow(0L)
    private val fleetProjectsByEnv = ConcurrentHashMap<String, List<NewTaskProject>>()
    private val fleetModelsByEnv = ConcurrentHashMap<String, List<ComposerModelOption>>()
    private val fleetDefaultSelectionByEnv = ConcurrentHashMap<String, ComposerSelection>()
    private val defaults = LiveNewTaskDefaults(runtime)

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    private fun buildNewTaskCatalog(
        workspace: WorkspaceSnapshot,
        runtimeCatalog: NewTaskCatalog,
        lastProject: NewTaskProjectRef?,
    ): NewTaskCatalog {
        val fleetByEnvId = runtimeCatalog.environments.associateBy { it.environmentId }
        val envs = workspace.hosts.map { host ->
            val paired = fleetByEnvId[host.id]?.takeIf { it.fleet == null }
            val phase = when {
                host.isOnline || runtime.isConnected(host.id) -> NewTaskConnectionPhase.CONNECTED
                host.authExpired -> NewTaskConnectionPhase.ERROR
                paired?.phase == NewTaskConnectionPhase.CONNECTING || paired?.phase == NewTaskConnectionPhase.RECONNECTING -> paired.phase
                else -> NewTaskConnectionPhase.OFFLINE
            }
            NewTaskEnvironment(
                environmentId = host.id, label = host.name, phase = phase,
                statusText = fleetByEnvId[host.id]?.statusText ?: host.routeKind.label,
                fleet = fleetByEnvId[host.id]?.fleet,
                canOperate = phase == NewTaskConnectionPhase.CONNECTED,
                canWriteSourceControl = phase == NewTaskConnectionPhase.CONNECTED,
            )
        }
        val pendingProjects = envs.filter { runtime.isDirectlyConnected(it.environmentId) && !runtime.frames.cardsStore.hasReportedProjects(it.environmentId) }
            .mapTo(HashSet()) { it.environmentId }
        val frameProjects = runtime.frames.allNewTaskProjects()
        val seenKeys = frameProjects.mapTo(HashSet(frameProjects.size * 2)) { it.environmentId to it.id }
        val projects = ArrayList<NewTaskProject>(frameProjects.size + fleetProjectsByEnv.size * 4).apply {
            addAll(frameProjects)
            fleetProjectsByEnv.values.forEach { list -> list.forEach { if ((it.environmentId to it.id) !in seenKeys) add(it) } }
        }
        // O(P) index + O(N) lookup instead of O(N * P) nested scan across 100 machines.
        val projectRefByEnvAndTitle = HashMap<Pair<String, String>, NewTaskProjectRef>(projects.size * 2)
        projects.forEach { projectRefByEnvAndTitle.putIfAbsent(it.environmentId to it.title, it.ref) }
        val threadProjects = HashMap<String, NewTaskProjectRef>(workspace.threads.size)
        for (thread in workspace.threads) {
            val parsed = HostScopedThreadId.parse(thread.id, thread.environmentId)
            projectRefByEnvAndTitle[parsed.environmentId to thread.projectName]?.let { threadProjects[parsed.threadId] = it }
        }
        return defaults.applyTo(NewTaskCatalog(
            attached = true, hasConnections = envs.isNotEmpty(), pendingProjectEnvironmentIds = pendingProjects,
            // The runtime names its machines once the saved computers are read; an unreadable storage is not waited for.
            isLoadingConnections = workspace.isLoading || (!runtimeCatalog.attached && workspace.connectionState !is CoreConnectionState.Error),
            hasLoadedProjects = projects.isNotEmpty() || pendingProjects.isEmpty(),
            environments = envs, projects = projects, threadProjects = threadProjects,
            lastProject = lastProject,
        ))
    }

    val newTaskCatalog: StateFlow<NewTaskCatalog> = combine(
        runtime.workspaceFlow, runtime.frames.projectsVersion, runtime.newTaskCatalogFlow, lastProjectFlow, combine(fleetProjectsVersion, defaults.version) { a, b -> a + b },
    ) { workspace, _, runtimeCatalog, lastProject, _ ->
        buildNewTaskCatalog(workspace, runtimeCatalog, lastProject)
    }.stateInWhileSubscribedOnDemand(runtime.scope, NewTaskCatalog(attached = true)) {
        buildNewTaskCatalog(runtime.workspaceFlow.value, runtime.newTaskCatalogFlow.value, lastProjectFlow.value)
    }

    suspend fun loadNewTaskModels(environmentId: String, projectId: String): CoreValueResult<NewTaskModelCatalog> {
        val models = runtime.frames.usageAndCatalog.availableModels(environmentId).ifEmpty { fleetModelsByEnv[environmentId].orEmpty() }
        val defaultSelection = defaults.projectModel(environmentId, projectId, models)
            ?: fleetDefaultSelectionByEnv[environmentId]?.takeIf { sel -> models.any { it.id == sel.modelId } }
            ?: models.firstOrNull()?.let { ComposerSelection(modelId = it.id, modelLabel = it.label, providerInstanceId = it.providerInstanceId) }
        return CoreValueResult.Success(NewTaskModelCatalog(models = models, defaultSelection = defaultSelection))
    }

    private fun resolveAbsoluteProjectCwd(environmentId: String, projectId: String): String? =
        runtime.frames.projectsForEnvironment(environmentId).firstOrNull { it.id == projectId }?.workspaceRoot?.trim()?.takeIf { it.isNotEmpty() && it != "." }
            ?: fleetProjectsByEnv[environmentId]?.firstOrNull { it.id == projectId }?.workspaceRoot?.trim()?.takeIf { it.isNotEmpty() && it != "." }

    suspend fun loadNewTaskBranches(
        environmentId: String, projectId: String, query: String, cursor: String?,
    ): CoreValueResult<NewTaskBranchPage> {
        val cwd = resolveAbsoluteProjectCwd(environmentId, projectId) ?: return CoreValueResult.Failure("Project workspace path is not loaded yet.")
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(environmentId)
        val params = JSONObject().put("cwd", cwd).put("limit", 100).apply {
            machineRef?.let { put("machine", it) }
            if (query.isNotBlank()) put("query", query)
            cursor?.toIntOrNull()?.let { put("cursor", it) }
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
                                name, b.optBoolean("current", false), b.optBoolean("isDefault", false), b.optBoolean("isRemote", false),
                                if (b.isNull("worktreePath")) null else b.optString("worktreePath").ifBlank { null },
                            ),
                        )
                    }
                }
                CoreValueResult.Success(NewTaskBranchPage(branches, if (payload.isNull("nextCursor")) null else payload.optString("nextCursor").ifBlank { null }))
            }
        }
    }

    suspend fun checkoutNewTaskBranch(environmentId: String, projectId: String, branch: String): CoreValueResult<NewTaskBranch> {
        val cwd = resolveAbsoluteProjectCwd(environmentId, projectId) ?: return CoreValueResult.Failure("Project workspace path is not loaded yet.")
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(environmentId)
        val params = JSONObject().put("cwd", cwd).put("branch", branch).apply { machineRef?.let { put("machine", it) } }
        return when (val res = runtime.performCanonicalRpc(transportEnv, LiveGitHostCalls.METHOD_GIT_CHECKOUT_BRANCH, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(NewTaskBranch(name = branch, current = true))
        }
    }

    private fun buildStartThreadParams(
        environmentId: String, fallbackEnvId: String?, machineRef: JSONObject?, projectId: String, worktreePath: String?,
        workspaceRoot: String, text: String, attachments: JSONArray?, runtimeModeWire: String, interactionModeWire: String,
        workspaceMode: NewTaskWorkspaceMode, branch: String?, startFromOrigin: Boolean, selection: ComposerSelection, contextRecords: JSONArray? = null,
    ): JSONObject = JSONObject().apply {
        put("kind", "user")
        machineRef?.let { put("machine", it) }
        if (projectId.isNotBlank()) put("projectId", projectId)
        val effectiveCwd = worktreePath?.trim()?.takeIf(String::isNotEmpty) ?: workspaceRoot.trim().takeIf { it.isNotEmpty() && it != "." }
        if (!effectiveCwd.isNullOrBlank()) put("cwd", effectiveCwd)
        if (text.isNotBlank()) put("text", text)
        if (attachments != null && attachments.length() > 0) put("attachments", attachments)
        if (contextRecords != null && contextRecords.length() > 0) put("contextRecords", contextRecords)
        put("runtimeMode", runtimeModeWire)
        put("interactionMode", interactionModeWire)
        val cleanBranch = branch?.trim()?.takeIf(String::isNotEmpty)
        put(
            "workspaceStrategy",
            JSONObject().apply {
                if (workspaceMode == NewTaskWorkspaceMode.WORKTREE) {
                    put("type", "worktree").put("startFromOrigin", startFromOrigin)
                    cleanBranch?.let { put("baseRef", it) }
                } else {
                    put("type", "root")
                    cleanBranch?.let { put("branch", it) }
                }
            },
        )
        val modelId = selection.modelId.trim()
        val inst = if (modelId.isEmpty()) null else {
            selection.providerInstanceId?.takeIf(String::isNotBlank)
                ?: runtime.frames.usageAndCatalog.providerInstanceId(environmentId, modelId)
                ?: fleetModelsByEnv[environmentId]?.firstOrNull { it.id == modelId }?.providerInstanceId
                ?: fallbackEnvId?.let { runtime.frames.usageAndCatalog.providerInstanceId(it, modelId) }
        }
        if (!inst.isNullOrBlank()) {
            put(
                "modelSelection",
                JSONObject().put("instanceId", inst).put("model", modelId).apply {
                    LiveGoatCoreClientUsageAndCatalog.mapEffortToWire(selection.effort)?.let { effort ->
                        put("options", JSONArray().put(JSONObject().put("id", "reasoningEffort").put("value", effort)))
                    }
                },
            )
        }
    }

    private suspend fun uploadOrEncodeAttachments(
        transportEnvironmentId: String?, attachments: List<ComposerAttachment>,
    ): CoreValueResult<List<JSONObject>> {
        if (attachments.isEmpty()) return CoreValueResult.Success(emptyList())
        val wireObjects = ArrayList<JSONObject>(attachments.size)
        for (attachment in attachments) {
            if (attachment.uriString != null) {
                val socket = runtime.resolveAttachedSocket(transportEnvironmentId)
                    ?: return CoreValueResult.Failure("Connect this computer before sending attachments.", isUnavailable = true)
                val uploadFactory = uploader ?: return CoreValueResult.Failure("Attachment upload is unavailable.", isUnavailable = true)
                val uploaded = try {
                    uploadFactory(socket.socketId).upload(socket.environmentId, "", attachment, null)
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Exception) {
                    return CoreValueResult.Failure("Attachment upload failed. Try again.", errorCode = NEW_TASK_UPLOAD_FAILED)
                }
                wireObjects.add(uploaded)
            } else {
                wireObjects.add(
                    LiveGoatCoreClientUsageAndCatalog.encodeAttachmentWire(attachment)
                        ?: return CoreValueResult.Failure("Attachment is missing uploaded metadata.", isUnavailable = false),
                )
            }
        }
        return CoreValueResult.Success(wireObjects)
    }

    /**
     * RN deliverCreation (threadOutboxDelivery.ts:569-600): a worktree draft from a pull request starts in that pull
     * request's own worktree, prepared by the host first. A draft that already names a worktree keeps it.
     */
    private suspend fun preparePullRequestWorkspace(
        request: NewTaskStartRequest, transportEnv: String?, machineRef: JSONObject?,
    ): CoreValueResult<NewTaskStartRequest> {
        val reference = request.pullRequestReference?.trim()?.takeIf(String::isNotEmpty)
        if (reference == null || request.workspaceMode != NewTaskWorkspaceMode.WORKTREE || !request.worktreePath.isNullOrBlank()) {
            return CoreValueResult.Success(request)
        }
        val cwd = request.workspaceRoot.trim().takeIf { it.isNotEmpty() && it != "." }
            ?: resolveAbsoluteProjectCwd(request.environmentId, request.projectId)
            ?: return CoreValueResult.Failure("Project workspace path is not loaded yet.")
        val params = JSONObject().put("cwd", cwd).put("reference", reference).put("mode", GitPreparePullRequestThreadMode.WORKTREE.wireValue)
            .apply { machineRef?.let { put("machine", it) } }
        return when (val res = runtime.performCanonicalRpc(transportEnv, LiveGitHostCalls.METHOD_GIT_PREPARE_PULL_REQUEST_THREAD, params, freshCid(), PULL_REQUEST_CHECKOUT_TIMEOUT_MS)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val checkout = root.optJSONObject("gitPreparePullRequestThread") ?: root
                val worktree = checkout.optNonNullString("worktreePath").trim()
                val branch = checkout.optNonNullString("branch").trim()
                if (worktree.isEmpty() || branch.isEmpty() || !checkout.optBoolean("isOnPullRequestHead", false)) {
                    CoreValueResult.Failure("The PR worktree could not advance to the latest commit. Your message is back in the draft.")
                } else {
                    CoreValueResult.Success(
                        request.copy(workspaceMode = NewTaskWorkspaceMode.LOCAL, branch = branch, worktreePath = worktree, startFromOrigin = false),
                    )
                }
            }
        }
    }

    private suspend fun prepareStartParams(request: NewTaskStartRequest, transportEnv: String?, machineRef: JSONObject?): CoreValueResult<JSONObject> {
        val (effectiveText, contextRecords) = NewTaskContextWireCodec.prepareStartThreadTextAndContext(
            request.requestId, request.text, request.pullRequestReference, request.workspaceMode == NewTaskWorkspaceMode.WORKTREE,
        )
        val encoded = when (val uploaded = uploadOrEncodeAttachments(transportEnv, request.attachments)) {
            is CoreValueResult.Failure -> return uploaded
            is CoreValueResult.Success -> uploaded.value
        }
        val workspace = when (val prepared = preparePullRequestWorkspace(request, transportEnv, machineRef)) {
            is CoreValueResult.Failure -> return prepared
            is CoreValueResult.Success -> prepared.value
        }
        val params = buildStartThreadParams(
            request.environmentId, transportEnv, machineRef, request.projectId, workspace.worktreePath, request.workspaceRoot,
            effectiveText, if (encoded.isNotEmpty()) JSONArray(encoded) else null, request.runtimeMode.wire,
            resolveNewTaskInteractionMode(request.interactionMode).wire, workspace.workspaceMode, workspace.branch,
            workspace.startFromOrigin, request.selection, contextRecords,
        )
        return CoreValueResult.Success(params)
    }

    suspend fun startNewTask(request: NewTaskStartRequest): CoreValueResult<NewTaskStarted> {
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(request.environmentId)
        val journal = currentCoroutineContext()[NewTaskStartJournal]
        val params = journal?.saved?.let(::JSONObject) ?: when (val prepared = prepareStartParams(request, transportEnv, machineRef)) {
            is CoreValueResult.Failure -> return prepared
            is CoreValueResult.Success -> prepared.value
        }
        if (journal != null) {
            if (runtime.resolveAttachedSocket(transportEnv) == null) return CoreValueResult.Failure("Host is not connected.", isUnavailable = true)
            currentCoroutineContext().ensureActive()
            journal.onSend(params.toString())
        }
        return when (val res = runtime.performCanonicalRpc(transportEnv, LiveGoatCoreClient.METHOD_START_THREAD, params, request.requestId)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val tid = runCatching { JSONObject(res.value).optNonNullString("threadId") }.getOrDefault("")
                if (tid.isBlank()) CoreValueResult.Failure("Host returned no thread ID.")
                else {
                    val attachments = params.optJSONArray("attachments")
                    (0 until (attachments?.length() ?: 0)).mapNotNull { attachments?.optJSONObject(it) }.forEach { att -> att.optNonNullString("id").trim().takeIf(String::isNotEmpty)?.let { runtime.frames.recordAttachmentThread(request.environmentId, tid, it) } }
                    CoreValueResult.Success(NewTaskStarted(request.environmentId, tid))
                }
            }
        }
    }

    fun rememberNewTaskProject(ref: NewTaskProjectRef): CoreActionResult {
        lastProjectFlow.value = ref
        defaults.rememberProject(ref)
        return CoreActionResult.Accepted
    }

    suspend fun findPullRequestThread(environmentId: String, projectId: String, repository: String, number: Int): CoreValueResult<String?> {
        val cwd = resolveAbsoluteProjectCwd(environmentId, projectId) ?: return CoreValueResult.Failure("Project workspace path is not loaded yet.")
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(environmentId)
        val params = JSONObject().put("cwd", cwd)
            .put("pullRequest", JSONObject().put("host", "github.com").put("repository", repository).put("number", number))
            .apply { machineRef?.let { put("machine", it) } }
        return when (val res = runtime.performCanonicalRpc(transportEnv, "pull_request_linked_threads", params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull()
                val arr = (root?.optJSONObject("pullRequestLinkedThreads") ?: root)?.optJSONArray("threads")
                val id = (0 until (arr?.length() ?: 0)).firstNotNullOfOrNull { idx ->
                    val t = arr?.optJSONObject(idx) ?: return@firstNotNullOfOrNull null
                    if (t.isNull("archivedAt") || t.optString("archivedAt").isBlank()) t.optString("id").ifBlank { null } else null
                }
                CoreValueResult.Success(id)
            }
        }
    }

    suspend fun loadPullRequestHead(environmentId: String, projectId: String, repository: String, number: Int): CoreValueResult<NewTaskPullRequestHead> {
        val cwd = resolveAbsoluteProjectCwd(environmentId, projectId) ?: return CoreValueResult.Failure("Project workspace path is not loaded yet.")
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(environmentId)
        val params = JSONObject().put("cwd", cwd)
            .put("pullRequest", JSONObject().put("host", "github.com").put("repository", repository).put("number", number))
            .put("includeDetail", true)
            .apply { machineRef?.let { put("machine", it) } }
        return when (val res = runtime.performCanonicalRpc(transportEnv, LiveGoatCoreClientDevSurfaces.METHOD_PR_GET, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val detailObj = root.optJSONObject("pullRequestDetail")
                val summaryObj = detailObj?.optJSONObject("summary") ?: root.optJSONObject("pullRequest") ?: root.optJSONObject("detail") ?: detailObj ?: root
                CoreValueResult.Success(
                    NewTaskPullRequestHead(
                        headBranch = summaryObj.optString("headBranch").ifBlank { detailObj?.optString("headBranch").orEmpty().ifBlank { "main" } },
                        url = summaryObj.optString("url").ifBlank { detailObj?.optString("url").orEmpty() },
                    ),
                )
            }
        }
    }

    suspend fun prepareFleetStartAttachments(
        transportEnvironmentId: String, requestId: String, attachments: List<ComposerAttachment>,
    ): CoreValueResult<List<NewTaskUploadedAttachment>> {
        if (attachments.isEmpty()) return CoreValueResult.Success(emptyList())
        return when (val uploaded = uploadOrEncodeAttachments(transportEnvironmentId, attachments)) {
            is CoreValueResult.Failure -> uploaded
            is CoreValueResult.Success -> {
                val mapped = uploaded.value.mapNotNull { wire ->
                    wire.optNonNullString("id").trim().takeIf(String::isNotEmpty)?.let { NewTaskUploadedAttachment(it, wire.toString()) }
                }
                if (mapped.size == attachments.size) CoreValueResult.Success(mapped)
                else CoreValueResult.Failure("Attachment upload returned missing attachment identifier.", isUnavailable = false)
            }
        }
    }

    suspend fun startFleetThread(request: NewTaskFleetStartRequest): NewTaskFleetStartResult {
        val attachmentsArr = JSONArray().apply {
            for (att in request.uploadedAttachments) {
                val parsed = runCatching { JSONObject(att.reference) }.getOrNull()
                if (parsed != null && parsed.has("id") && parsed.has("type")) put(parsed)
                else if (att.attachmentId.isNotBlank()) put(JSONObject().put("type", "file").put("id", att.attachmentId).put("name", att.attachmentId))
            }
        }
        val expandedText = NewTaskContextWireCodec.expandCapabilityMentionsForSend(request.text.trim())
        val params = buildStartThreadParams(
            request.machineEnvironmentId, request.transportEnvironmentId, runtime.machineRefJson(request.machineEnvironmentId),
            request.projectId, request.worktreePath, request.workspaceRoot, expandedText, attachmentsArr, request.runtimeMode.wire,
            resolveNewTaskInteractionMode(request.interactionMode).wire, request.workspaceMode, request.branch,
            request.startFromOrigin, request.selection, NewTaskContextWireCodec.resolveStartThreadContextRecords(request.commandId, expandedText),
        )
        return when (val res = runtime.performCanonicalRpc(request.transportEnvironmentId, LiveGoatCoreClient.METHOD_START_THREAD, params, request.commandId)) {
            is CoreValueResult.Failure -> if (res.isUnavailable) NewTaskFleetStartResult.UnknownOutcome(res.message) else NewTaskFleetStartResult.Refused(res.message)
            is CoreValueResult.Success -> {
                val tid = runCatching { JSONObject(res.value).optString("threadId") }.getOrDefault("")
                if (tid.isBlank()) NewTaskFleetStartResult.UnknownOutcome("Host did not return thread ID.") else NewTaskFleetStartResult.Started(tid)
            }
        }
    }

    suspend fun openNewTaskFleetMachine(transportEnvironmentId: String, machineEnvironmentId: String): CoreValueResult<Unit> {
        val params = JSONObject().put("machine", runtime.machineRefJson(machineEnvironmentId))
        return when (val res = runtime.performCanonicalRpc(transportEnvironmentId, LiveNotesHostCalls.METHOD_GET_MACHINE_NEW_THREAD_OPTIONS, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> { hydrateFleetMachineOptions(machineEnvironmentId, res.value); CoreValueResult.Success(Unit) }
        }
    }

    fun hydrateFleetMachineOptions(machineEnvironmentId: String, rawJson: String) {
        val root = runCatching { JSONObject(rawJson) }.getOrNull() ?: return
        val options = root.optJSONObject("machineNewThreadOptions") ?: root.optJSONObject("options") ?: root
        options.optJSONArray("projects")?.let { projectsArr ->
            defaults.recordProjects(machineEnvironmentId, projectsArr)
            fleetProjectsByEnv[machineEnvironmentId] = buildList(projectsArr.length()) {
                for (i in 0 until projectsArr.length()) {
                    val p = projectsArr.optJSONObject(i) ?: continue
                    val id = p.optString("id", "").trim().ifEmpty { continue }
                    val repositoryKey = ThreadProjectLabel.repositoryGroupingKey(p)
                    add(
                        NewTaskProject(
                            environmentId = machineEnvironmentId, id = id, title = p.optString("title", id).trim().ifEmpty { id },
                            workspaceRoot = p.optString("workspaceRoot", "").trim(), scopeKey = repositoryKey ?: "$machineEnvironmentId:$id",
                            repositoryKey = repositoryKey, isArchived = p.optBoolean("archived", false),
                        ),
                    )
                }
            }
            fleetProjectsVersion.value += 1L
        }
        options.optJSONArray("providers")?.let { providersArr ->
            runtime.frames.usageAndCatalog.handleProvidersFrame(machineEnvironmentId, JSONObject().put("providers", providersArr))
            runtime.frames.usageAndCatalog.availableModels(machineEnvironmentId).takeIf { it.isNotEmpty() }?.let { fleetModelsByEnv[machineEnvironmentId] = it }
        }
        options.optJSONArray("models")?.takeIf { fleetModelsByEnv[machineEnvironmentId].isNullOrEmpty() }?.let { modelsArr ->
            val parsed = buildList(modelsArr.length()) {
                for (i in 0 until modelsArr.length()) {
                    val m = modelsArr.optJSONObject(i) ?: continue
                    val slug = m.optString("slug", m.optString("id", "")).trim().ifEmpty { continue }
                    add(
                        ComposerModelOption(
                            id = slug,
                            label = m.optString("name", m.optString("displayName", slug)).trim().ifEmpty { slug },
                            provider = m.optString("provider", m.optString("driver", "")).trim().ifEmpty { "Provider" },
                            providerInstanceId = m.optString("providerInstanceId", m.optString("instanceId", "")).trim().ifEmpty { null },
                            efforts = emptyList(),
                            modes = listOf("Code", "Plan", "Auto"),
                        ),
                    )
                }
            }
            if (parsed.isNotEmpty()) fleetModelsByEnv[machineEnvironmentId] = parsed
        }
        (options.optJSONObject("defaultModelSelection") ?: options.optJSONObject("defaultSelection"))?.let { def ->
            val modelId = def.optString("model", def.optString("modelId", "")).trim()
            if (modelId.isNotEmpty()) {
                fleetDefaultSelectionByEnv[machineEnvironmentId] = ComposerSelection(
                    modelId = modelId, modelLabel = modelId,
                    providerInstanceId = def.optString("instanceId", def.optString("providerInstanceId", "")).trim().ifEmpty { null },
                )
            }
        }
    }

    /** Kept on this phone only: the computer's own "Default machine" setting is the person's to change. */
    fun rememberNewTaskExecutionMachine(hostEnvironmentId: String, machineEnvironmentId: String): CoreActionResult {
        defaults.rememberMachine(hostEnvironmentId, machineEnvironmentId)
        return CoreActionResult.Accepted
    }

    fun loadPaletteProjects(): CoreValueResult<List<PaletteProject>> = CoreValueResult.Success(
        runtime.frames.allProjects().map { (envId, proj) -> PaletteProject(envId, proj.id, proj.title, proj.workspaceRoot, proj.pinned, proj.archived) },
    )

    suspend fun searchThreadMessagesScoped(
        environmentIds: List<String>, query: String, scope: String? = null, threadId: String? = null, projectIds: List<String>? = null,
    ): CoreValueResult<List<ThreadMessageSearchMatch>> {
        val trimmedQuery = query.trim().take(200)
        if (trimmedQuery.codePointCount(0, trimmedQuery.length) < 2) return CoreValueResult.Success(emptyList())
        val cleanScope = scope?.trim()?.lowercase()?.takeIf { it in setOf("thread", "subtree", "project", "all") }
        val parsedThread = threadId?.takeIf(String::isNotBlank)?.let(HostScopedThreadId::parse)
        val rawThreadId = parsedThread?.threadId?.takeIf(String::isNotBlank)
        val isThreadOrSubtree = cleanScope == "thread" || cleanScope == "subtree"
        if (isThreadOrSubtree && rawThreadId.isNullOrBlank()) return CoreValueResult.Failure("Search scope '$cleanScope' requires a threadId.", errorCode = "invalid_request")
        if (cleanScope == "project" && projectIds.isNullOrEmpty()) return CoreValueResult.Failure("Search scope 'project' requires projectIds.", errorCode = "invalid_request")
        val explicitFilter = environmentIds.mapNotNull { it.trim().takeIf(String::isNotEmpty) }.toSet()
        val requested = when {
            isThreadOrSubtree && !parsedThread?.environmentId.isNullOrBlank() -> listOf(parsedThread!!.environmentId)
            explicitFilter.isNotEmpty() -> explicitFilter.toList()
            else -> runtime.workspaceFlow.value.hosts.map { it.id }
        }
        if (requested.isEmpty()) return CoreValueResult.Success(emptyList())
        val targetsByTransport = LinkedHashMap<String, Pair<Boolean, LinkedHashSet<String>>>()
        for (envId in requested) {
            val (transport, machineRef) = runtime.resolveTransportAndMachine(envId)
            val key = transport?.takeIf(String::isNotBlank) ?: envId
            val entry = targetsByTransport.getOrPut(key) { false to LinkedHashSet() }
            val remoteId = machineRef?.optNonNullString("nodeId")?.trim().orEmpty()
            if (remoteId.isNotEmpty()) entry.second.add(remoteId) else targetsByTransport[key] = true to entry.second
        }
        val dispatchTargets = if (isThreadOrSubtree) {
            targetsByTransport.filterValues { it.first }.ifEmpty {
                return CoreValueResult.Failure("Thread-scoped search requires a direct connection to this computer.", isUnavailable = true, errorCode = "not_available")
            }
        } else targetsByTransport
        val answers = coroutineScope {
            dispatchTargets.map { (transportEnv, routing) ->
                val target = ThreadSearchTarget(transportEnv, includesLocal = routing.first, relayedHostIds = routing.second)
                async {
                    val params = JSONObject().put("query", trimmedQuery).put("limit", 30).apply {
                        if (cleanScope != null) put("scope", cleanScope)
                        if (isThreadOrSubtree) put("threadId", rawThreadId)
                        else if (!target.includesLocal && target.relayedHostIds.isNotEmpty()) put("hosts", JSONArray(target.relayedHostIds.take(32)))
                        if (cleanScope == "project" && !projectIds.isNullOrEmpty()) put("projectIds", JSONArray(projectIds.take(200)))
                    }
                    val result = runtime.performCanonicalRpc(transportEnv, "search_threads", params, freshCid())
                    result to ThreadSearchAnswer(target, (result as? CoreValueResult.Success)?.let { ThreadSearchReply.parse(it.value, transportEnv) })
                }
            }.awaitAll()
        }
        if (answers.all { (_, answer) -> answer.reply == null }) {
            // No machine answered, which is not the same as no match.
            return answers.firstNotNullOfOrNull { (result, _) -> result as? CoreValueResult.Failure }
                ?: CoreValueResult.Failure("The computers sent an answer this app could not read.", errorCode = "invalid_response")
        }
        val matches = answers.flatMap { (_, answer) -> answer.reply?.matches.orEmpty() }
            .filter { explicitFilter.isEmpty() || it.environmentId in explicitFilter }
            .distinctBy { Triple(it.environmentId, it.threadId, it.messageId) }
        val unavailable = unavailableSearchHostNames(answers.map { it.second }, requested.toSet(), runtime.workspaceFlow.value.hosts)
        return CoreValueResult.Success(ThreadSearchMatches(matches, unavailable))
    }

    /** [window] is the range the person picked; without one the ledger covers all time. */
    suspend fun loadScopedUsageLedger(
        target: UsageScopedTarget, refresh: Boolean, window: UsageWindowRequest? = null,
    ): CoreValueResult<ScopedUsageLedgerData> {
        val requested = window ?: ALL_TIME_USAGE_WINDOW
        val directEnvId = (target as? UsageScopedTarget.Machine)?.nodeId?.takeIf(runtime::isConnected)
        val params = JSONObject().apply {
            if (refresh) put("refresh", true)
            when (target) {
                UsageScopedTarget.Fleet -> put("fleet", true)
                is UsageScopedTarget.Machine -> if (directEnvId == null) put("machine", runtime.machineRefJson(target.nodeId))
            }
        }
        val viaHostLabel = directEnvId?.let { id -> runtime.workspaceFlow.value.hosts.firstOrNull { it.id == id }?.name }
            ?: runtime.workspaceFlow.value.activeEnvironmentName ?: "Host"
        return when (val res = runtime.performCanonicalRpc(directEnvId, LiveGoatCoreClient.METHOD_QUERY_USAGE, params, null)) {
            is CoreValueResult.Failure -> {
                val lower = res.message.lowercase()
                if (listOf("unknown_frame", "not_available", "unsupported", "invalid_request").any(lower::contains)) {
                    CoreValueResult.Success(ScopedUsageLedgerData(status = ScopedLedgerResultStatus.UNSUPPORTED, viaHostLabel = viaHostLabel))
                } else res
            }
            is CoreValueResult.Success -> {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: JSONObject()
                val ledger = root.optJSONObject("usageLedger") ?: root.optJSONObject("value")?.optJSONObject("usageLedger") ?: root.optJSONObject("snapshot")
                val reportObj = root.optJSONObject("usageLedgerScope") ?: root.optJSONObject("value")?.optJSONObject("usageLedgerScope")
                val targetEnvId = if (target is UsageScopedTarget.Machine) target.nodeId else (directEnvId ?: runtime.activeEnvironmentId ?: "fleet")
                val targetLabel = if (target is UsageScopedTarget.Machine) target.name.ifBlank { target.nodeId } else "All machines"
                val summary = ledger?.let {
                    runtime.frames.usageAndCatalog.parseLedgerToEnvironmentSummary(
                        targetEnvId, targetLabel, targetEnvId,
                        directEnvId != null || runtime.workspaceFlow.value.hosts.any { h -> h.isOnline },
                        it, requested,
                    )
                }
                CoreValueResult.Success(
                    ScopedUsageLedgerData(
                        status = ScopedLedgerResultStatus.READY, viaHostLabel = viaHostLabel, summary = summary,
                        machines = parseScopedMachineReports(reportObj?.optJSONArray("machines"), usageTotalsKey(requested)),
                        omittedMachines = reportObj?.optInt("omittedMachines", 0)?.coerceAtLeast(0) ?: 0,
                    ),
                )
            }
        }
    }

    private fun parseScopedMachineReports(arr: JSONArray?, totalsKey: String = "all"): List<UsageMachineLedgerReport> = buildList(arr?.length() ?: 0) {
        for (i in 0 until (arr?.length() ?: 0)) {
            val obj = arr?.optJSONObject(i) ?: continue
            val machineObj = obj.optJSONObject("machine")
            val nodeId = machineObj?.optString("nodeId", "")?.trim().orEmpty().ifEmpty { continue }
            val status = when (obj.optString("status", "").trim().lowercase()) {
                "reporting" -> UsageMachineLedgerStatus.REPORTING
                "unsupported" -> UsageMachineLedgerStatus.UNSUPPORTED
                else -> UsageMachineLedgerStatus.UNREACHABLE
            }
            val totals = obj.optJSONObject("totals")?.optJSONObject(totalsKey)
            add(
                UsageMachineLedgerReport(
                    nodeId = nodeId,
                    name = machineObj?.optString("name", nodeId)?.trim().orEmpty().ifEmpty { nodeId },
                    status = status,
                    totalTokens = totals?.takeIf { it.has("totalTokens") && !it.isNull("totalTokens") }?.optLong("totalTokens"),
                    costUsd = totals?.takeIf { it.has("effectiveCostUsd") && !it.isNull("effectiveCostUsd") }?.optDouble("effectiveCostUsd")?.takeIf { !it.isNaN() },
                ),
            )
        }
    }

    suspend fun loadFleetUsageSnapshot(): CoreValueResult<UsageFleetOverview> {
        val workspace = runtime.workspaceFlow.value
        val hosts = workspace.hosts
        val threadsByEnv = workspace.threads.groupBy { HostScopedThreadId.parse(it.id, it.environmentId).environmentId }
        val reportByNode = HashMap<String, UsageMachineLedgerReport>()
        if (hosts.any { it.isOnline || runtime.isConnected(it.id) }) {
            val fleetResp = runtime.performCanonicalRpc(null, LiveGoatCoreClient.METHOD_QUERY_USAGE, JSONObject().put("fleet", true), null)
            if (fleetResp is CoreValueResult.Success) {
                val root = runCatching { JSONObject(fleetResp.value) }.getOrNull()
                val reportObj = root?.optJSONObject("usageLedgerScope") ?: root?.optJSONObject("value")?.optJSONObject("usageLedgerScope")
                parseScopedMachineReports(reportObj?.optJSONArray("machines")).forEach { reportByNode[it.nodeId] = it }
            }
        }
        val machines = hosts.map { host ->
            val envThreads = threadsByEnv[host.id].orEmpty().filter { it.isRunning || it.needsAttention }.map { t ->
                UsageFleetThread(
                    t.id, host.id, t.title.ifBlank { t.id },
                    if (t.needsAttention) UsageFleetThreadState.ATTENTION else UsageFleetThreadState.RUNNING,
                    t.projectName.ifBlank { host.name },
                )
            }
            val answering = when (reportByNode[host.id]?.status) {
                UsageMachineLedgerStatus.REPORTING -> true
                UsageMachineLedgerStatus.UNREACHABLE -> false
                else -> host.isOnline || runtime.isConnected(host.id)
            }
            UsageFleetMachine(id = host.id, environmentId = host.id, label = host.name, answering = answering, connectionLabel = host.routeKind.label, threads = envThreads)
        }
        return CoreValueResult.Success(UsageFleetOverview(machines = machines))
    }

    suspend fun forkThreadFromMessage(threadId: String, messageId: String): Pair<CoreActionResult, String?> {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(scoped.environmentId.ifBlank { null })
        val params = JSONObject().put("threadId", scoped.threadId).apply {
            if (messageId.isNotBlank()) put("runId", messageId)
            machineRef?.let { put("machine", it) }
        }
        return when (val res = runtime.performCanonicalRpc(transportEnv, "fork_thread", params, freshCid())) {
            is CoreValueResult.Failure -> CoreActionResult.Unavailable(res.message) to null
            is CoreValueResult.Success -> {
                val created = runCatching { JSONObject(res.value).optString("threadId") }.getOrDefault("")
                val env = scoped.environmentId.ifBlank { runtime.activeEnvironmentId.orEmpty() }
                CoreActionResult.Accepted to created.takeIf(String::isNotBlank)?.let { HostScopedThreadId.format(env, it) }
            }
        }
    }

    suspend fun loadOlderThreadHistory(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        if (!inFlightOlderHistoryThreads.add(scoped.compositeId)) return CoreActionResult.Accepted
        try {
            val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(scoped.environmentId.ifBlank { null })
            val gapState = runtime.frames.replayGapState(scoped.environmentId, scoped.threadId)
            if (gapState?.replayGap != null && gapState.inFlightReqId == null) {
                val socket = runtime.resolveAttachedSocket(transportEnv)
                if (socket != null) {
                    val bfReqId = "bf-${UUID.randomUUID()}"
                    val rustMachine = machineRef?.let {
                        RustBackfillMachineRef(it.optNonNullString("nodeId"), it.optNonNullString("name"))
                    }
                    val cmd = runtime.frames.beginHistoryBackfill(scoped.environmentId, scoped.threadId, bfReqId, rustMachine, limit = 100)
                    if (cmd != null) {
                        val waiter = runtime.frames.registerBackfillWaiter(bfReqId, scoped.environmentId, scoped.compositeId)
                        try {
                            runtime.bridge.sendRawTextFrame(socket.socketId, cmd.wireJson)
                            val appliedMinSeq = withTimeoutOrNull(5_000L) { waiter.await() }
                            if (waiter.isCompleted && !waiter.isCancelled) {
                                if (appliedMinSeq != null && appliedMinSeq > 0L) {
                                    oldestLoadedSeqByThread.merge(scoped.compositeId, appliedMinSeq, ::minOf)
                                    runtime.recordOldestLoadedSeq(scoped.compositeId, appliedMinSeq)
                                }
                                return CoreActionResult.Accepted
                            }
                            runtime.frames.failHistoryBackfill(scoped.environmentId, scoped.threadId, bfReqId, "history_backfill timeout")
                        } catch (cancelled: CancellationException) {
                            runtime.frames.failHistoryBackfill(scoped.environmentId, scoped.threadId, bfReqId, "cancelled")
                            throw cancelled
                        } catch (err: Throwable) {
                            runtime.frames.failHistoryBackfill(scoped.environmentId, scoped.threadId, bfReqId, err.message ?: "history_backfill failed")
                        } finally {
                            runtime.frames.removeBackfillWaiter(bfReqId)
                        }
                    }
                }
            }

            val minExistingSeq = runtime.threadFlows[scoped.compositeId]?.value?.items?.mapNotNull { it.seq?.takeIf { s -> s > 0L } }?.minOrNull()
            val trackedOldest = listOfNotNull(oldestLoadedSeqByThread[scoped.compositeId], runtime.oldestLoadedSeqForThread(scoped.compositeId)).minOrNull()
            val beforeSeq = listOfNotNull(trackedOldest, minExistingSeq).minOrNull()
                ?: runtime.latestSeqForThread(scoped.compositeId).takeIf { it > 0L } ?: 9_007_199_254_740_991L
            if (beforeSeq <= 1L) {
                runtime.threadFlows[scoped.compositeId]?.update { it?.copy(hasMoreHistory = false) }
                return CoreActionResult.Accepted
            }
            val params = JSONObject().put("threadId", scoped.threadId).put("before", beforeSeq).put("limit", 50)
                .apply { machineRef?.let { put("machine", it) } }
            return when (val res = runtime.performCanonicalRpc(transportEnv, LiveGoatCoreClient.METHOD_READ_PAGE, params, null)) {
                is CoreValueResult.Failure -> CoreActionResult.Unavailable(res.message)
                is CoreValueResult.Success -> {
                    val page = LiveGoatCoreClientProjections.parseThreadPage(res.value)
                    val lineSeqs = page.items.mapNotNull { it.seq?.takeIf { s -> s > 0L } }
                    val reconciled = runtime.frames.reconcilePageReadWithReplayGap(
                        scoped.environmentId, scoped.threadId, beforeSeq, lineSeqs, page.hasMore, isInternal = false,
                    )
                    val minSeq = page.oldestSeq ?: page.minSeq.takeIf { it > 0L } ?: Long.MAX_VALUE
                    val cursorAdvanced = minSeq < Long.MAX_VALUE && minSeq < beforeSeq
                    if (minSeq < Long.MAX_VALUE) {
                        oldestLoadedSeqByThread.merge(scoped.compositeId, minSeq, ::minOf)
                        runtime.recordOldestLoadedSeq(scoped.compositeId, minSeq)
                    }
                    page.items.forEach { item ->
                        item.attachments.forEach { att -> runtime.frames.recordAttachmentThread(scoped.environmentId, scoped.threadId, att.id) }
                    }
                    val nextHasMore = (reconciled?.hasOlder ?: false) ||
                        (page.hasMore && !(page.items.isEmpty() && minSeq == Long.MAX_VALUE) && minSeq > 1L && (minSeq == Long.MAX_VALUE || cursorAdvanced))
                    val flow = runtime.threadFlows.getOrPut(scoped.compositeId) { MutableStateFlow(runtime.defaultThreadSnapshot(scoped.compositeId)) }
                    flow.update { current ->
                        val base = current ?: runtime.defaultThreadSnapshot(scoped.compositeId)
                        val existingIds = base.items.mapTo(HashSet()) { it.id }
                        val olderUnique = page.items.filterNot { it.id in existingIds }
                        val nextItems = if (olderUnique.isNotEmpty()) {
                            val hasSeq = base.items.any { (it.seq ?: 0L) > 0L } && olderUnique.any { (it.seq ?: 0L) > 0L }
                            if (hasSeq) LiveGoatCoreClientFeedParser.mergeFeedItemsNewestFirst(base.items, olderUnique.asReversed(), evictStreamingPlaceholders = false)
                            else base.items + olderUnique
                        } else base.items
                        base.copy(items = nextItems, hasMoreHistory = nextHasMore)
                    }
                    CoreActionResult.Accepted
                }
            }
        } finally {
            inFlightOlderHistoryThreads.remove(scoped.compositeId)
        }
    }
}

/** [CoreValueResult.Failure.errorCode] of an attachment that did not upload; sending again may work. */
internal const val NEW_TASK_UPLOAD_FAILED = "attachment_upload_failed"

/** A pull request checkout may fetch from the forge first. */
private const val PULL_REQUEST_CHECKOUT_TIMEOUT_MS = 120_000L
