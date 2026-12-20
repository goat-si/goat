package si.goat.mobile.core

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flatMapLatest
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.CutoverMigrationState
import si.goat.mobile.features.cloudprojects.ApprovalKeyBindResult
import si.goat.mobile.features.cloudprojects.ApproveQrPayload
import si.goat.mobile.features.cloudprojects.BindApprovalKeyRequest
import si.goat.mobile.features.cloudprojects.CheckoutKey
import si.goat.mobile.features.cloudprojects.CloudAccountSnapshot
import si.goat.mobile.features.cloudprojects.CloudRunCard
import si.goat.mobile.features.cloudprojects.IncomingShareDraft
import si.goat.mobile.features.cloudprojects.MeshApprovalRequest
import si.goat.mobile.features.cloudprojects.MeshInspect
import si.goat.mobile.features.cloudprojects.PhoneApprovalContext
import si.goat.mobile.features.cloudprojects.ProjectGroup
import si.goat.mobile.features.cloudprojects.TempWebApprovalRequest
import si.goat.mobile.features.cloudprojects.WebInspect
import si.goat.mobile.features.goatbotfull.BotRoutineContext
import si.goat.mobile.features.goatbotfull.GoatBotApprovalRequest
import si.goat.mobile.features.goatbotfull.GoatBotDraftAttachment
import si.goat.mobile.features.goatbotfull.GoatBotFullService
import si.goat.mobile.features.goatbotfull.GoatBotFullSnapshot
import si.goat.mobile.features.goatbotfull.GoatBotSuggestionId
import si.goat.mobile.features.goatbotfull.GoatBotTaskPeek
import si.goat.mobile.features.goatbotfull.GoatBotTaskSearchResult
import si.goat.mobile.features.pullrequests.data.PullRequestActionInput
import si.goat.mobile.features.pullrequests.data.PullRequestActivity
import si.goat.mobile.features.pullrequests.data.PullRequestChangeBreakdown
import si.goat.mobile.features.pullrequests.data.PullRequestCheck
import si.goat.mobile.features.pullrequests.data.PullRequestCoreCalls
import si.goat.mobile.features.pullrequests.data.PullRequestDetail
import si.goat.mobile.features.pullrequests.data.PullRequestDiffInput
import si.goat.mobile.features.pullrequests.data.PullRequestDiffResult
import si.goat.mobile.features.pullrequests.data.PullRequestDiffStat
import si.goat.mobile.features.pullrequests.data.PullRequestEditableCommentKind
import si.goat.mobile.features.pullrequests.data.PullRequestEnvironment
import si.goat.mobile.features.pullrequests.data.PullRequestFileViewedChange
import si.goat.mobile.features.pullrequests.data.PullRequestFilesViewedResult
import si.goat.mobile.features.pullrequests.data.PullRequestFilterOptions
import si.goat.mobile.features.pullrequests.data.PullRequestFilterOptionsInput
import si.goat.mobile.features.pullrequests.data.PullRequestLabelCandidateList
import si.goat.mobile.features.pullrequests.data.PullRequestLinkedThread
import si.goat.mobile.features.pullrequests.data.PullRequestListInput
import si.goat.mobile.features.pullrequests.data.PullRequestListResult
import si.goat.mobile.features.pullrequests.data.PullRequestReactionInput
import si.goat.mobile.features.pullrequests.data.PullRequestRef
import si.goat.mobile.features.pullrequests.data.PullRequestReviewGuideResult
import si.goat.mobile.features.pullrequests.data.PullRequestReviewerCandidate
import si.goat.mobile.features.pullrequests.data.PullRequestReviewerCandidateList
import si.goat.mobile.features.pullrequests.data.PullRequestStack
import si.goat.mobile.features.pullrequests.data.PullRequestSubmitReviewInput
import si.goat.mobile.features.pullrequests.data.PullRequestThreadCommentsResult
import si.goat.mobile.features.pullrequests.data.PullRequestUpdateInput
import si.goat.mobile.features.pullrequests.data.ThreadPullRequestLink
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settingssuite.EnvironmentDetailData
import si.goat.mobile.features.settingssuite.MemoryRemovedBackup
import si.goat.mobile.features.settingssuite.MemoryUndoResult
import si.goat.mobile.features.settingssuite.ScheduledTaskBranchOption
import si.goat.mobile.features.settingssuite.ScheduledTaskEditorCatalog
import si.goat.mobile.features.settingssuite.ScheduledTaskRecord
import si.goat.mobile.features.settingssuite.ScheduledTaskUpsertRequest
import si.goat.mobile.features.settingssuite.ScheduledTaskWebhookSecretRotation
import si.goat.mobile.features.settingssuite.SettingsAgentAlertScope
import si.goat.mobile.features.settingssuite.SettingsMutation
import si.goat.mobile.features.settingssuite.SettingsSuiteService
import si.goat.mobile.features.settingssuite.SettingsSuiteSnapshot
import si.goat.mobile.features.settingssuite.SettingsTaskPatch
import si.goat.mobile.features.settingssuite.WorktreeCleanupPatch
import java.util.concurrent.ConcurrentHashMap

/**
 * Fail-closed forwarding delegate for [CutoverGatedGoatCoreClient], ensuring 100% wrapper parity
 * across all [GoatCoreClient] superinterfaces, [InboxQueueClient], [ThreadsListActionsClient],
 * [SettingsSuiteService], [GoatBotFullService], and [LiveViewHostRpc].
 */
