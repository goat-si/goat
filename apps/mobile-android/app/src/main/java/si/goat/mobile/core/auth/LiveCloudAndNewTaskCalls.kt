package si.goat.mobile.core.auth

import kotlinx.coroutines.currentCoroutineContext
import si.goat.mobile.core.copyWhileShared
import si.goat.mobile.core.models.ScopedUsageWindow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.sync.withLock
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.core.media.LiveAttachmentUpload
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.NewTaskBranch
import si.goat.mobile.core.models.NewTaskBranchPage
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskFleetStartRequest
import si.goat.mobile.core.models.NewTaskFleetStartResult
import si.goat.mobile.core.models.NewTaskModelCatalog
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskPullRequestHead
import si.goat.mobile.core.models.NewTaskStartRequest
import si.goat.mobile.core.models.NewTaskStarted
import si.goat.mobile.core.models.NewTaskUploadedAttachment
import si.goat.mobile.core.models.PaletteProject
import si.goat.mobile.core.models.ThreadMessageSearchMatch
import si.goat.mobile.core.rpc.LiveGoatCoreClient
import si.goat.mobile.core.rpc.LiveGoatCoreClientActions
import si.goat.mobile.core.rpc.LiveGoatCoreClientRuntime
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.library.projects.ApprovalKeyBindResult
import si.goat.mobile.features.library.projects.ApproveQrPayload
import si.goat.mobile.features.library.projects.BindApprovalKeyRequest
import si.goat.mobile.features.library.projects.CheckoutKey
import si.goat.mobile.features.library.projects.CloudAccountSnapshot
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
import si.goat.mobile.features.threads.ComposerAttachHostCalls
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerFileAttachmentCapability
import si.goat.mobile.features.threads.ThreadPersistenceState
import si.goat.mobile.features.usage.LiveGoatCoreClientUsageAndCatalog
import si.goat.mobile.features.usage.ScopedUsageLedgerData
import si.goat.mobile.features.usage.UsageFleetOverview
import si.goat.mobile.features.usage.UsageResetCreditOutcome
import si.goat.mobile.features.usage.UsageResetCreditStatus
import si.goat.mobile.features.usage.UsageScopedTarget
import si.goat.mobile.features.usage.UsageSnapshotData
import si.goat.mobile.features.usage.UsageWindowRequest
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

/**
 * Live implementation of [Wave12GCloudCoreCalls], [ComposerAttachHostCalls], and facade delegating
 * NewTask catalog/RPCs, Command Palette search, extended Usage, and Thread fork/history calls to
 * [LiveNewTaskAndHistoryCalls] and Cloud Auth / QR Approval calls to [LiveCloudAuthAndQrController].
 */
