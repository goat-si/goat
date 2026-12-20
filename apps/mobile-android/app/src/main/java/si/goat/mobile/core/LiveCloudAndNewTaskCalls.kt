package si.goat.mobile.core

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.flow.update
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.features.cloudprojects.ApprovalKeyBindResult
import si.goat.mobile.features.cloudprojects.ApproveQrPayload
import si.goat.mobile.features.cloudprojects.BindApprovalKeyRequest
import si.goat.mobile.features.cloudprojects.CheckoutKey
import si.goat.mobile.features.cloudprojects.CloudAccountSnapshot
import si.goat.mobile.features.cloudprojects.CloudAccountStatus
import si.goat.mobile.features.cloudprojects.CloudRunCard
import si.goat.mobile.features.cloudprojects.IncomingShareDraft
import si.goat.mobile.features.cloudprojects.MeshApprovalRequest
import si.goat.mobile.features.cloudprojects.MeshInspect
import si.goat.mobile.features.cloudprojects.PhoneApprovalContext
import si.goat.mobile.features.cloudprojects.ProjectCheckout
import si.goat.mobile.features.cloudprojects.ProjectGroup
import si.goat.mobile.features.cloudprojects.ProjectThreadRef
import si.goat.mobile.features.cloudprojects.TempWebApprovalRequest
import si.goat.mobile.features.cloudprojects.WebInspect
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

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

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    // ---- NewTask Catalog + 12 Calls ----

    val newTaskCatalog: StateFlow<NewTaskCatalog> = combine(
        runtime.workspaceFlow,
        runtime.frames.projectsVersion,
        runtime.newTaskCatalogFlow,
        lastProjectFlow,
    ) { workspace, _, runtimeCatalog, lastProject ->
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
        val projects = runtime.frames.allProjects().map { (envId, proj) ->
            NewTaskProject(
                environmentId = envId,
                id = proj.id,
                title = proj.title,
                workspaceRoot = proj.workspaceRoot,
                isArchived = proj.archived,
            )
        }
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
        val defaultSelection = models.firstOrNull()?.let {
            ComposerSelection(modelId = it.id, modelLabel = it.label, providerInstanceId = it.providerInstanceId)
        }
        return CoreValueResult.Success(NewTaskModelCatalog(models = models, defaultSelection = defaultSelection))
    }

    suspend fun loadNewTaskBranches(
        environmentId: String,
        projectId: String,
        query: String,
        cursor: String?,
    ): CoreValueResult<NewTaskBranchPage> {
        val cwd = runtime.frames.projectsForEnvironment(environmentId)
            .firstOrNull { it.id == projectId }?.workspaceRoot?.ifBlank { "." } ?: "."
        val params = JSONObject().apply {
            put("cwd", cwd)
            if (query.isNotBlank()) put("query", query)
            cursor?.toIntOrNull()?.let { put("cursor", it) }
            put("limit", 100)
        }
        return when (val res = runtime.performCanonicalRpc(environmentId, LiveGitHostCalls.METHOD_LIST_REFS, params, freshCid())) {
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
        val cwd = runtime.frames.projectsForEnvironment(environmentId)
            .firstOrNull { it.id == projectId }?.workspaceRoot?.ifBlank { "." } ?: "."
        val params = JSONObject().put("cwd", cwd).put("branch", branch)
        return when (val res = runtime.performCanonicalRpc(environmentId, LiveGitHostCalls.METHOD_GIT_CHECKOUT_BRANCH, params, freshCid())) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> CoreValueResult.Success(NewTaskBranch(name = branch, current = true))
        }
    }

    suspend fun startNewTask(request: NewTaskStartRequest): CoreValueResult<NewTaskStarted> {
        val params = JSONObject().apply {
            put("kind", "user")
            if (request.projectId.isNotBlank()) put("projectId", request.projectId)
            if (request.workspaceRoot.isNotBlank()) put("cwd", request.workspaceRoot)
            if (request.text.isNotBlank()) put("text", request.text.trim())
            put("runtimeMode", request.runtimeMode.wire)
            put("interactionMode", resolveNewTaskInteractionMode(request.interactionMode).wire)
            put(
                "workspaceStrategy",
                JSONObject().apply {
                    if (request.workspaceMode == NewTaskWorkspaceMode.WORKTREE) {
                        put("type", "worktree")
                        request.branch?.takeIf { it.isNotBlank() }?.let { put("branch", it) }
                        put("startFromOrigin", request.startFromOrigin)
                    } else {
                        put("type", "root")
                        request.branch?.takeIf { it.isNotBlank() }?.let { put("branch", it) }
                    }
                },
            )
            if (request.selection.modelId.isNotBlank()) {
                val inst = request.selection.providerInstanceId
                    ?: runtime.frames.usageAndCatalog.providerInstanceId(request.environmentId, request.selection.modelId)
                if (!inst.isNullOrBlank()) {
                    put("modelSelection", JSONObject().put("instanceId", inst).put("model", request.selection.modelId))
                }
            }
        }
        return when (val res = runtime.performCanonicalRpc(request.environmentId, LiveGoatCoreClient.METHOD_START_THREAD, params, request.requestId)) {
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
        val cwd = runtime.frames.projectsForEnvironment(environmentId)
            .firstOrNull { it.id == projectId }?.workspaceRoot?.ifBlank { "." } ?: "."
        val params = JSONObject()
            .put("cwd", cwd)
            .put("pullRequest", JSONObject().put("host", "github.com").put("repository", repository).put("number", number))
        return when (val res = runtime.performCanonicalRpc(environmentId, "pull_request_linked_threads", params, freshCid())) {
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
        val cwd = runtime.frames.projectsForEnvironment(environmentId)
            .firstOrNull { it.id == projectId }?.workspaceRoot?.ifBlank { "." } ?: "."
        val params = JSONObject()
            .put("cwd", cwd)
            .put("pullRequest", JSONObject().put("host", "github.com").put("repository", repository).put("number", number))
            .put("includeDetail", true)
        return when (val res = runtime.performCanonicalRpc(environmentId, LiveGoatCoreClientDevSurfaces.METHOD_PR_GET, params, freshCid())) {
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
            CoreValueResult.Failure(
                "Uploading attachments for remote fleet thread starts is not supported on this host yet.",
                isUnavailable = false,
            )
        }

    suspend fun startFleetThread(request: NewTaskFleetStartRequest): NewTaskFleetStartResult {
        val params = JSONObject().apply {
            put("kind", "user")
            put("machine", runtime.machineRefJson(request.machineEnvironmentId))
            if (request.projectId.isNotBlank()) put("projectId", request.projectId)
            if (request.workspaceRoot.isNotBlank()) put("cwd", request.workspaceRoot)
            if (request.text.isNotBlank()) put("text", request.text.trim())
            put("runtimeMode", request.runtimeMode.wire)
            put("interactionMode", resolveNewTaskInteractionMode(request.interactionMode).wire)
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
            is CoreValueResult.Success -> CoreValueResult.Success(Unit)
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
    ): CoreValueResult<List<ThreadMessageSearchMatch>> {
        val targets = environmentIds.ifEmpty { runtime.workspaceFlow.value.hosts.map { it.id } }
        val matches = mutableListOf<ThreadMessageSearchMatch>()
        for (envId in targets) {
            val params = JSONObject().put("query", query.trim().take(200)).put("limit", 30)
            val res = runtime.performCanonicalRpc(envId, "search_threads", params, freshCid())
            if (res is CoreValueResult.Success) {
                val root = runCatching { JSONObject(res.value) }.getOrNull() ?: continue
                val wrapper = root.optJSONObject("searchThreads") ?: root
                val arr = wrapper.optJSONArray("matches")
                    ?: wrapper.optJSONArray("hits")
                    ?: root.optJSONArray("matches")
                    ?: root.optJSONArray("hits")
                    ?: continue
                for (i in 0 until arr.length()) {
                    val h = arr.optJSONObject(i) ?: continue
                    val matchEnv = h.optString("host").ifBlank { envId }
                    matches.add(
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
        return CoreValueResult.Success(matches)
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
        val params = JSONObject().apply {
            if (refresh) put("refresh", true)
            when (target) {
                UsageScopedTarget.Fleet -> put("fleet", true)
                is UsageScopedTarget.Machine -> put("machine", runtime.machineRefJson(target.nodeId))
            }
        }
        val directEnvId = (target as? UsageScopedTarget.Machine)?.nodeId?.takeIf { runtime.isConnected(it) }
        return when (val res = runtime.performCanonicalRpc(directEnvId, LiveGoatCoreClient.METHOD_QUERY_USAGE, params, null)) {
            is CoreValueResult.Failure -> res
            is CoreValueResult.Success -> {
                val window = UsageWindowRequest("1970-01-01", "2099-12-31", "UTC")
                val summary = (loadUsageSummary(window, directEnvId?.let { setOf(it) }, false) as? CoreValueResult.Success)
                    ?.value?.environments?.firstOrNull()
                val label = runtime.workspaceFlow.value.activeEnvironmentName ?: "Host"
                CoreValueResult.Success(
                    ScopedUsageLedgerData(
                        status = ScopedLedgerResultStatus.READY,
                        viaHostLabel = label,
                        summary = summary,
                    ),
                )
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

    suspend fun enableCursorKeychainUsage(environmentId: String): CoreActionResult =
        actions.rpcToAction(environmentId, "refresh_providers", JSONObject().put("refreshModels", false))

    suspend fun loadFleetUsageSnapshot(): CoreValueResult<UsageFleetOverview> {
        val hosts = runtime.workspaceFlow.value.hosts
        val machines = hosts.map { host ->
            UsageFleetMachine(
                id = host.id,
                environmentId = host.id,
                label = host.name,
                answering = host.isOnline || runtime.isConnected(host.id),
                connectionLabel = host.routeKind.label,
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
                    val root = runCatching { JSONObject(res.value) }.getOrNull()
                    val pageObj = root?.optJSONObject("page") ?: root
                    val lines = root?.optJSONArray("lines") ?: pageObj?.optJSONArray("lines")
                    var minSeq = Long.MAX_VALUE
                    val lineCount = lines?.length() ?: 0
                    if (lines != null) {
                        for (i in 0 until lineCount) {
                            val seq = lines.optJSONObject(i)?.optLong("seq", -1L) ?: -1L
                            if (seq in 1L until minSeq) minSeq = seq
                        }
                    }
                    val cursorAdvanced = minSeq < Long.MAX_VALUE && minSeq < beforeSeq
                    if (minSeq < Long.MAX_VALUE) {
                        oldestLoadedSeqByThread.merge(scoped.compositeId, minSeq, ::minOf)
                        runtime.recordOldestLoadedSeq(scoped.compositeId, minSeq)
                    }
                    val page = LiveGoatCoreClientProjections.parseThreadPage(res.value)
                    page.items.forEach { item ->
                        item.attachments.forEach { att ->
                            runtime.frames.recordAttachmentThread(scoped.environmentId, scoped.threadId, att.id)
                        }
                    }
                    val explicitHasMore = if (pageObj != null && pageObj.has("hasMore")) pageObj.optBoolean("hasMore") else null
                    val nextHasMore = when {
                        explicitHasMore == false -> false
                        lineCount == 0 && page.items.isEmpty() -> false
                        minSeq <= 1L -> false
                        minSeq < Long.MAX_VALUE && !cursorAdvanced -> false
                        explicitHasMore != null -> explicitHasMore
                        else -> lineCount >= 50 || page.items.size >= 50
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

    override suspend fun loadLatestCloudRun(threadId: String): CoreValueResult<CloudRunCard?> =
        CoreValueResult.Success(null)

    override suspend fun retryCloudRun(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, "retry_thread", JSONObject().put("threadId", scoped.threadId))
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
        val threads = runtime.workspaceFlow.value.threads
            .filter { envIds.isEmpty() || it.environmentId in envIds }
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
        val params = JSONObject().put("threadId", scoped.threadId).put("followUpMode", if (enabled) "steer" else "queue")
        return when (
            val res = runtime.performCanonicalRpc(
                scoped.environmentId.ifBlank { null },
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