@OptIn(ExperimentalCoroutinesApi::class)
internal class CutoverGatedGoatCoreClientDelegates(
    private val scope: CoroutineScope,
    private val cutoverState: StateFlow<CutoverMigrationState>,
    private val resolvedClientFlow: MutableStateFlow<GoatCoreClient?>,
) : GitHostCalls,
    NotesHostCalls,
    MediaHostCalls,
    PullRequestCoreCalls,
    GoatRichContentHost,
    Wave12GCloudCoreCalls,
    ComposerAttachHostCalls,
    InboxQueueClient,
    ThreadsListActionsClient,
    ThreadsTerminalClient,
    ThreadsListClient,
    FleetHubClient,
    GoatLibraryClient,
    GoatMemoryClient,
    GoatBotLibraryClient,
    GoatRemoteMachinesSource,
    LiveTerminalStreamClient,
    PushRegistrationClient,
    ClientPresenceClient,
    OAuthCallbackClient,
    LiveViewHostRpc,
    ThreadExtendedActionsClient {

    lateinit var resolveClient: suspend () -> GoatCoreClient?
    lateinit var gateMessage: () -> String

    private fun isAllowed(state: CutoverMigrationState): Boolean =
        state is CutoverMigrationState.NoLegacyData || state is CutoverMigrationState.Completed

    private val linkFlows = ConcurrentHashMap<String, StateFlow<EnvironmentLinkPhase>>()
    private val awaitingFlows = ConcurrentHashMap<String, StateFlow<Boolean>>()
    private val terminalSessionFlows = ConcurrentHashMap<String, StateFlow<TerminalSessionItem?>>()

    private fun currentClient(): GoatCoreClient? =
        if (isAllowed(cutoverState.value)) resolvedClientFlow.value else null

    private suspend inline fun <T> gatedValue(block: (GoatCoreClient) -> CoreValueResult<T>): CoreValueResult<T> {
        val client = resolveClient() ?: return CoreValueResult.Failure(gateMessage(), isUnavailable = true)
        return block(client)
    }

    private suspend inline fun gatedAction(block: (GoatCoreClient) -> CoreActionResult): CoreActionResult {
        val client = resolveClient() ?: return CoreActionResult.Unavailable(gateMessage())
        return block(client)
    }

    private suspend inline fun <T> gatedHost(block: (GoatCoreClient) -> HostCallResult<T>): HostCallResult<T> {
        val client = resolveClient()
            ?: return HostCallResult.Failure(HostCallError(code = HostCallError.NOT_CONNECTED, message = gateMessage()))
        return block(client)
    }

    private suspend inline fun <T> gatedM4c(block: (GoatCoreClient) -> M4CResult<T>): M4CResult<T> {
        val client = resolveClient()
            ?: return M4CResult.Failure(M4CServiceError.Offline(gateMessage().ifBlank { "Cutover pending." }))
        return block(client)
    }

    val newTaskCatalog: StateFlow<NewTaskCatalog> = combine(cutoverState, resolvedClientFlow) { state, client ->
        state to client
    }.flatMapLatest { (state, client) ->
        if (isAllowed(state) && client != null) client.newTaskCatalog else flowOf(NewTaskCatalog.NotAttached)
    }.stateIn(scope, SharingStarted.Eagerly, NewTaskCatalog.NotAttached)

    val settingsSuite: SettingsSuiteService = object : SettingsSuiteService {
        override suspend fun loadSnapshot(): M4CResult<SettingsSuiteSnapshot> = gatedM4c { it.settingsSuite.loadSnapshot() }
        override suspend fun apply(mutation: SettingsMutation): M4CResult<SettingsSuiteSnapshot> = gatedM4c { it.settingsSuite.apply(mutation) }
        override suspend fun deleteAccount(email: String, phrase: String): M4CResult<SettingsSuiteSnapshot> = gatedM4c { it.settingsSuite.deleteAccount(email, phrase) }
        override suspend fun revokeWebSession(sessionId: String) = gatedM4c { it.settingsSuite.revokeWebSession(sessionId) }
        override suspend fun revokeAllWebSessions() = gatedM4c { it.settingsSuite.revokeAllWebSessions() }
        override suspend fun setChecklistDismissed(dismissed: Boolean) = gatedM4c { it.settingsSuite.setChecklistDismissed(dismissed) }
        override suspend fun resetChecklistProgress() = gatedM4c { it.settingsSuite.resetChecklistProgress() }
        override suspend fun reconnectMachine(machineId: String) = gatedM4c { it.settingsSuite.reconnectMachine(machineId) }
        override suspend fun refreshDecisions(includeClosed: Boolean) = gatedM4c { it.settingsSuite.refreshDecisions(includeClosed) }
        override suspend fun resetHostAppearance() = gatedM4c { it.settingsSuite.resetHostAppearance() }
        override suspend fun requestNotificationPermission() = gatedM4c { it.settingsSuite.requestNotificationPermission() }
        override suspend fun sendTestNotification() = gatedM4c { it.settingsSuite.sendTestNotification() }
        override suspend fun setAgentAlertScope(scope: SettingsAgentAlertScope) = gatedM4c { it.settingsSuite.setAgentAlertScope(scope) }
        override suspend fun loadVoiceModels(environmentId: String) = gatedM4c { it.settingsSuite.loadVoiceModels(environmentId) }
        override suspend fun downloadVoiceModel(environmentId: String, modelId: String) = gatedM4c { it.settingsSuite.downloadVoiceModel(environmentId, modelId) }
        override suspend fun selectVoiceModel(environmentId: String, modelId: String) = gatedM4c { it.settingsSuite.selectVoiceModel(environmentId, modelId) }
        override suspend fun removeVoiceModel(environmentId: String, modelId: String) = gatedM4c { it.settingsSuite.removeVoiceModel(environmentId, modelId) }
        override suspend fun linkVoiceModels(environmentId: String, path: String) = gatedM4c { it.settingsSuite.linkVoiceModels(environmentId, path) }
        override suspend fun deleteArchivedThread(environmentId: String, threadId: String) = gatedM4c { it.settingsSuite.deleteArchivedThread(environmentId, threadId) }
        override suspend fun removeMemoryWithUndo(environmentId: String, memoryId: String): M4CResult<Pair<SettingsSuiteSnapshot, MemoryRemovedBackup>> = gatedM4c { it.settingsSuite.removeMemoryWithUndo(environmentId, memoryId) }
        override suspend fun undoRemoveMemory(environmentId: String, path: String, content: String): M4CResult<Pair<SettingsSuiteSnapshot, MemoryUndoResult>> = gatedM4c { it.settingsSuite.undoRemoveMemory(environmentId, path, content) }
        override suspend fun loadEnvironmentDetail(environmentId: String): M4CResult<EnvironmentDetailData?> = gatedM4c { it.settingsSuite.loadEnvironmentDetail(environmentId) }
        override suspend fun setEnvironmentAsHub(environmentId: String) = gatedM4c { it.settingsSuite.setEnvironmentAsHub(environmentId) }
        override suspend fun reconnectEnvironment(environmentId: String) = gatedM4c { it.settingsSuite.reconnectEnvironment(environmentId) }
        override suspend fun setEnvironmentEnabled(environmentId: String, enabled: Boolean) = gatedM4c { it.settingsSuite.setEnvironmentEnabled(environmentId, enabled) }
        override suspend fun removeEnvironment(environmentId: String) = gatedM4c { it.settingsSuite.removeEnvironment(environmentId) }
        override suspend fun updateWorktreeCleanup(environmentId: String, patch: WorktreeCleanupPatch) = gatedM4c { it.settingsSuite.updateWorktreeCleanup(environmentId, patch) }
        override suspend fun respondWorktreeCleanupPreview(environmentId: String, previewId: String, response: String) = gatedM4c { it.settingsSuite.respondWorktreeCleanupPreview(environmentId, previewId, response) }
        override suspend fun checkEnvironmentUpdate(environmentId: String) = gatedM4c { it.settingsSuite.checkEnvironmentUpdate(environmentId) }
        override suspend fun updateEnvironmentServer(environmentId: String, targetVersion: String) = gatedM4c { it.settingsSuite.updateEnvironmentServer(environmentId, targetVersion) }
        override suspend fun refreshEnvironmentProviders(environmentId: String) = gatedM4c { it.settingsSuite.refreshEnvironmentProviders(environmentId) }
        override suspend fun updateEnvironmentProvider(environmentId: String, driver: String, instanceId: String) = gatedM4c { it.settingsSuite.updateEnvironmentProvider(environmentId, driver, instanceId) }
        override suspend fun loadScheduledTaskEditorData(): M4CResult<ScheduledTaskEditorCatalog> = gatedM4c { it.settingsSuite.loadScheduledTaskEditorData() }
        override suspend fun loadScheduledTaskBranches(environmentId: String, projectId: String, query: String): M4CResult<List<ScheduledTaskBranchOption>> = gatedM4c { it.settingsSuite.loadScheduledTaskBranches(environmentId, projectId, query) }
        override suspend fun upsertScheduledTask(environmentId: String, input: ScheduledTaskUpsertRequest): M4CResult<ScheduledTaskRecord> = gatedM4c { it.settingsSuite.upsertScheduledTask(environmentId, input) }
        override suspend fun setScheduledTaskEnabled(environmentId: String, taskId: String, enabled: Boolean) = gatedM4c { it.settingsSuite.setScheduledTaskEnabled(environmentId, taskId, enabled) }
        override suspend fun runScheduledTaskNow(environmentId: String, taskId: String) = gatedM4c { it.settingsSuite.runScheduledTaskNow(environmentId, taskId) }
        override suspend fun deleteScheduledTask(environmentId: String, taskId: String) = gatedM4c { it.settingsSuite.deleteScheduledTask(environmentId, taskId) }
        override suspend fun updateScheduledTask(environmentId: String, id: String, patch: SettingsTaskPatch) = gatedM4c { it.settingsSuite.updateScheduledTask(environmentId, id, patch) }
        override suspend fun rotateScheduledTaskWebhookToken(environmentId: String, taskId: String) = gatedM4c { it.settingsSuite.rotateScheduledTaskWebhookToken(environmentId, taskId) }
        override suspend fun rotateScheduledTaskWebhookSecret(environmentId: String, taskId: String): M4CResult<ScheduledTaskWebhookSecretRotation> = gatedM4c { it.settingsSuite.rotateScheduledTaskWebhookSecret(environmentId, taskId) }
    }

    fun goatBotFull(botId: String?, rosterEnvironmentId: String?): GoatBotFullService = object : GoatBotFullService {
        private fun svc(client: GoatCoreClient) = client.goatBotFull(botId, rosterEnvironmentId)
        override suspend fun loadSnapshot(): M4CResult<GoatBotFullSnapshot> = gatedM4c { svc(it).loadSnapshot() }
        override suspend fun sendMessage(text: String) = gatedM4c { svc(it).sendMessage(text) }
        override suspend fun resetSession() = gatedM4c { svc(it).resetSession() }
        override suspend fun readApproval(requestId: String): M4CResult<GoatBotApprovalRequest?> = gatedM4c { svc(it).readApproval(requestId) }
        override suspend fun respondToApproval(requestId: String, optionId: String) = gatedM4c { svc(it).respondToApproval(requestId, optionId) }
        override suspend fun resolveProposal(proposalId: String, accept: Boolean) = gatedM4c { svc(it).resolveProposal(proposalId, accept) }
        override suspend fun answerQuestion(messageId: String, optionIndex: Int) = gatedM4c { svc(it).answerQuestion(messageId, optionIndex) }
        override suspend fun setRoutineEnabled(routineId: String, enabled: Boolean) = gatedM4c { svc(it).setRoutineEnabled(routineId, enabled) }
        override suspend fun runRoutineNow(routineId: String) = gatedM4c { svc(it).runRoutineNow(routineId) }
        override suspend fun saveCheckIn(context: BotRoutineContext, request: ScheduledTaskUpsertRequest) = gatedM4c { svc(it).saveCheckIn(context, request) }
        override suspend fun deleteRoutine(context: BotRoutineContext, routineId: String) = gatedM4c { svc(it).deleteRoutine(context, routineId) }
        override suspend fun openNewChat() = gatedM4c { svc(it).openNewChat() }
        override suspend fun reopenClosedChat() = gatedM4c { svc(it).reopenClosedChat() }
        override suspend fun uploadAttachments(attachments: List<GoatBotDraftAttachment>) = gatedM4c { svc(it).uploadAttachments(attachments) }
        override suspend fun sendMessageWithAttachments(text: String, attachments: List<GoatBotDraftAttachment>) = gatedM4c { svc(it).sendMessageWithAttachments(text, attachments) }
        override suspend fun resetBotMemory() = gatedM4c { svc(it).resetBotMemory() }
        override suspend fun stopActiveRun() = gatedM4c { svc(it).stopActiveRun() }
        override suspend fun createRoutine(prompt: String) = gatedM4c { svc(it).createRoutine(prompt) }
        override suspend fun selectModel(selection: ComposerSelection) = gatedM4c { svc(it).selectModel(selection) }
        override suspend fun searchBotTasks(query: String): M4CResult<GoatBotTaskSearchResult> = gatedM4c { svc(it).searchBotTasks(query) }
        override suspend fun stopFollowingThread(environmentId: String, threadId: String) = gatedM4c { svc(it).stopFollowingThread(environmentId, threadId) }
        override suspend fun hideSuggestion(suggestionId: GoatBotSuggestionId) = gatedM4c { svc(it).hideSuggestion(suggestionId) }
        override suspend fun loadTaskPeek(taskId: String): M4CResult<GoatBotTaskPeek?> = gatedM4c { svc(it).loadTaskPeek(taskId) }
        override suspend fun loadAvatarImage(url: String): ByteArray? = resolveClient()?.let { svc(it).loadAvatarImage(url) }
        override fun observeUpdates(): kotlinx.coroutines.flow.Flow<Unit> =
            combine(cutoverState, resolvedClientFlow) { state, client -> state to client }
                .flatMapLatest { (state, client) ->
                    if (isAllowed(state) && client != null) svc(client).observeUpdates() else flowOf()
                }
        override suspend fun refreshFromLocalState(): M4CResult<GoatBotFullSnapshot> =
            gatedM4c { svc(it).refreshFromLocalState() }
    }

    // LiveTerminalStreamClient
    override fun observeTerminalSession(sessionId: String): StateFlow<TerminalSessionItem?> =
        terminalSessionFlows.computeIfAbsent(sessionId) { id ->
            combine(cutoverState, resolvedClientFlow) { state, client -> state to client }
                .flatMapLatest { (state, client) ->
                    val stream = if (isAllowed(state)) client as? LiveTerminalStreamClient else null
                    stream?.observeTerminalSession(id) ?: flowOf(null)
                }
                .stateIn(scope, SharingStarted.WhileSubscribed(5_000L), null)
        }

    override suspend fun resizeTerminalSession(
        sessionId: String,
        cols: Int,
        rows: Int,
        threadId: String?,
    ): CoreValueResult<TerminalDimensions> {
        val client = resolveClient() as? LiveTerminalStreamClient
            ?: return CoreValueResult.Failure(gateMessage().ifBlank { "Terminals unavailable." }, isUnavailable = true)
        return client.resizeTerminalSession(sessionId, cols, rows, threadId)
    }

    // PushRegistrationClient
    override val pushRegistrationState: StateFlow<PushRegistrationState> =
        combine(cutoverState, resolvedClientFlow) { state, client ->
            if (isAllowed(state)) client as? PushRegistrationClient else null
        }.flatMapLatest { it?.pushRegistrationState ?: flowOf(PushRegistrationState()) }
            .stateIn(scope, SharingStarted.Eagerly, PushRegistrationState())

    override suspend fun registerFcmPushToken(token: String, environmentId: String?): CoreActionResult {
        val client = resolveClient() as? PushRegistrationClient
            ?: return CoreActionResult.Unavailable(gateMessage().ifBlank { "Push registration unavailable." })
        return client.registerFcmPushToken(token, environmentId)
    }

    override suspend fun unregisterFcmPushToken(environmentId: String?): CoreActionResult {
        val client = resolveClient() as? PushRegistrationClient
            ?: return CoreActionResult.Unavailable(gateMessage().ifBlank { "Push registration unavailable." })
        return client.unregisterFcmPushToken(environmentId)
    }

    // ClientPresenceClient
    override fun setActiveThreadPresence(environmentId: String, rawThreadId: String) {
        (currentClient() as? ClientPresenceClient)?.setActiveThreadPresence(environmentId, rawThreadId)
    }

    override fun clearActiveThreadPresence(environmentId: String?, rawThreadId: String?) {
        (currentClient() as? ClientPresenceClient)?.clearActiveThreadPresence(environmentId, rawThreadId)
    }

    // OAuthCallbackClient
    override suspend fun handleOAuthCallback(callbackUrl: String): CoreValueResult<CloudAccountSnapshot> {
        val client = resolveClient() as? OAuthCallbackClient
            ?: return CoreValueResult.Failure(gateMessage().ifBlank { "OAuth sign-in is unavailable." }, isUnavailable = true)
        return client.handleOAuthCallback(callbackUrl)
    }

    // LiveViewHostRpc
    override val liveViewDispatcher: kotlinx.coroutines.CoroutineDispatcher
        get() = (currentClient() as? LiveViewHostRpc)?.liveViewDispatcher ?: kotlinx.coroutines.Dispatchers.IO

    override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?): CoreValueResult<String> {
        val client = resolveClient() as? LiveViewHostRpc
            ?: return CoreValueResult.Failure(gateMessage().ifBlank { "Live view host is unavailable." }, isUnavailable = true)
        return client.performLiveViewRpc(environmentId, method, params, clientRequestId)
    }

    override fun subscribeLiveViewTopic(scopeId: String, environmentId: String?, topic: String, params: JSONObject?): Boolean =
        (currentClient() as? LiveViewHostRpc)?.subscribeLiveViewTopic(scopeId, environmentId, topic, params) == true

    override fun subscribeLiveViewTopicWithId(scopeId: String, environmentId: String?, topic: String, params: JSONObject?): String? =
        (currentClient() as? LiveViewHostRpc)?.subscribeLiveViewTopicWithId(scopeId, environmentId, topic, params)

    override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) {
        (currentClient() as? LiveViewHostRpc)?.unsubscribeLiveViewTopic(environmentId, subId)
    }

    private fun attachLiveViewListenerWhenResolved(
        attach: (LiveViewHostRpc) -> AutoCloseable,
    ): AutoCloseable {
        val existing = currentClient() as? LiveViewHostRpc
        if (existing != null) return attach(existing)
        var handle: AutoCloseable? = null
        var closed = false
        val lock = Any()
        val job = scope.launch {
            val rpc = resolvedClientFlow.first { it is LiveViewHostRpc } as LiveViewHostRpc
            synchronized(lock) {
                if (!closed) {
                    handle = attach(rpc)
                }
            }
        }
        return AutoCloseable {
            val toClose = synchronized(lock) {
                closed = true
                val h = handle
                handle = null
                h
            }
            job.cancel()
            toClose?.close()
        }
    }

    override fun registerPreviewFrameListener(subId: String, listener: (JSONObject) -> Unit): AutoCloseable =
        attachLiveViewListenerWhenResolved { it.registerPreviewFrameListener(subId, listener) }

    override fun registerLiveViewControlListener(threadId: String, listener: (JSONObject) -> Unit): AutoCloseable =
        attachLiveViewListenerWhenResolved { it.registerLiveViewControlListener(threadId, listener) }

    override fun registerBoardUpdateListener(listener: (JSONObject) -> Unit): AutoCloseable =
        attachLiveViewListenerWhenResolved { it.registerBoardUpdateListener(listener) }

    override fun registerBrowserTabOwnerListener(listener: (String, JSONObject) -> Unit): AutoCloseable =
        attachLiveViewListenerWhenResolved { it.registerBrowserTabOwnerListener(listener) }

    override fun registerComputerUseStateListener(listener: (String, JSONObject) -> Unit): AutoCloseable =
        attachLiveViewListenerWhenResolved { it.registerComputerUseStateListener(listener) }

    override suspend fun performDeviceHttpGet(environmentId: String?, path: String): CoreValueResult<String> {
        val client = resolveClient() as? LiveViewHostRpc
            ?: return CoreValueResult.Failure(gateMessage().ifBlank { "Device preview HTTP is unavailable." }, isUnavailable = true)
        return client.performDeviceHttpGet(environmentId, path)
    }

    override suspend fun performDeviceHttpPost(environmentId: String?, path: String, bodyJson: String): CoreValueResult<String> {
        val client = resolveClient() as? LiveViewHostRpc
            ?: return CoreValueResult.Failure(gateMessage().ifBlank { "Device preview HTTP is unavailable." }, isUnavailable = true)
        return client.performDeviceHttpPost(environmentId, path, bodyJson)
    }

    override suspend fun fetchDeviceHttpBytes(environmentId: String?, path: String): CoreValueResult<Pair<ByteArray, String>> {
        val client = resolveClient() as? LiveViewHostRpc
            ?: return CoreValueResult.Failure(gateMessage().ifBlank { "Device preview HTTP is unavailable." }, isUnavailable = true)
        return client.fetchDeviceHttpBytes(environmentId, path)
    }

    // GitHostCalls
    override suspend fun loadGitStatus(environmentId: String, threadId: String, refresh: Boolean) = gatedValue { it.loadGitStatus(environmentId, threadId, refresh) }
    override suspend fun listGitBranches(environmentId: String, threadId: String, cursor: Int?, limit: Int, refKind: GitRefKind, refresh: Boolean) = gatedValue { it.listGitBranches(environmentId, threadId, cursor, limit, refKind, refresh) }
    override suspend fun runGitStackedAction(environmentId: String, threadId: String, request: GitStackedActionRequest) = gatedValue { it.runGitStackedAction(environmentId, threadId, request) }
    override suspend fun pullGitBranch(environmentId: String, threadId: String) = gatedValue { it.pullGitBranch(environmentId, threadId) }
    override suspend fun switchGitBranch(environmentId: String, threadId: String, branchName: String) = gatedValue { it.switchGitBranch(environmentId, threadId, branchName) }
    override suspend fun createGitBranch(environmentId: String, threadId: String, branchName: String, switchRef: Boolean) = gatedValue { it.createGitBranch(environmentId, threadId, branchName, switchRef) }
    override suspend fun createGitWorktree(environmentId: String, threadId: String, baseBranch: String, newBranch: String) = gatedValue { it.createGitWorktree(environmentId, threadId, baseBranch, newBranch) }

    // NotesHostCalls
    override suspend fun loadNotesEnvironmentAccess(environmentId: String) = gatedValue { it.loadNotesEnvironmentAccess(environmentId) }
    override suspend fun loadNotesFeed(environmentId: String) = gatedValue { it.loadNotesFeed(environmentId) }
    override suspend fun readNote(environmentId: String, path: String) = gatedValue { it.readNote(environmentId, path) }
    override suspend fun writeNote(environmentId: String, input: NoteWriteRequest) = gatedValue { it.writeNote(environmentId, input) }
    override suspend fun deleteNote(environmentId: String, path: String, baseRevision: String) = gatedValue { it.deleteNote(environmentId, path, baseRevision) }
    override suspend fun loadNoteWorkTargets(environmentId: String) = gatedValue { it.loadNoteWorkTargets(environmentId) }
    override suspend fun loadNoteWorkTargetProjects(environmentId: String, host: String) = gatedValue { it.loadNoteWorkTargetProjects(environmentId, host) }
    override suspend fun startNoteWork(environmentId: String, input: NoteStartWorkRequest) = gatedValue { it.startNoteWork(environmentId, input) }
    override suspend fun mintNoteFileUrl(environmentId: String, path: String, disposition: String?) = gatedValue { it.mintNoteFileUrl(environmentId, path, disposition) }
    override suspend fun loadNoteOutbox() = gatedValue { it.loadNoteOutbox() }
    override suspend fun saveNoteOutboxRow(row: NoteOutboxRow) = gatedValue { it.saveNoteOutboxRow(row) }
    override suspend fun removeNoteOutboxRow(environmentId: String, path: String) = gatedValue { it.removeNoteOutboxRow(environmentId, path) }

    // MediaHostCalls
    override suspend fun fetchMediaLibrary(environmentId: String, query: MediaLibraryQuery) = gatedValue { it.fetchMediaLibrary(environmentId, query) }
    override suspend fun updateMediaItem(environmentId: String, itemId: String, args: MediaLibraryUpdateArgs) = gatedValue { it.updateMediaItem(environmentId, itemId, args) }
    override suspend fun deleteMediaItem(environmentId: String, itemId: String) = gatedValue { it.deleteMediaItem(environmentId, itemId) }
    override suspend fun uploadMediaInput(environmentId: String, bytes: ByteArray, mimeType: String) = gatedValue { it.uploadMediaInput(environmentId, bytes, mimeType) }
    override suspend fun fetchMediaCapabilities(environmentId: String) = gatedValue { it.fetchMediaCapabilities(environmentId) }
    override suspend fun setMediaProviderEnabled(environmentId: String, provider: String, enabled: Boolean) = gatedValue { it.setMediaProviderEnabled(environmentId, provider, enabled) }
    override suspend fun saveMediaProviderKey(environmentId: String, provider: String, apiKey: String) = gatedValue { it.saveMediaProviderKey(environmentId, provider, apiKey) }
    override suspend fun deleteMediaProviderKey(environmentId: String, provider: String) = gatedValue { it.deleteMediaProviderKey(environmentId, provider) }
    override suspend fun generateMediaImage(environmentId: String, args: MediaGenerateImageArgs) = gatedValue { it.generateMediaImage(environmentId, args) }
    override suspend fun editMediaImage(environmentId: String, args: MediaEditImageArgs) = gatedValue { it.editMediaImage(environmentId, args) }
    override suspend fun generateMediaVideo(environmentId: String, args: MediaGenerateVideoArgs) = gatedValue { it.generateMediaVideo(environmentId, args) }
    override suspend fun fetchMediaBytes(environmentId: String, urlPath: String) = gatedValue { it.fetchMediaBytes(environmentId, urlPath) }
    override suspend fun openMediaStream(environmentId: String, urlPath: String) = gatedValue { it.openMediaStream(environmentId, urlPath) }

    // PullRequestCoreCalls
    override suspend fun loadPullRequestEnvironments(): CoreValueResult<List<PullRequestEnvironment>> = gatedValue { it.loadPullRequestEnvironments() }
    override suspend fun listPullRequests(environmentId: String, input: PullRequestListInput): CoreValueResult<PullRequestListResult> = gatedValue { it.listPullRequests(environmentId, input) }
    override suspend fun loadPullRequestListStats(environmentId: String, refs: List<PullRequestRef>): CoreValueResult<List<PullRequestDiffStat>> = gatedValue { it.loadPullRequestListStats(environmentId, refs) }
    override suspend fun loadPullRequestFilterOptions(environmentId: String, input: PullRequestFilterOptionsInput): CoreValueResult<PullRequestFilterOptions> = gatedValue { it.loadPullRequestFilterOptions(environmentId, input) }
    override suspend fun loadPullRequestDetail(ref: PullRequestRef): CoreValueResult<PullRequestDetail> = gatedValue { it.loadPullRequestDetail(ref) }
    override suspend fun loadPullRequestActivity(ref: PullRequestRef): CoreValueResult<PullRequestActivity> = gatedValue { it.loadPullRequestActivity(ref) }
    override suspend fun loadPullRequestChecks(ref: PullRequestRef): CoreValueResult<List<PullRequestCheck>> = gatedValue { it.loadPullRequestChecks(ref) }
    override suspend fun loadPullRequestStack(ref: PullRequestRef): CoreValueResult<PullRequestStack?> = gatedValue { it.loadPullRequestStack(ref) }
    override suspend fun loadPullRequestReviewGuide(ref: PullRequestRef): CoreValueResult<PullRequestReviewGuideResult> = gatedValue { it.loadPullRequestReviewGuide(ref) }
    override suspend fun generatePullRequestReviewGuide(ref: PullRequestRef): CoreValueResult<PullRequestReviewGuideResult> = gatedValue { it.generatePullRequestReviewGuide(ref) }
    override suspend fun loadPullRequestThreadComments(ref: PullRequestRef, threadId: String, cursor: String): CoreValueResult<PullRequestThreadCommentsResult> = gatedValue { it.loadPullRequestThreadComments(ref, threadId, cursor) }
    override suspend fun loadPullRequestDiff(input: PullRequestDiffInput): CoreValueResult<PullRequestDiffResult> = gatedValue { it.loadPullRequestDiff(input) }
    override suspend fun loadPullRequestFilesViewed(ref: PullRequestRef): CoreValueResult<PullRequestFilesViewedResult> = gatedValue { it.loadPullRequestFilesViewed(ref) }
    override suspend fun setPullRequestFilesViewed(ref: PullRequestRef, files: List<PullRequestFileViewedChange>): CoreValueResult<Unit> = gatedValue { it.setPullRequestFilesViewed(ref, files) }
    override suspend fun loadPullRequestChangeBreakdown(ref: PullRequestRef): CoreValueResult<PullRequestChangeBreakdown?> = gatedValue { it.loadPullRequestChangeBreakdown(ref) }
    override suspend fun runPullRequestAction(input: PullRequestActionInput): CoreValueResult<Unit> = gatedValue { it.runPullRequestAction(input) }
    override suspend fun updatePullRequest(input: PullRequestUpdateInput): CoreValueResult<Unit> = gatedValue { it.updatePullRequest(input) }
    override suspend fun commentOnPullRequest(ref: PullRequestRef, body: String): CoreValueResult<Unit> = gatedValue { it.commentOnPullRequest(ref, body) }
    override suspend fun updatePullRequestComment(ref: PullRequestRef, commentId: String, kind: PullRequestEditableCommentKind, body: String): CoreValueResult<Unit> = gatedValue { it.updatePullRequestComment(ref, commentId, kind, body) }
    override suspend fun submitPullRequestReview(input: PullRequestSubmitReviewInput): CoreValueResult<Unit> = gatedValue { it.submitPullRequestReview(input) }
    override suspend fun replyToPullRequestThread(ref: PullRequestRef, threadId: String, body: String): CoreValueResult<Unit> = gatedValue { it.replyToPullRequestThread(ref, threadId, body) }
    override suspend fun setPullRequestThreadResolution(ref: PullRequestRef, threadId: String, resolved: Boolean): CoreValueResult<Unit> = gatedValue { it.setPullRequestThreadResolution(ref, threadId, resolved) }
    override suspend fun setPullRequestReaction(input: PullRequestReactionInput): CoreValueResult<Unit> = gatedValue { it.setPullRequestReaction(input) }
    override suspend fun invalidatePullRequests(environmentId: String, ref: PullRequestRef?): CoreValueResult<Unit> = gatedValue { it.invalidatePullRequests(environmentId, ref) }
    override suspend fun loadPullRequestReviewerCandidates(ref: PullRequestRef, query: String?): CoreValueResult<PullRequestReviewerCandidateList> = gatedValue { it.loadPullRequestReviewerCandidates(ref, query) }
    override suspend fun requestPullRequestReviewers(ref: PullRequestRef, reviewers: List<PullRequestReviewerCandidate>, requested: Boolean): CoreValueResult<Unit> = gatedValue { it.requestPullRequestReviewers(ref, reviewers, requested) }
    override suspend fun loadPullRequestLabelCandidates(ref: PullRequestRef): CoreValueResult<PullRequestLabelCandidateList> = gatedValue { it.loadPullRequestLabelCandidates(ref) }
    override suspend fun setPullRequestLabels(ref: PullRequestRef, labels: List<String>, applied: Boolean): CoreValueResult<Unit> = gatedValue { it.setPullRequestLabels(ref, labels, applied) }
    override suspend fun loadPullRequestLinkedThreads(ref: PullRequestRef): CoreValueResult<List<PullRequestLinkedThread>> = gatedValue { it.loadPullRequestLinkedThreads(ref) }
    override suspend fun loadThreadPullRequests(environmentId: String, threadId: String): CoreValueResult<List<ThreadPullRequestLink>> = gatedValue { it.loadThreadPullRequests(environmentId, threadId) }
    override suspend fun linkThreadPullRequest(environmentId: String, threadId: String, input: String): CoreValueResult<Unit> = gatedValue { it.linkThreadPullRequest(environmentId, threadId, input) }
    override suspend fun unlinkThreadPullRequest(environmentId: String, threadId: String, url: String): CoreValueResult<Unit> = gatedValue { it.unlinkThreadPullRequest(environmentId, threadId, url) }
    override suspend fun setThreadPullRequestWatch(environmentId: String, threadId: String, url: String, watching: Boolean): CoreValueResult<Unit> = gatedValue { it.setThreadPullRequestWatch(environmentId, threadId, url, watching) }

    // GoatRichContentHost
    override fun observeEnvironmentLink(environmentId: String): StateFlow<EnvironmentLinkPhase> =
        linkFlows.computeIfAbsent(environmentId) { envId ->
            combine(cutoverState, resolvedClientFlow) { state, client -> state to client }
                .flatMapLatest { (state, client) ->
                    if (isAllowed(state) && client != null) client.observeEnvironmentLink(envId)
                    else flowOf(EnvironmentLinkPhase.DISCONNECTED)
                }
                .stateIn(scope, SharingStarted.WhileSubscribed(5_000L), EnvironmentLinkPhase.DISCONNECTED)
        }

    override suspend fun openArtifactCache(environmentId: String) = gatedHost { it.openArtifactCache(environmentId) }
    override suspend fun listArtifacts(environmentId: String) = gatedHost { it.listArtifacts(environmentId) }
    override suspend fun getArtifact(environmentId: String, artifactId: String) = gatedHost { it.getArtifact(environmentId, artifactId) }
    override suspend fun readArtifactText(environmentId: String, artifactId: String, version: Int) = gatedHost { it.readArtifactText(environmentId, artifactId, version) }
    override suspend fun setArtifactPinned(environmentId: String, artifactId: String, version: Int, pinned: Boolean) = gatedHost { it.setArtifactPinned(environmentId, artifactId, version, pinned) }
    override suspend fun renameArtifact(environmentId: String, artifactId: String, title: String) = gatedHost { it.renameArtifact(environmentId, artifactId, title) }
    override suspend fun setArtifactStarred(environmentId: String, artifactId: String, starred: Boolean) = gatedHost { it.setArtifactStarred(environmentId, artifactId, starred) }
    override suspend fun deleteArtifact(environmentId: String, artifactId: String, expectedVersion: Int) = gatedHost { it.deleteArtifact(environmentId, artifactId, expectedVersion) }
    override suspend fun restoreArtifactVersion(environmentId: String, artifactId: String, version: Int, expectedVersion: Int) = gatedHost { it.restoreArtifactVersion(environmentId, artifactId, version, expectedVersion) }
    override suspend fun loadTurnArtifacts(environmentId: String, threadId: String) = gatedHost { it.loadTurnArtifacts(environmentId, threadId) }
    override suspend fun loadThreadImage(environmentId: String, threadId: String?, source: String) = gatedHost { it.loadThreadImage(environmentId, threadId, source) }
    override suspend fun loadThreadAttachment(environmentId: String, threadId: String?, attachmentId: String) = gatedHost { it.loadThreadAttachment(environmentId, threadId, attachmentId) }
    override suspend fun resolveMcpApp(environmentId: String, threadId: String, itemId: String, revision: String?) = gatedHost { it.resolveMcpApp(environmentId, threadId, itemId, revision) }
    override suspend fun openMcpAppSession(environmentId: String, threadId: String, conversationThreadId: String, itemId: String, bridge: McpAppBridge) = gatedHost { it.openMcpAppSession(environmentId, threadId, conversationThreadId, itemId, bridge) }
    override fun conversationThreadFor(environmentId: String, threadId: String, requested: String?) = currentClient()?.conversationThreadFor(environmentId, threadId, requested) ?: threadId
    override fun observeAwaitingUser(environmentId: String, threadId: String): StateFlow<Boolean> =
        awaitingFlows.computeIfAbsent("$environmentId::$threadId") {
            combine(cutoverState, resolvedClientFlow) { state, client -> state to client }
                .flatMapLatest { (state, client) ->
                    if (isAllowed(state) && client != null) client.observeAwaitingUser(environmentId, threadId)
                    else flowOf(false)
                }
                .stateIn(scope, SharingStarted.WhileSubscribed(5_000L), false)
        }
    override fun heldThreadRefs() = currentClient()?.heldThreadRefs().orEmpty()

    // Wave12GCloudCoreCalls
    override suspend fun refreshCloudAccount(): CoreValueResult<CloudAccountSnapshot> = gatedValue { it.refreshCloudAccount() }
    override suspend fun signInCloudAccount(): CoreValueResult<CloudAccountSnapshot> = gatedValue { it.signInCloudAccount() }
    override suspend fun cancelCloudSignIn(): CoreValueResult<CloudAccountSnapshot> = gatedValue { it.cancelCloudSignIn() }
    override suspend fun continueCloudSignIn(): CoreValueResult<CloudAccountSnapshot> = gatedValue { it.continueCloudSignIn() }
    override suspend fun signOutCloudAccount(): CoreActionResult = gatedAction { it.signOutCloudAccount() }
    override suspend fun requestCloudMachineApproval(nodeId: String): CoreValueResult<CloudAccountSnapshot> = gatedValue { it.requestCloudMachineApproval(nodeId) }
    override suspend fun loadLatestCloudRun(threadId: String): CoreValueResult<CloudRunCard?> = gatedValue { it.loadLatestCloudRun(threadId) }
    override suspend fun retryCloudRun(threadId: String): CoreActionResult = gatedAction { it.retryCloudRun(threadId) }
    override suspend fun loadManagedProjects(): CoreValueResult<List<ProjectGroup>> = gatedValue { it.loadManagedProjects() }
    override suspend fun loadManagedProjectThreads(groupId: String, members: Set<CheckoutKey>): CoreValueResult<ProjectThreadsSummary> = gatedValue { it.loadManagedProjectThreads(groupId, members) }
    override suspend fun deleteManagedProject(environmentId: String, projectId: String, force: Boolean): CoreActionResult = gatedAction { it.deleteManagedProject(environmentId, projectId, force) }
    override suspend fun updateManagedProject(environmentId: String, projectId: String, update: ProjectMetadataUpdate): CoreActionResult = gatedAction { it.updateManagedProject(environmentId, projectId, update) }
    override suspend fun setManagedProjectActionsEnabled(environmentId: String, projectId: String, enabled: Boolean): CoreActionResult = gatedAction { it.setManagedProjectActionsEnabled(environmentId, projectId, enabled) }
    override suspend fun inspectMeshJoinQr(payload: ApproveQrPayload.MeshJoin): CoreValueResult<MeshInspect> = gatedValue { it.inspectMeshJoinQr(payload) }
    override suspend fun inspectTempWebQr(payload: ApproveQrPayload.TempWeb): CoreValueResult<WebInspect> = gatedValue { it.inspectTempWebQr(payload) }
    override suspend fun resolvePhoneApprovalContext(nodeId: String): CoreValueResult<PhoneApprovalContext> = gatedValue { it.resolvePhoneApprovalContext(nodeId) }
    override suspend fun approveMeshJoinQr(nodeId: String, body: MeshApprovalRequest): CoreActionResult = gatedAction { it.approveMeshJoinQr(nodeId, body) }
    override suspend fun approveTempWebQr(body: TempWebApprovalRequest): CoreActionResult = gatedAction { it.approveTempWebQr(body) }
    override suspend fun requestApprovalKeyBinding(nodeId: String, body: BindApprovalKeyRequest): CoreValueResult<ApprovalKeyBindResult> = gatedValue { it.requestApprovalKeyBinding(nodeId, body) }
    override suspend fun loadPendingIncomingShares(ingestNative: Boolean): CoreValueResult<List<IncomingShareDraft>> = gatedValue { it.loadPendingIncomingShares(ingestNative) }
    override suspend fun consumeIncomingShare(id: String): CoreActionResult = gatedAction { it.consumeIncomingShare(id) }

    // ComposerAttachHostCalls
    override suspend fun getComposerFileAttachmentCapability(environmentId: String) = gatedValue { it.getComposerFileAttachmentCapability(environmentId) }
    override suspend fun getQuestionAttachmentsCapability(environmentId: String) = gatedValue { it.getQuestionAttachmentsCapability(environmentId) }
    override suspend fun getThreadPersistenceState(threadId: String) = gatedValue { it.getThreadPersistenceState(threadId) }
    override suspend fun setThreadPersistenceEnabled(threadId: String, enabled: Boolean) = gatedValue { it.setThreadPersistenceEnabled(threadId, enabled) }

    // InboxQueueClient
    override val inboxQueue: StateFlow<InboxQueueSnapshot> = combine(cutoverState, resolvedClientFlow) { state, client ->
        if (isAllowed(state)) client as? InboxQueueClient else null
    }.flatMapLatest { it?.inboxQueue ?: flowOf(InboxQueueSnapshot()) }
        .stateIn(scope, SharingStarted.Eagerly, InboxQueueSnapshot())

    private suspend inline fun gatedInbox(block: (InboxQueueClient) -> CoreActionResult): CoreActionResult {
        val client = resolveClient() as? InboxQueueClient ?: return CoreActionResult.Unavailable(gateMessage().ifBlank { "Inbox unavailable." })
        return block(client)
    }

    override suspend fun respondInboxApproval(ref: InboxRequestRef, decision: String) = gatedInbox { it.respondInboxApproval(ref, decision) }
    override suspend fun answerInboxQuestions(ref: InboxRequestRef, answers: Map<String, InboxQuestionAnswer>) = gatedInbox { it.answerInboxQuestions(ref, answers) }
    override suspend fun answerInboxDecision(ref: InboxRequestRef, optionId: String) = gatedInbox { it.answerInboxDecision(ref, optionId) }
    override suspend fun respondInboxHandoff(ref: InboxRequestRef, action: InboxHandoffAction) = gatedInbox { it.respondInboxHandoff(ref, action) }
    override suspend fun openInboxSecret(ref: InboxRequestRef) = gatedInbox { it.openInboxSecret(ref) }
    override suspend fun answerInboxSecret(ref: InboxRequestRef, answer: InboxSecretReply) = gatedInbox { it.answerInboxSecret(ref, answer) }

    // ThreadsListActionsClient
    override val supportedActionCalls: Set<ThreadListActionCall>
        get() = (currentClient() as? ThreadsListActionsClient)?.supportedActionCalls ?: emptySet()

    private suspend inline fun gatedThreadAction(block: (ThreadsListActionsClient) -> CoreActionResult): CoreActionResult {
        val client = resolveClient() as? ThreadsListActionsClient
            ?: return CoreActionResult.Unavailable(gateMessage().ifBlank { "Thread actions unavailable." })
        return block(client)
    }

    override suspend fun settleThread(threadId: String) = gatedThreadAction { it.settleThread(threadId) }
    override suspend fun unsettleThread(threadId: String) = gatedThreadAction { it.unsettleThread(threadId) }
    override suspend fun snoozeThread(threadId: String, snoozedUntilEpochMs: Long, wakeLabel: String?) = gatedThreadAction { it.snoozeThread(threadId, snoozedUntilEpochMs, wakeLabel) }
    override suspend fun unsnoozeThread(threadId: String) = gatedThreadAction { it.unsnoozeThread(threadId) }
    override suspend fun stopThread(threadId: String) = gatedThreadAction { it.stopThread(threadId) }
    override suspend fun markThreadRead(threadId: String, visitedAtEpochMs: Long) = gatedThreadAction { it.markThreadRead(threadId, visitedAtEpochMs) }
    override suspend fun markThreadUnread(threadId: String) = gatedThreadAction { it.markThreadUnread(threadId) }
    override suspend fun renameThread(threadId: String, title: String) = gatedThreadAction { it.renameThread(threadId, title) }
    override suspend fun deleteThread(threadId: String) = gatedThreadAction { it.deleteThread(threadId) }
    override suspend fun archiveThread(threadId: String) = gatedThreadAction { it.archiveThread(threadId) }
    override suspend fun pinThread(threadId: String, restoreOrderKey: String?) = gatedThreadAction { it.pinThread(threadId, restoreOrderKey) }
    override suspend fun unpinThread(threadId: String) = gatedThreadAction { it.unpinThread(threadId) }
    override suspend fun moveThread(threadId: String, direction: ThreadMoveDirection) = gatedThreadAction { it.moveThread(threadId, direction) }
    override suspend fun setThreadAutoSettle(threadId: String, enabled: Boolean) = gatedThreadAction { it.setThreadAutoSettle(threadId, enabled) }
    override suspend fun turnThreadIntoProject(threadId: String) = gatedThreadAction { it.turnThreadIntoProject(threadId) }
    override suspend fun regenerateThreadTitle(threadId: String) = gatedThreadAction { it.regenerateThreadTitle(threadId) }
    override suspend fun forkThread(threadId: String, newWorktree: Boolean): Pair<CoreActionResult, String?> {
        val client = resolveClient() as? ThreadsListActionsClient
            ?: return CoreActionResult.Unavailable(gateMessage().ifBlank { "Thread actions unavailable." }) to null
        return client.forkThread(threadId, newWorktree)
    }
    override suspend fun discardPendingDraft(draftKey: String) = gatedThreadAction { it.discardPendingDraft(draftKey) }
    override suspend fun readSoftDeleteReceipts(environmentId: String): Boolean? =
        (resolveClient() as? ThreadsListActionsClient)?.readSoftDeleteReceipts(environmentId)

    // ThreadsTerminalClient
    override val threadsTerminals: StateFlow<List<ThreadsTerminalSummary>> = combine(cutoverState, resolvedClientFlow) { state, client ->
        if (isAllowed(state)) (client as? ThreadsTerminalClient)?.threadsTerminals else null
    }.flatMapLatest { it ?: flowOf(emptyList()) }
        .stateIn(scope, SharingStarted.Eagerly, emptyList())

    override suspend fun loadThreadsTerminals(): CoreValueResult<List<ThreadsTerminalSummary>> {
        val client = resolveClient() as? ThreadsTerminalClient
            ?: return CoreValueResult.Failure(gateMessage().ifBlank { "Terminals unavailable." }, isUnavailable = true)
        return client.loadThreadsTerminals()
    }

    // ThreadsListClient
    override val threadsListMetadata: StateFlow<Map<String, ThreadListItemMetadata>> =
        combine(cutoverState, resolvedClientFlow) { state, client ->
            if (isAllowed(state)) client as? ThreadsListClient else null
        }.flatMapLatest { it?.threadsListMetadata ?: flowOf(emptyMap()) }
            .stateIn(scope, SharingStarted.Eagerly, emptyMap())

    override val pendingThreadDrafts: StateFlow<List<PendingThreadDraft>> =
        combine(cutoverState, resolvedClientFlow) { state, client ->
            if (isAllowed(state)) client as? ThreadsListClient else null
        }.flatMapLatest { it?.pendingThreadDrafts ?: flowOf(emptyList()) }
            .stateIn(scope, SharingStarted.Eagerly, emptyList())

    override suspend fun loadThreadsIndexPage(request: ThreadsIndexPageRequest): CoreValueResult<ThreadsIndexPageResult> {
        val client = resolveClient() as? ThreadsListClient
            ?: return CoreValueResult.Failure(gateMessage().ifBlank { "Threads list unavailable." }, isUnavailable = true)
        return client.loadThreadsIndexPage(request)
    }

    override suspend fun markThreadsRead(threadIds: List<String>, visitedAtEpochMs: Long): CoreActionResult {
        val client = resolveClient() as? ThreadsListClient
            ?: return CoreActionResult.Unavailable(gateMessage().ifBlank { "Threads list unavailable." })
        return client.markThreadsRead(threadIds, visitedAtEpochMs)
    }

    override suspend fun acknowledgeThreadWoke(threadId: String, visitedAtEpochMs: Long): CoreActionResult {
        val client = resolveClient() as? ThreadsListClient
            ?: return CoreActionResult.Unavailable(gateMessage().ifBlank { "Threads list unavailable." })
        return client.acknowledgeThreadWoke(threadId, visitedAtEpochMs)
    }

    override suspend fun loadShellSummaryCounts(): CoreValueResult<Map<String, ThreadsShellMachineCounts>> {
        val client = resolveClient() as? ThreadsListClient
            ?: return CoreValueResult.Failure(gateMessage().ifBlank { "Threads list unavailable." }, isUnavailable = true)
        return client.loadShellSummaryCounts()
    }

    // FleetHubClient
    override val fleetHubId: StateFlow<String?> =
        combine(cutoverState, resolvedClientFlow) { state, client ->
            if (isAllowed(state)) client as? FleetHubClient else null
        }.flatMapLatest { it?.fleetHubId ?: flowOf(null) }
            .stateIn(scope, SharingStarted.Eagerly, null)

    override suspend fun setFleetHub(id: String): CoreActionResult {
        val client = resolveClient() as? FleetHubClient
            ?: return CoreActionResult.Unavailable(gateMessage().ifBlank { "Fleet hub unavailable." })
        return client.setFleetHub(id)
    }

    // GoatLibraryClient
    override val libraryProjects: StateFlow<List<LibraryProject>> =
        combine(cutoverState, resolvedClientFlow) { state, client ->
            if (isAllowed(state)) client as? GoatLibraryClient else null
        }.flatMapLatest { it?.libraryProjects ?: flowOf(emptyList()) }
            .stateIn(scope, SharingStarted.Eagerly, emptyList())

    override val libraryPhoneCapabilities: StateFlow<Map<String, LibraryPhoneCapabilities>> =
        combine(cutoverState, resolvedClientFlow) { state, client ->
            if (isAllowed(state)) client as? GoatLibraryClient else null
        }.flatMapLatest { it?.libraryPhoneCapabilities ?: flowOf(emptyMap()) }
            .stateIn(scope, SharingStarted.Eagerly, emptyMap())

    // GoatRemoteMachinesSource
    override val remoteMachines: StateFlow<Map<String, String>> =
        combine(cutoverState, resolvedClientFlow) { state, client ->
            if (isAllowed(state)) client as? GoatRemoteMachinesSource else null
        }.flatMapLatest { it?.remoteMachines ?: flowOf(emptyMap()) }
            .stateIn(scope, SharingStarted.Eagerly, emptyMap())

    // GoatMemoryClient
    override suspend fun memoryStatus(environmentId: String): MemoryStatus? =
        (resolveClient() as? GoatMemoryClient)?.memoryStatus(environmentId)

    override suspend fun memoryListFiles(environmentId: String): List<MemoryFile> {
        val client = resolveClient() as? GoatMemoryClient
            ?: throw MemoryClientException(gateMessage().ifBlank { "Host memory unavailable." }, code = "not_available")
        return client.memoryListFiles(environmentId)
    }

    override suspend fun memoryReadFile(environmentId: String, path: String): MemoryDocument {
        val client = resolveClient() as? GoatMemoryClient
            ?: throw MemoryClientException(gateMessage().ifBlank { "Host memory unavailable." }, code = "not_available")
        return client.memoryReadFile(environmentId, path)
    }

    override suspend fun listBotNotes(environmentId: String): BotNotes {
        val client = resolveClient() as? GoatMemoryClient
            ?: throw BotNotesException("ChannelGatewayError", gateMessage().ifBlank { "Bot notes unavailable." })
        return client.listBotNotes(environmentId)
    }

    // GoatBotLibraryClient
    override suspend fun listBotLibraryFiles(environmentId: String): BotLibraryListing {
        val client = resolveClient() as? GoatBotLibraryClient
            ?: throw IllegalStateException(gateMessage().ifBlank { "Bot library unavailable." })
        return client.listBotLibraryFiles(environmentId)
    }

    override suspend fun readBotLibraryFile(environmentId: String, relativePath: String): BotLibraryContent {
        val client = resolveClient() as? GoatBotLibraryClient
            ?: throw IllegalStateException(gateMessage().ifBlank { "Bot library unavailable." })
        return client.readBotLibraryFile(environmentId, relativePath)
    }

    // ThreadExtendedActionsClient
    override suspend fun clearThreadSession(threadId: String): CoreActionResult {
        val client = resolveClient() as? ThreadExtendedActionsClient
            ?: return CoreActionResult.Unavailable(gateMessage().ifBlank { "Session clear unavailable." })
        return client.clearThreadSession(threadId)
    }

    override suspend fun createSideChat(threadId: String, prompt: String?): Pair<CoreActionResult, String?> {
        val client = resolveClient() as? ThreadExtendedActionsClient
            ?: return CoreActionResult.Unavailable(gateMessage().ifBlank { "Side chat unavailable." }) to null
        return client.createSideChat(threadId, prompt)
    }

    override suspend fun rewindThreadBranch(
        threadId: String,
        targetRunId: String,
        newText: String?,
    ): CoreActionResult {
        val client = resolveClient() as? ThreadExtendedActionsClient
            ?: return CoreActionResult.Unavailable(gateMessage().ifBlank { "Branch rewind unavailable." })
        return client.rewindThreadBranch(threadId, targetRunId, newText)
    }

    override suspend fun switchThreadBranch(threadId: String, targetRunId: String): CoreActionResult {
        val client = resolveClient() as? ThreadExtendedActionsClient
            ?: return CoreActionResult.Unavailable(gateMessage().ifBlank { "Branch switch unavailable." })
        return client.switchThreadBranch(threadId, targetRunId)
    }

    override suspend fun preCompactForkThread(threadId: String): Pair<CoreActionResult, String?> {
        val client = resolveClient() as? ThreadExtendedActionsClient
            ?: return CoreActionResult.Unavailable(gateMessage().ifBlank { "Pre-compact fork unavailable." }) to null
        return client.preCompactForkThread(threadId)
    }

    override suspend fun sendChatApproval(
        threadId: String,
        text: String,
        binding: ChatApprovalBinding,
    ): CoreActionResult {
        val client = resolveClient() as? ThreadExtendedActionsClient
            ?: return CoreActionResult.Unavailable(gateMessage().ifBlank { "Chat approval unavailable." })
        return client.sendChatApproval(threadId, text, binding)
    }

    override suspend fun stopStalledWork(
        workerThreadId: String,
        runId: String,
        lastActivityAt: String,
    ): CoreActionResult {
        val client = resolveClient() as? ThreadExtendedActionsClient
            ?: return CoreActionResult.Unavailable(gateMessage().ifBlank { "Stall stop unavailable." })
        return client.stopStalledWork(workerThreadId, runId, lastActivityAt)
    }

    override suspend fun waitOnStalledWork(
        workerThreadId: String,
        runId: String,
        lastActivityAt: String,
    ): CoreActionResult {
        val client = resolveClient() as? ThreadExtendedActionsClient
            ?: return CoreActionResult.Unavailable(gateMessage().ifBlank { "Stall wait unavailable." })
        return client.waitOnStalledWork(workerThreadId, runId, lastActivityAt)
    }

    override suspend fun editQueuedInput(threadId: String, inputId: String, text: String): CoreActionResult {
        val client = resolveClient() as? ThreadExtendedActionsClient
            ?: return CoreActionResult.Unavailable(gateMessage().ifBlank { "Queue edit unavailable." })
        return client.editQueuedInput(threadId, inputId, text)
    }

    override suspend fun reorderQueuedInputs(threadId: String, inputIds: List<String>): CoreActionResult {
        val client = resolveClient() as? ThreadExtendedActionsClient
            ?: return CoreActionResult.Unavailable(gateMessage().ifBlank { "Queue reorder unavailable." })
        return client.reorderQueuedInputs(threadId, inputIds)
    }

    override suspend fun promoteQueuedToSteer(threadId: String, inputId: String): CoreActionResult {
        val client = resolveClient() as? ThreadExtendedActionsClient
            ?: return CoreActionResult.Unavailable(gateMessage().ifBlank { "Promote to steer unavailable." })
        return client.promoteQueuedToSteer(threadId, inputId)
    }
}