internal class LiveCloudAndNewTaskCalls(
    private val runtime: LiveGoatCoreClientRuntime,
    private val actions: LiveGoatCoreClientActions,
    private val cloudAuth: LiveCloudAuthAndQrController,
    private val reconnectHost: suspend (String) -> CoreActionResult,
    private val loadUsageSummary: suspend (UsageWindowRequest, Set<String>?, Boolean) -> CoreValueResult<UsageSnapshotData>,
    uploader: ((String) -> LiveAttachmentUpload)? = null,
) : Wave12GCloudCoreCalls, ComposerAttachHostCalls {

    private val newTaskAndHistory = LiveNewTaskAndHistoryCalls(runtime, actions, uploader)
    private val persistenceByThread = ConcurrentHashMap<String, Boolean>()
    private val pendingShares = ConcurrentHashMap<String, IncomingShareDraft>()

    private fun freshCid(): String = "crq-${UUID.randomUUID()}"

    // ---- NewTask Catalog + Delegates ----

    val newTaskCatalog: StateFlow<NewTaskCatalog> get() = newTaskAndHistory.newTaskCatalog

    suspend fun loadNewTaskModels(environmentId: String, projectId: String): CoreValueResult<NewTaskModelCatalog> =
        newTaskAndHistory.loadNewTaskModels(environmentId, projectId)

    suspend fun loadNewTaskBranches(environmentId: String, projectId: String, query: String, cursor: String?): CoreValueResult<NewTaskBranchPage> =
        newTaskAndHistory.loadNewTaskBranches(environmentId, projectId, query, cursor)

    suspend fun checkoutNewTaskBranch(environmentId: String, projectId: String, branch: String): CoreValueResult<NewTaskBranch> =
        newTaskAndHistory.checkoutNewTaskBranch(environmentId, projectId, branch)

    suspend fun startNewTask(request: NewTaskStartRequest): CoreValueResult<NewTaskStarted> =
        newTaskAndHistory.startNewTask(request)

    suspend fun rememberNewTaskProject(ref: NewTaskProjectRef): CoreActionResult =
        newTaskAndHistory.rememberNewTaskProject(ref)

    suspend fun findPullRequestThread(environmentId: String, projectId: String, repository: String, number: Int): CoreValueResult<String?> =
        newTaskAndHistory.findPullRequestThread(environmentId, projectId, repository, number)

    suspend fun loadPullRequestHead(environmentId: String, projectId: String, repository: String, number: Int): CoreValueResult<NewTaskPullRequestHead> =
        newTaskAndHistory.loadPullRequestHead(environmentId, projectId, repository, number)

    suspend fun prepareFleetStartAttachments(
        transportEnvironmentId: String,
        requestId: String,
        attachments: List<ComposerAttachment>,
    ): CoreValueResult<List<NewTaskUploadedAttachment>> =
        newTaskAndHistory.prepareFleetStartAttachments(transportEnvironmentId, requestId, attachments)

    suspend fun startFleetThread(request: NewTaskFleetStartRequest): NewTaskFleetStartResult =
        newTaskAndHistory.startFleetThread(request)

    suspend fun reconnectNewTaskEnvironment(environmentId: String): CoreActionResult = reconnectHost(environmentId)

    suspend fun openNewTaskFleetMachine(transportEnvironmentId: String, machineEnvironmentId: String): CoreValueResult<Unit> =
        newTaskAndHistory.openNewTaskFleetMachine(transportEnvironmentId, machineEnvironmentId)

    internal fun hydrateFleetMachineOptions(machineEnvironmentId: String, rawJson: String) =
        newTaskAndHistory.hydrateFleetMachineOptions(machineEnvironmentId, rawJson)

    suspend fun rememberNewTaskExecutionMachine(hostEnvironmentId: String, machineEnvironmentId: String): CoreActionResult =
        newTaskAndHistory.rememberNewTaskExecutionMachine(hostEnvironmentId, machineEnvironmentId)

    // ---- Command Palette, Extended Usage & Thread Fork / History Delegates ----

    suspend fun loadPaletteProjects(): CoreValueResult<List<PaletteProject>> =
        newTaskAndHistory.loadPaletteProjects()

    suspend fun searchThreadMessages(environmentIds: List<String>, query: String): CoreValueResult<List<ThreadMessageSearchMatch>> =
        newTaskAndHistory.searchThreadMessagesScoped(environmentIds, query)

    suspend fun searchThreadMessagesScoped(
        environmentIds: List<String>,
        query: String,
        scope: String? = null,
        threadId: String? = null,
        projectIds: List<String>? = null,
    ): CoreValueResult<List<ThreadMessageSearchMatch>> =
        newTaskAndHistory.searchThreadMessagesScoped(environmentIds, query, scope, threadId, projectIds)

    suspend fun hostMemoryAvailable(environmentId: String): CoreValueResult<Boolean> =
        CoreValueResult.Success(runtime.performCanonicalRpc(environmentId, "memory_list_files", JSONObject(), freshCid()) is CoreValueResult.Success)

    suspend fun loadScopedUsageLedger(target: UsageScopedTarget, refresh: Boolean): CoreValueResult<ScopedUsageLedgerData> =
        newTaskAndHistory.loadScopedUsageLedger(target, refresh, currentCoroutineContext()[ScopedUsageWindow]?.window)

    suspend fun consumeUsageResetCredit(
        environmentId: String,
        accountId: String,
        creditId: String?,
    ): CoreValueResult<UsageResetCreditOutcome> {
        val cleanEnv = environmentId.trim()
        val cleanAccount = accountId.trim()
        val cleanCredit = creditId?.trim()?.takeIf { it.isNotEmpty() }
        if (cleanEnv.isEmpty() || cleanAccount.isEmpty()) {
            return CoreValueResult.Failure("Provider account is required to redeem a reset credit.")
        }
        val sourceMatch = parseUsageLimitSourceTarget(cleanAccount)
        if (sourceMatch != null && cleanCredit == null) {
            return CoreValueResult.Failure("A reset credit identifier is required for this account.")
        }
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(cleanEnv)
        if (transportEnv.isNullOrBlank()) {
            return CoreValueResult.Failure("Host is not connected.", isUnavailable = true)
        }
        val params = buildConsumeResetCreditParams(cleanAccount, cleanCredit, sourceMatch, machineRef)
        return when (val res = runtime.performCanonicalRpc(transportEnv, METHOD_PROVIDER_CONSUME_RESET_CREDIT, params, freshCid())) {
            is CoreValueResult.Failure -> {
                val code = res.errorCode?.trim()?.lowercase().orEmpty()
                val msg = res.message.trim()
                val unavailable = res.isUnavailable ||
                    code in UNSUPPORTED_RESET_CREDIT_ERROR_CODES ||
                    msg.contains("unsupported", ignoreCase = true) ||
                    msg.contains("unknown method", ignoreCase = true) ||
                    msg.contains("not implemented", ignoreCase = true) ||
                    msg.contains("desktop", ignoreCase = true)
                CoreValueResult.Failure(
                    message = msg.ifEmpty { "Could not use the reset credit." },
                    isUnavailable = unavailable,
                    errorCode = res.errorCode,
                )
            }
            is CoreValueResult.Success -> parseConsumeResetCreditResult(res.value)
        }
    }

    private fun buildConsumeResetCreditParams(
        accountId: String,
        creditId: String?,
        sourceMatch: Pair<String, String>?,
        machineRef: JSONObject?,
    ): JSONObject {
        val params = JSONObject()
        if (sourceMatch != null && creditId != null) {
            params.put("sourceId", sourceMatch.first)
            params.put("accountId", sourceMatch.second)
            params.put("creditId", creditId)
        } else {
            params.put("instanceId", accountId)
            if (creditId != null) params.put("creditId", creditId)
        }
        if (machineRef != null) params.put("machine", machineRef)
        return params
    }

    private fun parseUsageLimitSourceTarget(accountId: String): Pair<String, String>? {
        val prefixes = listOf("source:", "hub:")
        val prefix = prefixes.firstOrNull { accountId.startsWith(it) } ?: return null
        val rest = accountId.removePrefix(prefix)
        val sep = rest.indexOf(':')
        if (sep <= 0 || sep >= rest.lastIndex) return null
        val sourceId = rest.substring(0, sep).trim()
        val rawAccountId = rest.substring(sep + 1).trim()
        return if (sourceId.isNotEmpty() && rawAccountId.isNotEmpty()) sourceId to rawAccountId else null
    }

    private fun parseConsumeResetCreditResult(rawJson: String): CoreValueResult<UsageResetCreditOutcome> {
        val root = runCatching { JSONObject(rawJson) }.getOrNull()
            ?: return CoreValueResult.Failure("Invalid reset credit response from host.")
        val payload = root.optJSONObject("value") ?: root.optJSONObject("result") ?: root
        val rawOutcome = if (payload.isNull("outcome")) "" else payload.optString("outcome", "").trim()
        val status = when (rawOutcome) {
            "reset" -> UsageResetCreditStatus.RESET
            "nothingToReset", "nothing_to_reset" -> UsageResetCreditStatus.NOTHING_TO_RESET
            "noCredit", "no_credit" -> UsageResetCreditStatus.NO_CREDIT
            "alreadyRedeemed", "already_redeemed" -> UsageResetCreditStatus.ALREADY_REDEEMED
            else -> return CoreValueResult.Failure(
                "Host did not confirm reset credit redemption.",
                isUnavailable = false,
            )
        }
        val warning = if (payload.isNull("warning")) null else payload.optString("warning", "").trim().takeIf { it.isNotEmpty() }
        return CoreValueResult.Success(UsageResetCreditOutcome(status = status, warning = warning))
    }

    // S10-05: Rust `ClientFrame::UpdateSettings` does not expose a Cursor keychain usage toggle.
    suspend fun enableCursorKeychainUsage(environmentId: String): CoreActionResult =
        CoreActionResult.Unavailable("Cursor keychain usage is not supported on this host.")

    suspend fun loadFleetUsageSnapshot(): CoreValueResult<UsageFleetOverview> =
        newTaskAndHistory.loadFleetUsageSnapshot()

    suspend fun forkThreadFromMessage(threadId: String, messageId: String): Pair<CoreActionResult, String?> =
        newTaskAndHistory.forkThreadFromMessage(threadId, messageId)

    suspend fun loadOlderThreadHistory(threadId: String): CoreActionResult =
        newTaskAndHistory.loadOlderThreadHistory(threadId)

    // ---- Wave12GCloudCoreCalls ----

    private fun actionToCloudResult(res: CoreActionResult): CoreValueResult<CloudAccountSnapshot> = when (res) {
        CoreActionResult.Accepted, is CoreActionResult.QueuedOffline -> CoreValueResult.Success(cloudAuth.toCloudAccountSnapshot())
        is CoreActionResult.Unavailable -> CoreValueResult.Failure(res.reason, isUnavailable = true)
        is CoreActionResult.Rejected -> CoreValueResult.Failure(res.message)
    }

    override suspend fun refreshCloudAccount(): CoreValueResult<CloudAccountSnapshot> = cloudAuth.refreshCloudAccount()

    override suspend fun signInCloudAccount(): CoreValueResult<CloudAccountSnapshot> =
        actionToCloudResult(cloudAuth.beginAccountSignIn())

    override suspend fun cancelCloudSignIn(): CoreValueResult<CloudAccountSnapshot> {
        cloudAuth.cancelAccountSignIn()
        return CoreValueResult.Success(cloudAuth.toCloudAccountSnapshot())
    }

    override suspend fun continueCloudSignIn(): CoreValueResult<CloudAccountSnapshot> =
        actionToCloudResult(cloudAuth.continueAccountSignIn())

    override suspend fun signOutCloudAccount(): CoreActionResult = cloudAuth.signOutAccount()

    override suspend fun requestCloudMachineApproval(nodeId: String): CoreValueResult<CloudAccountSnapshot> =
        actionToCloudResult(cloudAuth.connectAccountMachine(nodeId))

    override suspend fun loadLatestCloudRun(threadId: String): CoreValueResult<CloudRunCard?> {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val snap = runtime.threadFlows[scoped.compositeId]?.value
        val summary = runtime.workspaceFlow.value.threads.firstOrNull {
            val parsed = HostScopedThreadId.parse(it.id, it.environmentId)
            parsed.compositeId == scoped.compositeId || parsed.threadId == scoped.threadId
        }
        val cloudItem = snap?.items?.firstOrNull {
            it.body.contains("cloud run", ignoreCase = true) || it.authorLabel.contains("cloud", ignoreCase = true)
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
        val params = JSONObject().put("threadId", scoped.threadId).apply { machineRef?.let { put("machine", it) } }
        return actions.rpcToAction(transportEnv, "retry_thread", params)
    }

    override suspend fun loadManagedProjects(): CoreValueResult<List<ProjectGroup>> {
        val hostsById = runtime.workspaceFlow.value.hosts.associateBy { it.id }
        val groups = runtime.frames.allProjects().groupBy { (_, proj) -> proj.title.ifBlank { proj.id } }.map { (name, items) ->
            ProjectGroup(
                id = items.first().second.id,
                name = name,
                members = items.map { (envId, proj) ->
                    ProjectCheckout(proj.id, proj.title, envId, hostsById[envId]?.name ?: envId, proj.workspaceRoot)
                },
            )
        }
        return CoreValueResult.Success(groups)
    }

    override suspend fun loadManagedProjectThreads(groupId: String, members: Set<CheckoutKey>): CoreValueResult<ProjectThreadsSummary> {
        val envIds = members.map { it.environmentId }.toSet()
        val projectIds = members.map { it.projectId }.toSet()
        val matchingTitles = runtime.frames.allProjects()
            .filter { (envId, proj) -> (envIds.isEmpty() || envId in envIds) && (projectIds.isEmpty() || proj.id in projectIds || proj.id == groupId) }
            .map { (envId, proj) -> envId to proj.title.trim().lowercase() }
            .filter { it.second.isNotEmpty() }
            .toSet()
        val threads = runtime.workspaceFlow.value.threads
            .filter { thread ->
                if (envIds.isNotEmpty() && thread.environmentId !in envIds) return@filter false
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

    override suspend fun deleteManagedProject(environmentId: String, projectId: String, force: Boolean): CoreActionResult =
        actions.rpcToAction(environmentId, "delete_project", JSONObject().put("projectId", projectId).put("force", force))

    override suspend fun updateManagedProject(environmentId: String, projectId: String, update: ProjectMetadataUpdate): CoreActionResult {
        val params = JSONObject().put("projectId", projectId).apply {
            update.title?.let { put("title", it) }
            update.pinned?.let { put("pinned", it) }
            update.archived?.let { put("archived", it) }
        }
        return actions.rpcToAction(environmentId, "update_project", params)
    }

    override suspend fun setManagedProjectActionsEnabled(environmentId: String, projectId: String, enabled: Boolean): CoreActionResult =
        actions.rpcToAction(environmentId, "update_project", JSONObject().put("projectId", projectId).put("repositoryActionsEnabled", enabled))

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

    override suspend fun requestApprovalKeyBinding(nodeId: String, body: BindApprovalKeyRequest): CoreValueResult<ApprovalKeyBindResult> =
        cloudAuth.requestApprovalKeyBinding(nodeId, body)

    override suspend fun loadPendingIncomingShares(ingestNative: Boolean): CoreValueResult<List<IncomingShareDraft>> =
        CoreValueResult.Success(pendingShares.values.copyWhileShared())

    override suspend fun consumeIncomingShare(id: String): CoreActionResult {
        pendingShares.remove(id)
        return CoreActionResult.Accepted
    }

    // ---- ComposerAttachHostCalls ----

    override suspend fun getComposerFileAttachmentCapability(environmentId: String): CoreValueResult<ComposerFileAttachmentCapability> =
        CoreValueResult.Success(
            ComposerFileAttachmentCapability(
                supported = runtime.isConnected(environmentId),
                maxUploadBytes = ComposerFileAttachmentCapability.DEFAULT_FILE_UPLOAD_MAX_BYTES,
                attachmentUploadsEnabled = runtime.isConnected(environmentId),
            ),
        )

    override suspend fun getQuestionAttachmentsCapability(environmentId: String): CoreValueResult<Boolean> =
        CoreValueResult.Success(false)

    override suspend fun getThreadPersistenceState(threadId: String): CoreValueResult<ThreadPersistenceState> {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val currentSel = runtime.frames.threadModels.current(scoped.compositeId)
        val hydrated = if (currentSel.modelId.isNotBlank() || currentSel.optionSelections.isNotEmpty()) {
            si.goat.mobile.features.threads.detail.ModelPickerState.isPersistent(currentSel)
        } else {
            persistenceByThread[scoped.compositeId] ?: persistenceByThread[threadId] ?: false
        }
        return CoreValueResult.Success(ThreadPersistenceState(supported = true, enabled = hydrated, disabled = false))
    }

    override suspend fun setThreadPersistenceEnabled(threadId: String, enabled: Boolean): CoreValueResult<ThreadPersistenceState> {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val envId = scoped.environmentId.ifBlank { runtime.activeEnvironmentId.orEmpty() }
        if (envId.isEmpty() || !runtime.isConnected(envId)) {
            return CoreValueResult.Failure("Connect this computer before updating persistence mode.", isUnavailable = true)
        }
        val (resolvedTransport, machineRef) = runtime.resolveTransportAndMachine(envId)
        val transportEnv = resolvedTransport ?: envId
        val isRemotePeer = machineRef != null || envId != transportEnv
        val wireNodeId = machineRef?.optString("nodeId", "")?.trim()?.takeIf { it.isNotEmpty() }
            ?: runtime.frames.remoteCardWireNodeId(envId)
        val models = runtime.frames.threadModels
        return models.delivery(transportEnv).withLock {
            val currentSel = models.current(scoped.compositeId)
            val fallbackModel = runtime.frames.usageAndCatalog.availableModels(envId).firstOrNull()
            val resolvedModelId = currentSel.modelId.trim().ifEmpty { fallbackModel?.id.orEmpty() }
            val resolvedInstanceId = currentSel.providerInstanceId?.takeIf { it.isNotBlank() }
                ?: resolvedModelId.takeIf { it.isNotEmpty() }?.let { runtime.frames.usageAndCatalog.providerInstanceId(envId, it) }
                ?: fallbackModel?.providerInstanceId
            if (resolvedModelId.isEmpty() || resolvedInstanceId.isNullOrBlank()) {
                return@withLock CoreValueResult.Failure("Choose an available model on this computer.")
            }
            val nextOptions = LinkedHashMap(currentSel.optionSelections).apply {
                this["persistenceMode"] = si.goat.mobile.features.threads.ComposerOptionValue.Flag(enabled)
            }
            val desired = currentSel.copy(
                modelId = resolvedModelId,
                providerInstanceId = resolvedInstanceId,
                optionSelections = nextOptions,
            )
            val params = runtime.frames.usageAndCatalog.buildChangeThreadParams(
                environmentId = envId,
                rawThreadId = scoped.threadId,
                selection = desired,
                current = currentSel,
                fallbackEnvId = if (isRemotePeer) wireNodeId else transportEnv,
                explicitPersistence = enabled,
            )?.apply {
                machineRef?.let { put("machine", JSONObject(it.toString())) }
            } ?: return@withLock CoreValueResult.Failure("Choose an available model on this computer.")
            val token = models.beginLocalSwitch(scoped.compositeId, desired)
            try {
                when (val res = runtime.performCanonicalRpc(transportEnv, LiveGoatCoreClient.METHOD_CHANGE_THREAD, params, freshCid())) {
                    is CoreValueResult.Failure -> {
                        models.rollbackLocalSwitch(scoped.compositeId, token)
                        res
                    }
                    is CoreValueResult.Success -> {
                        models.confirmLocalSwitch(scoped.compositeId, token, params)
                        persistenceByThread[scoped.compositeId] = enabled
                        CoreValueResult.Success(ThreadPersistenceState(supported = true, enabled = enabled, disabled = false))
                    }
                }
            } catch (error: Throwable) {
                models.rollbackLocalSwitch(scoped.compositeId, token)
                throw error
            }
        }
    }

    companion object {
        const val METHOD_PROVIDER_CONSUME_RESET_CREDIT: String = "provider.consumeResetCredit"
        private val UNSUPPORTED_RESET_CREDIT_ERROR_CODES: Set<String> = setOf(
            "unsupported",
            "unknown_method",
            "method_not_found",
            "local_ui_only",
            "forbidden",
            "not_implemented",
        )
    }
}
