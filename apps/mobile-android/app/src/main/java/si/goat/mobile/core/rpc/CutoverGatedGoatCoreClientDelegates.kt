package si.goat.mobile.core.rpc

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.flow.Flow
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
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.features.artifacts.ArtifactParityHost
import si.goat.mobile.features.artifacts.ArtifactSavedToWorkspace
import si.goat.mobile.features.devtools.TerminalSnapshot
import si.goat.mobile.features.library.projects.ApproveQrPayload
import si.goat.mobile.features.library.projects.BindApprovalKeyRequest
import si.goat.mobile.features.library.projects.CheckoutKey
import si.goat.mobile.features.library.projects.MeshApprovalRequest
import si.goat.mobile.features.library.projects.TempWebApprovalRequest
import si.goat.mobile.features.bots.chat.BotRoutineContext
import si.goat.mobile.features.bots.chat.GoatBotDraftAttachment
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotProactiveSourceKind
import si.goat.mobile.features.bots.chat.GoatBotSendContext
import si.goat.mobile.features.bots.chat.GoatBotSuggestionId
import si.goat.mobile.features.prs.data.PullRequestActionInput
import si.goat.mobile.features.prs.data.PullRequestCoreCalls
import si.goat.mobile.features.prs.data.PullRequestDiffFileContentsInput
import si.goat.mobile.features.prs.data.PullRequestDiffInput
import si.goat.mobile.features.prs.data.PullRequestEditableCommentKind
import si.goat.mobile.features.prs.data.PullRequestFileViewedChange
import si.goat.mobile.features.prs.data.PullRequestFilterOptionsInput
import si.goat.mobile.features.prs.data.PullRequestListInput
import si.goat.mobile.features.prs.data.PullRequestReactionInput
import si.goat.mobile.features.prs.data.PullRequestRef
import si.goat.mobile.features.prs.data.PullRequestReviewerCandidate
import si.goat.mobile.features.prs.data.PullRequestSubmitReviewInput
import si.goat.mobile.features.prs.data.PullRequestUpdateInput
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskUpsertRequest
import si.goat.mobile.features.settings.notifications.SettingsAgentAlertScope
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.SettingsBeta16Service
import si.goat.mobile.features.settings.SettingsBeta17Service
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.scheduledtasks.SettingsTaskPatch
import si.goat.mobile.features.settings.machines.WorktreeCleanupPatch
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.core.media.ArtifactWrite
import si.goat.mobile.features.bots.BotCreationAvailability
import si.goat.mobile.features.bots.BotCreationCapabilities
import si.goat.mobile.features.bots.BotCreationProfile
import si.goat.mobile.features.bots.BotCreationResult
import si.goat.mobile.features.library.BotNotesException
import si.goat.mobile.features.bots.BotRosterSnapshot
import si.goat.mobile.features.threads.ChatApprovalBinding
import si.goat.mobile.core.push.ClientPresenceClient
import si.goat.mobile.features.threads.ComposerAttachHostCalls
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.core.media.EnvironmentLinkPhase
import si.goat.mobile.core.transport.FleetHubClient
import si.goat.mobile.features.git.GitHostCalls
import si.goat.mobile.features.git.GitPreparePullRequestThreadMode
import si.goat.mobile.features.git.GitRefKind
import si.goat.mobile.features.git.GitStackedActionRequest
import si.goat.mobile.features.threads.GoalControlAction
import si.goat.mobile.features.bots.GoatBotLibraryClient
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.library.GoatLibraryClient
import si.goat.mobile.features.library.GoatMemoryClient
import si.goat.mobile.features.library.GoatRemoteMachinesSource
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallError
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.features.inbox.InboxHandoffAction
import si.goat.mobile.features.inbox.InboxQuestionAnswer
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.inbox.InboxQueueSnapshot
import si.goat.mobile.features.inbox.InboxRequestRef
import si.goat.mobile.features.inbox.InboxSecretReply
import si.goat.mobile.features.library.LibraryPhoneCapabilities
import si.goat.mobile.features.library.LibraryProject
import si.goat.mobile.features.devtools.LiveTerminalStreamClient
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.threads.MachineInterestLevel
import si.goat.mobile.core.media.McpAppBridge
import si.goat.mobile.core.media.MediaEditImageArgs
import si.goat.mobile.core.media.MediaGenerateImageArgs
import si.goat.mobile.core.media.MediaGenerateVideoArgs
import si.goat.mobile.core.media.MediaHostCalls
import si.goat.mobile.core.media.MediaLibraryQuery
import si.goat.mobile.core.media.MediaLibraryUpdateArgs
import si.goat.mobile.features.library.MemoryClientException
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.features.notes.NoteDocumentItem
import si.goat.mobile.features.notes.NoteOutboxRow
import si.goat.mobile.features.notes.NoteRevocationReason
import si.goat.mobile.features.notes.NoteStartWorkRequest
import si.goat.mobile.features.notes.NoteStatus
import si.goat.mobile.features.notes.NoteWriteRequest
import si.goat.mobile.features.notes.NotesHostCalls
import si.goat.mobile.features.threads.NullableGuard
import si.goat.mobile.core.auth.OAuthCallbackClient
import si.goat.mobile.features.threads.PendingThreadDraft
import si.goat.mobile.features.threads.PersistenceControlAction
import si.goat.mobile.core.auth.ProjectMetadataUpdate
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.core.push.PushRegistrationClient
import si.goat.mobile.core.push.PushRegistrationState
import si.goat.mobile.features.threads.StopAgentTargetSpec
import si.goat.mobile.features.devtools.TerminalDimensions
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.threads.ThreadControlOperationsClient
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadListActionCall
import si.goat.mobile.features.threads.ThreadListItemMetadata
import si.goat.mobile.features.threads.ThreadMoveDirection
import si.goat.mobile.features.threads.ThreadRequestCalls
import si.goat.mobile.features.threads.ThreadSideChats
import si.goat.mobile.features.threads.ThreadWorkspaceStrategy
import si.goat.mobile.features.threads.ThreadsIndexPageRequest
import si.goat.mobile.features.threads.ThreadsIndexPageResult
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.ThreadsShellMachineCounts
import si.goat.mobile.features.threads.ThreadsTerminalClient
import si.goat.mobile.features.threads.ThreadsTerminalSummary
import si.goat.mobile.core.auth.Wave12GCloudCoreCalls
import si.goat.mobile.features.bots.chat.GoatBotLibraryFile
import si.goat.mobile.features.bots.chat.GoatBotLink
import si.goat.mobile.features.threads.UserInputQuestion
import si.goat.mobile.features.threads.WorkspaceRestoreMode
import si.goat.mobile.features.threads.resolveThreadControlOperationsClient

/**
 * Pure compile-time fail-closed forwarding delegate for [CutoverGatedGoatCoreClient].
 *
 * Uses zero dynamic proxies so AGP 8+ R8 full-mode optimization preserves every interface,
 * `Continuation` parameter, and sealed return type without custom ProGuard `-keep` rules.
 */
@OptIn(ExperimentalCoroutinesApi::class)
internal class CutoverGatedGoatCoreClientDelegates(
    private val scope: CoroutineScope,
    private val cutoverState: StateFlow<CutoverMigrationState>,
    private val resolvedClientFlow: MutableStateFlow<GoatCoreClient?>,
    private val resolveClient: suspend () -> GoatCoreClient?,
    private val gateMessage: () -> String,
) : GitHostCalls,
    NotesHostCalls,
    MediaHostCalls,
    PullRequestCoreCalls,
    GoatRichContentHost,
    ArtifactParityHost,
    Wave12GCloudCoreCalls,
    ComposerAttachHostCalls,
    ThreadRequestCalls,
    GoatBotRosterClient,
    InboxQueueClient,
    ThreadsListActionsClient,
    ThreadExtendedActionsClient,
    ThreadControlOperationsClient,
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
    LiveViewHostRpc {

    private fun isAllowed(state: CutoverMigrationState = cutoverState.value): Boolean =
        state is CutoverMigrationState.NoLegacyData || state is CutoverMigrationState.Completed

    private fun currentClient(): GoatCoreClient? = if (isAllowed()) resolvedClientFlow.value else null
    private fun reason(fallback: String = ""): String = gateMessage().ifBlank { fallback }

    private inline fun <reified C : Any> currentAs(): C? = currentClient() as? C
    private suspend inline fun <reified C : Any> resolveAs(): C? = resolveClient() as? C

    internal fun <T> gatedFlow(
        initialValue: T,
        started: SharingStarted = SharingStarted.Eagerly,
        fallbackFlow: (CutoverMigrationState) -> Flow<T> = { flowOf(initialValue) },
        liveFlow: (GoatCoreClient) -> Flow<T>?,
    ): StateFlow<T> = combine(cutoverState, resolvedClientFlow) { state, client -> state to client }
        .flatMapLatest { (state, client) ->
            (if (isAllowed(state) && client != null) liveFlow(client) else null) ?: fallbackFlow(state)
        }
        .stateIn(scope, started, initialValue)

    private fun <T> gatedLazyStateFlow(
        initialValue: T,
        liveFlow: (GoatCoreClient) -> StateFlow<T>?,
    ): StateFlow<T> = combine(cutoverState, resolvedClientFlow) { state, client -> state to client }
        .flatMapLatest { (state, client) ->
            (if (isAllowed(state) && client != null) liveFlow(client) else null) ?: flowOf(initialValue)
        }
        .stateInWhileSubscribedOnDemand(scope, initialValue) {
            currentClient()?.let(liveFlow)?.value ?: initialValue
        }

    @OptIn(kotlinx.coroutines.ExperimentalForInheritanceCoroutinesApi::class)
    private fun <T> gatedPassthroughStateFlow(
        initialValue: T,
        liveFlow: (GoatCoreClient) -> StateFlow<T>?,
    ): StateFlow<T> {
        val upstream = combine(cutoverState, resolvedClientFlow) { state, client -> state to client }
            .flatMapLatest { (state, client) ->
                (if (isAllowed(state) && client != null) liveFlow(client) else null) ?: flowOf(initialValue)
            }
        return object : StateFlow<T> {
            override val value: T get() = currentClient()?.let(liveFlow)?.value ?: initialValue
            override val replayCache: List<T> get() = listOf(value)
            override suspend fun collect(collector: kotlinx.coroutines.flow.FlowCollector<T>): Nothing {
                upstream.collect(collector)
                kotlinx.coroutines.awaitCancellation()
            }
        }
    }

    private suspend inline fun <T> gatedValue(block: (GoatCoreClient) -> CoreValueResult<T>): CoreValueResult<T> =
        resolveClient()?.let(block) ?: CoreValueResult.Failure(gateMessage(), isUnavailable = true)

    private suspend inline fun gatedAction(block: (GoatCoreClient) -> CoreActionResult): CoreActionResult =
        resolveClient()?.let(block) ?: CoreActionResult.Unavailable(gateMessage())

    private suspend inline fun <T> gatedHost(block: (GoatCoreClient) -> HostCallResult<T>): HostCallResult<T> =
        resolveClient()?.let(block) ?: HostCallResult.Failure(HostCallError(HostCallError.NOT_CONNECTED, gateMessage()))

    private suspend inline fun <T> gatedM4c(block: (GoatCoreClient) -> M4CResult<T>): M4CResult<T> =
        resolveClient()?.let(block) ?: M4CResult.Failure(M4CServiceError.Offline(reason("Cutover pending.")))

    private suspend inline fun <T> gatedBeta16(name: String, block: (SettingsBeta16Service) -> M4CResult<T>): M4CResult<T> =
        gatedM4c { (it.settingsSuite as? SettingsBeta16Service)?.let(block) ?: M4CResult.Failure(M4CServiceError.CoreBindingNotAttached(name)) }

    private suspend inline fun <T> gatedBeta17(name: String, block: (SettingsBeta17Service) -> M4CResult<T>): M4CResult<T> =
        gatedM4c { (it.settingsSuite as? SettingsBeta17Service)?.let(block) ?: M4CResult.Failure(M4CServiceError.CoreBindingNotAttached(name)) }

    private suspend inline fun <reified C : Any> optAction(fallback: String, block: (C) -> CoreActionResult): CoreActionResult =
        resolveAs<C>()?.let(block) ?: CoreActionResult.Unavailable(reason(fallback))

    private suspend inline fun <reified C : Any, T> optValue(fallback: String, block: (C) -> CoreValueResult<T>): CoreValueResult<T> =
        resolveAs<C>()?.let(block) ?: CoreValueResult.Failure(reason(fallback), isUnavailable = true)

    private suspend inline fun <reified C : Any> optPair(fallback: String, block: (C) -> Pair<CoreActionResult, String?>): Pair<CoreActionResult, String?> =
        resolveAs<C>()?.let(block) ?: (CoreActionResult.Unavailable(reason(fallback)) to null)

    private val linkFlows = ConcurrentHashMap<String, StateFlow<EnvironmentLinkPhase>>()
    private val awaitingFlows = ConcurrentHashMap<String, StateFlow<Boolean>>()
    private val terminalSessionFlows = ConcurrentHashMap<String, StateFlow<TerminalSessionItem?>>()

    val newTaskCatalog: StateFlow<NewTaskCatalog> = gatedLazyStateFlow(NewTaskCatalog.NotAttached) { it.newTaskCatalog }

    val settingsSuite: SettingsSuiteService = object : SettingsSuiteService, SettingsBeta16Service, SettingsBeta17Service {
        override suspend fun loadSnapshot() = gatedM4c { it.settingsSuite.loadSnapshot() }
        override suspend fun apply(mutation: SettingsMutation) = gatedM4c { it.settingsSuite.apply(mutation) }
        override suspend fun deleteAccount(email: String, phrase: String) = gatedM4c { it.settingsSuite.deleteAccount(email, phrase) }
        override suspend fun revokeWebSession(sessionId: String) = gatedM4c { it.settingsSuite.revokeWebSession(sessionId) }
        override suspend fun revokeAllWebSessions() = gatedM4c { it.settingsSuite.revokeAllWebSessions() }
        override suspend fun revokeConnectorGrant(environmentId: String?, grantKey: String) =
            gatedM4c { it.settingsSuite.revokeConnectorGrant(environmentId, grantKey) }
        override suspend fun setChecklistDismissed(dismissed: Boolean) = gatedM4c { it.settingsSuite.setChecklistDismissed(dismissed) }
        override suspend fun resetChecklistProgress() = gatedM4c { it.settingsSuite.resetChecklistProgress() }
        override suspend fun reconnectMachine(machineId: String) = gatedM4c { it.settingsSuite.reconnectMachine(machineId) }
        override val autoRefreshDecisionsOnToggle: Boolean get() = currentClient()?.settingsSuite?.autoRefreshDecisionsOnToggle ?: false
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
        override suspend fun removeMemoryWithUndo(environmentId: String, memoryId: String) = gatedM4c { it.settingsSuite.removeMemoryWithUndo(environmentId, memoryId) }
        override suspend fun undoRemoveMemory(environmentId: String, path: String, content: String) = gatedM4c { it.settingsSuite.undoRemoveMemory(environmentId, path, content) }
        override suspend fun loadMemoryFiles(environmentId: String) = gatedM4c { it.settingsSuite.loadMemoryFiles(environmentId) }
        override suspend fun readMemoryFile(environmentId: String, path: String) = gatedM4c { it.settingsSuite.readMemoryFile(environmentId, path) }
        override suspend fun writeMemoryFile(environmentId: String, path: String, content: String, baseRevision: String?) = gatedM4c { it.settingsSuite.writeMemoryFile(environmentId, path, content, baseRevision) }
        override suspend fun searchMemory(environmentId: String, query: String) = gatedM4c { it.settingsSuite.searchMemory(environmentId, query) }
        override suspend fun loadMemoryHistoryRuns(environmentId: String, filter: si.goat.mobile.features.settings.memory.SettingsMemoryV2HistoryFilter) = gatedM4c { it.settingsSuite.loadMemoryHistoryRuns(environmentId, filter) }
        override suspend fun revertMemoryHistoryRun(environmentId: String, runId: String) = gatedM4c { it.settingsSuite.revertMemoryHistoryRun(environmentId, runId) }
        override suspend fun updateMemoryConfig(environmentId: String, patch: si.goat.mobile.features.settings.memory.SettingsMemoryV2ConfigPatch) = gatedM4c { it.settingsSuite.updateMemoryConfig(environmentId, patch) }
        override suspend fun loadEnvironmentDetail(environmentId: String) = gatedM4c { it.settingsSuite.loadEnvironmentDetail(environmentId) }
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
        override suspend fun updateEnvironmentConnectionDetails(environmentId: String, label: String, displayUrl: String?) = gatedM4c { it.settingsSuite.updateEnvironmentConnectionDetails(environmentId, label, displayUrl) }
        override suspend fun probeEnvironmentDirectConnection(environmentId: String) = gatedM4c { it.settingsSuite.probeEnvironmentDirectConnection(environmentId) }
        override suspend fun addEnvironmentDirectAddress(environmentId: String, address: String) = gatedM4c { it.settingsSuite.addEnvironmentDirectAddress(environmentId, address) }
        override suspend fun removeEnvironmentDirectAddress(environmentId: String, address: String) = gatedM4c { it.settingsSuite.removeEnvironmentDirectAddress(environmentId, address) }
        override suspend fun loadScheduledTaskEditorData() = gatedM4c { it.settingsSuite.loadScheduledTaskEditorData() }
        override suspend fun loadScheduledTaskBranches(environmentId: String, projectId: String, query: String) = gatedM4c { it.settingsSuite.loadScheduledTaskBranches(environmentId, projectId, query) }
        override suspend fun upsertScheduledTask(environmentId: String, input: ScheduledTaskUpsertRequest) = gatedM4c { it.settingsSuite.upsertScheduledTask(environmentId, input) }
        override suspend fun setScheduledTaskEnabled(environmentId: String, taskId: String, enabled: Boolean) = gatedM4c { it.settingsSuite.setScheduledTaskEnabled(environmentId, taskId, enabled) }
        override suspend fun runScheduledTaskNow(environmentId: String, taskId: String) = gatedM4c { it.settingsSuite.runScheduledTaskNow(environmentId, taskId) }
        override suspend fun deleteScheduledTask(environmentId: String, taskId: String) = gatedM4c { it.settingsSuite.deleteScheduledTask(environmentId, taskId) }
        override suspend fun updateScheduledTask(environmentId: String, id: String, patch: SettingsTaskPatch) = gatedM4c { it.settingsSuite.updateScheduledTask(environmentId, id, patch) }
        override suspend fun rotateScheduledTaskWebhookToken(environmentId: String, taskId: String) = gatedM4c { it.settingsSuite.rotateScheduledTaskWebhookToken(environmentId, taskId) }
        override suspend fun rotateScheduledTaskWebhookSecret(environmentId: String, taskId: String) = gatedM4c { it.settingsSuite.rotateScheduledTaskWebhookSecret(environmentId, taskId) }
        override suspend fun listWebhookDeliveries(environmentId: String, scheduledTaskId: String, deliveryId: String?) = gatedM4c { it.settingsSuite.listWebhookDeliveries(environmentId, scheduledTaskId, deliveryId) }
        override suspend fun replayWebhookDelivery(environmentId: String, scheduledTaskId: String, deliveryId: String) = gatedM4c { it.settingsSuite.replayWebhookDelivery(environmentId, scheduledTaskId, deliveryId) }
        override suspend fun testWebhookTask(environmentId: String, scheduledTaskId: String, body: String?) = gatedM4c { it.settingsSuite.testWebhookTask(environmentId, scheduledTaskId, body) }
        override suspend fun listAppEventCatalog(environmentId: String) = gatedM4c { it.settingsSuite.listAppEventCatalog(environmentId) }
        override suspend fun listAppEventAttempts(environmentId: String, scheduledTaskId: String) = gatedM4c { it.settingsSuite.listAppEventAttempts(environmentId, scheduledTaskId) }
        override suspend fun testAppEventTask(environmentId: String, scheduledTaskId: String, text: String?) = gatedM4c { it.settingsSuite.testAppEventTask(environmentId, scheduledTaskId, text) }
        override suspend fun listComputerUseApps(environmentId: String, threadId: String) = gatedM4c { it.settingsSuite.listComputerUseApps(environmentId, threadId) }
        override suspend fun computerUsePermissions(environmentId: String) = gatedM4c { it.settingsSuite.computerUsePermissions(environmentId) }
        override suspend fun stopComputerUse(environmentId: String, reason: String?) = gatedM4c { it.settingsSuite.stopComputerUse(environmentId, reason) }
        override suspend fun resumeComputerUse(environmentId: String) = gatedM4c { it.settingsSuite.resumeComputerUse(environmentId) }
        override suspend fun revokeComputerUseApp(environmentId: String, threadId: String, app: String) = gatedM4c { it.settingsSuite.revokeComputerUseApp(environmentId, threadId, app) }
        override suspend fun rescanGlobalSkills(environmentId: String, threadId: String?, cwd: String?, includeBuiltIn: Boolean?) = gatedM4c { it.settingsSuite.rescanGlobalSkills(environmentId, threadId, cwd, includeBuiltIn) }
        override suspend fun writeBotNotes(environmentId: String, botId: String, text: String, expectedRevision: String?) = gatedM4c { it.settingsSuite.writeBotNotes(environmentId, botId, text, expectedRevision) }
        override suspend fun readAppearance(environmentId: String) = gatedM4c { it.settingsSuite.readAppearance(environmentId) }
        // SettingsBeta16Service (S5-01 Live Voice BYOK, S5-04 Server Controls + CUA, P1 Skills)
        override suspend fun fetchLiveVoiceByokProviders(environmentId: String) = gatedBeta16("fetchLiveVoiceByokProviders") { it.fetchLiveVoiceByokProviders(environmentId) }
        override suspend fun saveLiveVoiceByokProviderKey(environmentId: String, provider: si.goat.mobile.features.settings.pages.LiveVoiceByokProvider, apiKey: String) = gatedBeta16("saveLiveVoiceByokProviderKey") { it.saveLiveVoiceByokProviderKey(environmentId, provider, apiKey) }
        override suspend fun removeLiveVoiceByokProviderKey(environmentId: String, provider: si.goat.mobile.features.settings.pages.LiveVoiceByokProvider) = gatedBeta16("removeLiveVoiceByokProviderKey") { it.removeLiveVoiceByokProviderKey(environmentId, provider) }
        override suspend fun updateLiveVoiceByokSettings(environmentId: String, settings: si.goat.mobile.features.settings.pages.LiveVoiceSettings) = gatedBeta16("updateLiveVoiceByokSettings") { it.updateLiveVoiceByokSettings(environmentId, settings) }
        override suspend fun fetchLiveVoiceByokProviderVoices(environmentId: String, provider: si.goat.mobile.features.settings.pages.LiveVoiceByokProvider) = gatedBeta16("fetchLiveVoiceByokProviderVoices") { it.fetchLiveVoiceByokProviderVoices(environmentId, provider) }
        override suspend fun loadServerControls(environmentId: String) = gatedBeta16("loadServerControls") { it.loadServerControls(environmentId) }
        override suspend fun loadComputerUseReadiness(environmentId: String) = gatedBeta16("loadComputerUseReadiness") { it.loadComputerUseReadiness(environmentId) }
        override suspend fun updateServerControls(environmentId: String, patch: si.goat.mobile.features.settings.pages.ServerControlsPatch) = gatedBeta16("updateServerControls") { it.updateServerControls(environmentId, patch) }
        override suspend fun loadGlobalAndBuiltInSkills(environmentId: String) = gatedBeta16("loadGlobalAndBuiltInSkills") { it.loadGlobalAndBuiltInSkills(environmentId) }
        override fun cachedGlobalAndBuiltInSkills(environmentId: String) = (currentClient()?.settingsSuite as? SettingsBeta16Service)?.cachedGlobalAndBuiltInSkills(environmentId)
        // SettingsBeta17Service (B18-SET-02 Host model favorites)
        override suspend fun loadHostModelFavorites(environmentId: String?) = gatedBeta17("loadHostModelFavorites") { it.loadHostModelFavorites(environmentId) }
        override suspend fun updateHostModelFavorites(environmentId: String, changes: List<si.goat.mobile.features.settings.HostModelFavoriteChange>) = gatedBeta17("updateHostModelFavorites") { it.updateHostModelFavorites(environmentId, changes) }
    }

    fun goatBotFull(botId: String?, rosterEnvironmentId: String?): GoatBotFullService = object : GoatBotFullService {
        private fun svc(client: GoatCoreClient) = client.goatBotFull(botId, rosterEnvironmentId)
        override suspend fun loadSnapshot() = gatedM4c { svc(it).loadSnapshot() }
        override suspend fun sendMessage(text: String) = gatedM4c { svc(it).sendMessage(text) }
        override suspend fun resetSession() = gatedM4c { svc(it).resetSession() }
        override suspend fun readApproval(requestId: String) = gatedM4c { svc(it).readApproval(requestId) }
        override suspend fun respondToApproval(requestId: String, optionId: String) = gatedM4c { svc(it).respondToApproval(requestId, optionId) }
        override suspend fun resolveProposal(proposalId: String, accept: Boolean) = gatedM4c { svc(it).resolveProposal(proposalId, accept) }
        override suspend fun answerQuestion(messageId: String, optionIndex: Int) = gatedM4c { svc(it).answerQuestion(messageId, optionIndex) }
        override suspend fun setRoutineEnabled(routineId: String, enabled: Boolean) = gatedM4c { svc(it).setRoutineEnabled(routineId, enabled) }
        override suspend fun runRoutineNow(routineId: String) = gatedM4c { svc(it).runRoutineNow(routineId) }
        override suspend fun saveCheckIn(context: BotRoutineContext, request: ScheduledTaskUpsertRequest) = gatedM4c { svc(it).saveCheckIn(context, request) }
        override suspend fun deleteRoutine(context: BotRoutineContext, routineId: String) = gatedM4c { svc(it).deleteRoutine(context, routineId) }
        override suspend fun openNewChat() = gatedM4c { svc(it).openNewChat() }
        override suspend fun reopenClosedChat() = gatedM4c { svc(it).reopenClosedChat() }
        override suspend fun closeChatTab(threadId: String) = gatedM4c { svc(it).closeChatTab(threadId) }
        override suspend fun selectChatTab(tabId: String, threadId: String) = gatedM4c { svc(it).selectChatTab(tabId, threadId) }
        override suspend fun openChat(threadId: String) = gatedM4c { svc(it).openChat(threadId) }
        override suspend fun loadProactiveBriefings(limit: Int) = gatedM4c { svc(it).loadProactiveBriefings(limit) }
        override suspend fun runProactiveNow(forceIncludeRecent: Boolean) = gatedM4c { svc(it).runProactiveNow(forceIncludeRecent) }
        override suspend fun dismissProactiveBriefing(briefingId: String) = gatedM4c { svc(it).dismissProactiveBriefing(briefingId) }
        override suspend fun markProactiveBriefingRead(briefingId: String) = gatedM4c { svc(it).markProactiveBriefingRead(briefingId) }
        override suspend fun snoozeProactiveItem(causeKey: String, untilMs: Long) = gatedM4c { svc(it).snoozeProactiveItem(causeKey, untilMs) }
        override suspend fun muteProactiveSource(kind: GoatBotProactiveSourceKind, sourceId: String, muted: Boolean) = gatedM4c { svc(it).muteProactiveSource(kind, sourceId, muted) }
        override suspend fun prepareProactiveDraftSend(draftId: String) = gatedM4c { svc(it).prepareProactiveDraftSend(draftId) }
        override suspend fun sendProactiveDraftConfirmed(draftId: String, approvalNonce: String, expectedChannelId: String, expectedThreadTs: String?, text: String) =
            gatedM4c { svc(it).sendProactiveDraftConfirmed(draftId, approvalNonce, expectedChannelId, expectedThreadTs, text) }
        override suspend fun discardProactiveDraft(draftId: String) = gatedM4c { svc(it).discardProactiveDraft(draftId) }
        override suspend fun loadOlderHistory() = gatedM4c { svc(it).loadOlderHistory() }
        override suspend fun uploadAttachments(attachments: List<GoatBotDraftAttachment>) = gatedM4c { svc(it).uploadAttachments(attachments) }
        override suspend fun sendMessageWithAttachments(text: String, attachments: List<GoatBotDraftAttachment>) = gatedM4c { svc(it).sendMessageWithAttachments(text, attachments) }
        override suspend fun uploadAttachments(attachments: List<GoatBotDraftAttachment>, context: GoatBotSendContext) = gatedM4c { svc(it).uploadAttachments(attachments, context) }
        override suspend fun sendMessageWithContext(text: String, attachments: List<GoatBotDraftAttachment>, context: GoatBotSendContext) = gatedM4c { svc(it).sendMessageWithContext(text, attachments, context) }
        override suspend fun resetBotMemory() = gatedM4c { svc(it).resetBotMemory() }
        override suspend fun stopActiveRun() = gatedM4c { svc(it).stopActiveRun() }
        override suspend fun createRoutine(prompt: String) = gatedM4c { svc(it).createRoutine(prompt) }
        override suspend fun selectModel(selection: ComposerSelection) = gatedM4c { svc(it).selectModel(selection) }
        override suspend fun searchBotTasks(query: String) = gatedM4c { svc(it).searchBotTasks(query) }
        override suspend fun stopFollowingThread(environmentId: String, threadId: String) = gatedM4c { svc(it).stopFollowingThread(environmentId, threadId) }
        override suspend fun hideSuggestion(suggestionId: GoatBotSuggestionId) = gatedM4c { svc(it).hideSuggestion(suggestionId) }
        override suspend fun loadTaskPeek(taskId: String) = gatedM4c { svc(it).loadTaskPeek(taskId) }
        override suspend fun loadAvatarImage(url: String) = resolveClient()?.let { svc(it).loadAvatarImage(url) }
        override suspend fun loadSavedSnapshot() = resolveClient()?.let { svc(it).loadSavedSnapshot() }
        override suspend fun markVisited(threadId: String, visitedAtMillis: Long) { resolveClient()?.let { svc(it).markVisited(threadId, visitedAtMillis) } }
        override suspend fun refreshSnapshot() = gatedM4c { svc(it).refreshSnapshot() }
        override suspend fun renameChatTab(threadId: String, title: String) = gatedM4c { svc(it).renameChatTab(threadId, title) }
        override suspend fun answerQuestionForm(messageId: String, answers: Map<String, List<String>>) = gatedM4c { svc(it).answerQuestionForm(messageId, answers) }
        override suspend fun answerQuestionFreeform(messageId: String, text: String) = gatedM4c { svc(it).answerQuestionFreeform(messageId, text) }
        override suspend fun loadBotFiles() = gatedM4c { svc(it).loadBotFiles() }
        override suspend fun readBotFilePreview(file: GoatBotLibraryFile) = gatedM4c { svc(it).readBotFilePreview(file) }
        override fun observeUpdates(): Flow<Unit> = combine(cutoverState, resolvedClientFlow) { s, c -> s to c }
            .flatMapLatest { (s, c) -> if (isAllowed(s) && c != null) svc(c).observeUpdates() else flowOf() }
        override fun observeLink(): Flow<GoatBotLink> = combine(cutoverState, resolvedClientFlow) { s, c -> s to c }
            .flatMapLatest { (s, c) -> if (isAllowed(s) && c != null) svc(c).observeLink() else flowOf() }
        override suspend fun refreshFromLocalState() = gatedM4c { svc(it).refreshFromLocalState() }
    }

    // ThreadRequestCalls
    override suspend fun respondToApproval(threadId: String, requestId: String, decision: ProviderApprovalDecision) = gatedAction { it.respondToApproval(threadId, requestId, decision) }
    override suspend fun loadWholeApproval(threadId: String, requestId: String) = gatedAction { it.loadWholeApproval(threadId, requestId) }
    override suspend fun submitUserInput(threadId: String, requestId: String, answers: Map<String, List<String>>) = gatedAction { it.submitUserInput(threadId, requestId, answers) }
    override suspend fun submitUserInputWithAttachments(threadId: String, requestId: String, answers: Map<String, List<String>>, attachmentsByQuestionId: Map<String, List<ComposerAttachment>>) =
        gatedAction { it.submitUserInputWithAttachments(threadId, requestId, answers, attachmentsByQuestionId) }
    override suspend fun dismissUserInput(threadId: String, requestId: String) = gatedAction { it.dismissUserInput(threadId, requestId) }
    override suspend fun respondToInlineApproval(threadId: String, approvalId: String, approve: Boolean) = gatedAction { it.respondToInlineApproval(threadId, approvalId, approve) }
    override suspend fun answerInlineAsk(threadId: String, askId: String, answer: String, attachments: List<ComposerAttachment>) = gatedAction { it.answerInlineAsk(threadId, askId, answer, attachments) }
    override suspend fun dismissInlineAsk(threadId: String, askId: String) = gatedAction { it.dismissInlineAsk(threadId, askId) }
    override suspend fun answerQuestionInWords(threadId: String, askId: String, answer: String, listed: UserInputQuestion?) = gatedAction { it.answerQuestionInWords(threadId, askId, answer, listed) }

    // GoatBotRosterClient (suspend methods lazily resolve off-main via resolveAs)
    private val roster get() = currentAs<GoatBotRosterClient>()
    private fun rosterReason() = reason("Bots unavailable.")
    override val botRoster: StateFlow<BotRosterSnapshot> = gatedFlow(BotRosterSnapshot()) { (it as? GoatBotRosterClient)?.botRoster }
    override fun selectBotRosterMachine(id: String?) = roster?.selectBotRosterMachine(id) ?: CoreActionResult.Unavailable(rosterReason())
    override fun botCreationAvailability(id: String) = roster?.botCreationAvailability(id) ?: BotCreationAvailability(false, rosterReason())
    override fun botCreationCapabilities(environmentId: String) = roster?.botCreationCapabilities(environmentId) ?: BotCreationCapabilities()
    override fun botCreationModels(environmentId: String) = roster?.botCreationModels(environmentId).orEmpty()
    override suspend fun retryBotRoster() = optAction<GoatBotRosterClient>("Bots unavailable.") { it.retryBotRoster() }
    override suspend fun createBot(environmentId: String, name: String, purpose: String, avatar: String, requestId: String) =
        optValue<GoatBotRosterClient, BotCreationResult>("Bots unavailable.") { it.createBot(environmentId, name, purpose, avatar, requestId) }
    override suspend fun createBotWithProfile(environmentId: String, profile: BotCreationProfile, requestId: String) =
        optValue<GoatBotRosterClient, BotCreationResult>("Bots unavailable.") { it.createBotWithProfile(environmentId, profile, requestId) }
    override suspend fun botAvatarImage(environmentId: String, url: String) =
        checkNotNull(resolveAs<GoatBotRosterClient>()) { rosterReason() }.botAvatarImage(environmentId, url)
    override suspend fun generateBotAvatar(environmentId: String, prompt: String) =
        checkNotNull(resolveAs<GoatBotRosterClient>()) { rosterReason() }.generateBotAvatar(environmentId, prompt)
    override suspend fun uploadBotAvatar(environmentId: String, bytes: ByteArray, mimeType: String) =
        checkNotNull(resolveAs<GoatBotRosterClient>()) { rosterReason() }.uploadBotAvatar(environmentId, bytes, mimeType)

    // LiveTerminalStreamClient, PushRegistrationClient, ClientPresenceClient, OAuthCallbackClient
    override fun observeTerminalSession(sessionId: String): StateFlow<TerminalSessionItem?> =
        terminalSessionFlows.computeIfAbsent(sessionId) { id ->
            gatedFlow(null, SharingStarted.WhileSubscribed(5_000L)) { (it as? LiveTerminalStreamClient)?.observeTerminalSession(id) }
        }
    override suspend fun resizeTerminalSession(sessionId: String, cols: Int, rows: Int, threadId: String?) =
        optValue<LiveTerminalStreamClient, TerminalDimensions>("Terminals unavailable.") { it.resizeTerminalSession(sessionId, cols, rows, threadId) }
    override val pushRegistrationState: StateFlow<PushRegistrationState> = gatedFlow(PushRegistrationState()) { (it as? PushRegistrationClient)?.pushRegistrationState }
    override suspend fun registerFcmPushToken(token: String, environmentId: String?) =
        optAction<PushRegistrationClient>("Push registration unavailable.") { it.registerFcmPushToken(token, environmentId) }
    override suspend fun unregisterFcmPushToken(environmentId: String?) =
        optAction<PushRegistrationClient>("Push registration unavailable.") { it.unregisterFcmPushToken(environmentId) }
    override fun setActiveThreadPresence(environmentId: String, rawThreadId: String) { currentAs<ClientPresenceClient>()?.setActiveThreadPresence(environmentId, rawThreadId) }
    override fun clearActiveThreadPresence(environmentId: String?, rawThreadId: String?) { currentAs<ClientPresenceClient>()?.clearActiveThreadPresence(environmentId, rawThreadId) }
    override fun enterThread(environmentId: String, rawThreadId: String, screen: Any) { currentAs<ClientPresenceClient>()?.enterThread(environmentId, rawThreadId, screen) }
    override fun leaveThread(environmentId: String, rawThreadId: String, screen: Any) { currentAs<ClientPresenceClient>()?.leaveThread(environmentId, rawThreadId, screen) }
    override fun resubscribeThread(environmentId: String, rawThreadId: String) { currentAs<ClientPresenceClient>()?.resubscribeThread(environmentId, rawThreadId) }
    override suspend fun handleOAuthCallback(callbackUrl: String): CoreValueResult<si.goat.mobile.features.library.projects.CloudAccountSnapshot> {
        val settled = cutoverState.first { it !is CutoverMigrationState.Pending && it !is CutoverMigrationState.Running }
        return if (isAllowed(settled)) optValue<OAuthCallbackClient, si.goat.mobile.features.library.projects.CloudAccountSnapshot>("OAuth sign-in is unavailable.") { it.handleOAuthCallback(callbackUrl) }
        else CoreValueResult.Failure(reason("OAuth sign-in is unavailable."), isUnavailable = true)
    }

    // LiveViewHostRpc (including TF5-E frame-bus listeners)
    override val liveViewDispatcher: CoroutineDispatcher get() = currentAs<LiveViewHostRpc>()?.liveViewDispatcher ?: Dispatchers.IO
    override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?) =
        optValue<LiveViewHostRpc, String>("Live view host is unavailable.") { it.performLiveViewRpc(environmentId, method, params, clientRequestId) }
    override fun subscribeLiveViewTopic(scopeId: String, environmentId: String?, topic: String, params: JSONObject?) =
        currentAs<LiveViewHostRpc>()?.subscribeLiveViewTopic(scopeId, environmentId, topic, params) == true
    override fun subscribeLiveViewTopicWithId(scopeId: String, environmentId: String?, topic: String, params: JSONObject?) =
        currentAs<LiveViewHostRpc>()?.subscribeLiveViewTopicWithId(scopeId, environmentId, topic, params)
    override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) {
        currentAs<LiveViewHostRpc>()?.unsubscribeLiveViewTopic(environmentId, subId)
    }
    private fun attachLiveViewListenerWhenResolved(attach: (LiveViewHostRpc) -> AutoCloseable): AutoCloseable {
        currentAs<LiveViewHostRpc>()?.let { return attach(it) }
        var handle: AutoCloseable? = null
        var closed = false
        val lock = Any()
        val job = scope.launch {
            val (_, client) = combine(cutoverState, resolvedClientFlow) { state, c -> state to c }
                .first { (state, c) -> isAllowed(state) && c is LiveViewHostRpc }
            val rpc = client as LiveViewHostRpc
            synchronized(lock) { if (!closed) handle = attach(rpc) }
        }
        return AutoCloseable {
            val toClose = synchronized(lock) { closed = true; handle.also { handle = null } }
            job.cancel()
            toClose?.close()
        }
    }
    override fun registerPreviewFrameListener(subId: String, listener: (JSONObject) -> Unit) = attachLiveViewListenerWhenResolved { it.registerPreviewFrameListener(subId, listener) }
    override fun registerLiveViewControlListener(threadId: String, listener: (JSONObject) -> Unit) = attachLiveViewListenerWhenResolved { it.registerLiveViewControlListener(threadId, listener) }
    override fun registerBoardUpdateListener(listener: (JSONObject) -> Unit) = attachLiveViewListenerWhenResolved { it.registerBoardUpdateListener(listener) }
    override fun registerBrowserTabOwnerListener(listener: (String, JSONObject) -> Unit) = attachLiveViewListenerWhenResolved { it.registerBrowserTabOwnerListener(listener) }
    override fun registerComputerUseStateListener(listener: (String, JSONObject) -> Unit) = attachLiveViewListenerWhenResolved { it.registerComputerUseStateListener(listener) }
    override suspend fun performDeviceHttpGet(environmentId: String?, path: String) =
        optValue<LiveViewHostRpc, String>("Device preview HTTP is unavailable.") { it.performDeviceHttpGet(environmentId, path) }
    override suspend fun performDeviceHttpPost(environmentId: String?, path: String, bodyJson: String) =
        optValue<LiveViewHostRpc, String>("Device preview HTTP is unavailable.") { it.performDeviceHttpPost(environmentId, path, bodyJson) }
    override suspend fun fetchDeviceHttpBytes(environmentId: String?, path: String) =
        optValue<LiveViewHostRpc, Pair<ByteArray, String>>("Device preview HTTP is unavailable.") { it.fetchDeviceHttpBytes(environmentId, path) }

    // GitHostCalls, NotesHostCalls, MediaHostCalls, PullRequestCoreCalls
    override suspend fun loadGitStatus(environmentId: String, threadId: String, refresh: Boolean) = gatedValue { it.loadGitStatus(environmentId, threadId, refresh) }
    override suspend fun listGitBranches(environmentId: String, threadId: String, cursor: Int?, limit: Int, refKind: GitRefKind, refresh: Boolean) = gatedValue { it.listGitBranches(environmentId, threadId, cursor, limit, refKind, refresh) }
    override suspend fun runGitStackedAction(environmentId: String, threadId: String, request: GitStackedActionRequest) = gatedValue { it.runGitStackedAction(environmentId, threadId, request) }
    override suspend fun pullGitBranch(environmentId: String, threadId: String) = gatedValue { it.pullGitBranch(environmentId, threadId) }
    override suspend fun switchGitBranch(environmentId: String, threadId: String, branchName: String) = gatedValue { it.switchGitBranch(environmentId, threadId, branchName) }
    override suspend fun createGitBranch(environmentId: String, threadId: String, branchName: String, switchRef: Boolean) = gatedValue { it.createGitBranch(environmentId, threadId, branchName, switchRef) }
    override suspend fun createGitWorktree(environmentId: String, threadId: String, baseBranch: String, newBranch: String) = gatedValue { it.createGitWorktree(environmentId, threadId, baseBranch, newBranch) }
    override suspend fun deleteGitBranch(environmentId: String, threadId: String, branchName: String, force: Boolean) = gatedValue { it.deleteGitBranch(environmentId, threadId, branchName, force) }
    override suspend fun preparePullRequestThread(environmentId: String, threadId: String, reference: String, mode: GitPreparePullRequestThreadMode) = gatedValue { it.preparePullRequestThread(environmentId, threadId, reference, mode) }
    override suspend fun refreshVcsUpstream(environmentId: String, threadId: String, includePr: Boolean, includeBranchChanges: Boolean) = gatedValue { it.refreshVcsUpstream(environmentId, threadId, includePr, includeBranchChanges) }
    override suspend fun loadWorkspaceGitStatus(environmentId: String, threadId: String) = gatedValue { it.loadWorkspaceGitStatus(environmentId, threadId) }
    override suspend fun searchWorkspaceContents(environmentId: String, threadId: String, query: String, limit: Int, caseSensitive: Boolean, wholeWord: Boolean, useRegex: Boolean) =
        gatedValue { it.searchWorkspaceContents(environmentId, threadId, query, limit, caseSensitive, wholeWord, useRegex) }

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
    override suspend fun enqueueNoteOutboxRow(environmentId: String, path: String, body: String, status: NoteStatus?, baseRevision: String?, nowMs: Long, title: String?, tags: List<String>) =
        gatedValue { it.enqueueNoteOutboxRow(environmentId, path, body, status, baseRevision, nowMs, title, tags) }
    override suspend fun listNoteOutboxRows(environmentId: String?) = gatedValue { it.listNoteOutboxRows(environmentId) }
    override suspend fun markNoteOutboxInFlight(environmentId: String, path: String) = gatedValue { it.markNoteOutboxInFlight(environmentId, path) }
    override suspend fun ackNoteOutboxRow(environmentId: String, path: String, sentUpdatedAtMs: Long, newRevision: String) =
        gatedValue { it.ackNoteOutboxRow(environmentId, path, sentUpdatedAtMs, newRevision) }
    override suspend fun markNoteOutboxConflict(environmentId: String, path: String, current: NoteDocumentItem) =
        gatedValue { it.markNoteOutboxConflict(environmentId, path, current) }
    override suspend fun resolveNoteOutboxConflict(environmentId: String, path: String, keepMine: Boolean, newBaseRevision: String?) =
        gatedValue { it.resolveNoteOutboxConflict(environmentId, path, keepMine, newBaseRevision) }
    override suspend fun clearNoteOutboxInFlight(environmentId: String, path: String) = gatedValue { it.clearNoteOutboxInFlight(environmentId, path) }
    override suspend fun revokeNotesEnvironment(environmentId: String, reason: NoteRevocationReason, nowMs: Long) =
        gatedValue { it.revokeNotesEnvironment(environmentId, reason, nowMs) }
    override suspend fun reinstateNotesEnvironment(environmentId: String) = gatedValue { it.reinstateNotesEnvironment(environmentId) }
    override suspend fun isNotesEnvironmentRevoked(environmentId: String) = gatedValue { it.isNotesEnvironmentRevoked(environmentId) }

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

    override fun mayMovePullRequest(fromEnvironmentId: String, toEnvironmentId: String) = currentClient()?.mayMovePullRequest(fromEnvironmentId, toEnvironmentId) == true
    override suspend fun loadPullRequestEnvironments() = gatedValue { it.loadPullRequestEnvironments() }
    override suspend fun listPullRequests(environmentId: String, input: PullRequestListInput) = gatedValue { it.listPullRequests(environmentId, input) }
    override suspend fun loadPullRequestListStats(environmentId: String, refs: List<PullRequestRef>) = gatedValue { it.loadPullRequestListStats(environmentId, refs) }
    override suspend fun loadPullRequestFilterOptions(environmentId: String, input: PullRequestFilterOptionsInput) = gatedValue { it.loadPullRequestFilterOptions(environmentId, input) }
    override suspend fun loadPullRequestDetail(ref: PullRequestRef) = gatedValue { it.loadPullRequestDetail(ref) }
    override suspend fun loadPullRequestActivity(ref: PullRequestRef) = gatedValue { it.loadPullRequestActivity(ref) }
    override suspend fun loadPullRequestChecks(ref: PullRequestRef) = gatedValue { it.loadPullRequestChecks(ref) }
    override suspend fun loadPullRequestStack(ref: PullRequestRef) = gatedValue { it.loadPullRequestStack(ref) }
    override suspend fun loadPullRequestReviewGuide(ref: PullRequestRef) = gatedValue { it.loadPullRequestReviewGuide(ref) }
    override suspend fun generatePullRequestReviewGuide(ref: PullRequestRef) = gatedValue { it.generatePullRequestReviewGuide(ref) }
    override suspend fun loadPullRequestThreadComments(ref: PullRequestRef, threadId: String, cursor: String) = gatedValue { it.loadPullRequestThreadComments(ref, threadId, cursor) }
    override suspend fun loadPullRequestDiff(input: PullRequestDiffInput) = gatedValue { it.loadPullRequestDiff(input) }
    override suspend fun loadPullRequestDiffFileContents(input: PullRequestDiffFileContentsInput) = gatedValue { it.loadPullRequestDiffFileContents(input) }
    override suspend fun loadPullRequestFilesViewed(ref: PullRequestRef) = gatedValue { it.loadPullRequestFilesViewed(ref) }
    override suspend fun setPullRequestFilesViewed(ref: PullRequestRef, files: List<PullRequestFileViewedChange>) = gatedValue { it.setPullRequestFilesViewed(ref, files) }
    override suspend fun loadPullRequestChangeBreakdown(ref: PullRequestRef) = gatedValue { it.loadPullRequestChangeBreakdown(ref) }
    override suspend fun runPullRequestAction(input: PullRequestActionInput) = gatedValue { it.runPullRequestAction(input) }
    override suspend fun updatePullRequest(input: PullRequestUpdateInput) = gatedValue { it.updatePullRequest(input) }
    override suspend fun commentOnPullRequest(ref: PullRequestRef, body: String) = gatedValue { it.commentOnPullRequest(ref, body) }
    override suspend fun updatePullRequestComment(ref: PullRequestRef, commentId: String, kind: PullRequestEditableCommentKind, body: String) = gatedValue { it.updatePullRequestComment(ref, commentId, kind, body) }
    override suspend fun submitPullRequestReview(input: PullRequestSubmitReviewInput) = gatedValue { it.submitPullRequestReview(input) }
    override suspend fun replyToPullRequestThread(ref: PullRequestRef, threadId: String, body: String) = gatedValue { it.replyToPullRequestThread(ref, threadId, body) }
    override suspend fun setPullRequestThreadResolution(ref: PullRequestRef, threadId: String, resolved: Boolean) = gatedValue { it.setPullRequestThreadResolution(ref, threadId, resolved) }
    override suspend fun setPullRequestReaction(input: PullRequestReactionInput) = gatedValue { it.setPullRequestReaction(input) }
    override suspend fun invalidatePullRequests(environmentId: String, ref: PullRequestRef?) = gatedValue { it.invalidatePullRequests(environmentId, ref) }
    override suspend fun loadPullRequestReviewerCandidates(ref: PullRequestRef, query: String?) = gatedValue { it.loadPullRequestReviewerCandidates(ref, query) }
    override suspend fun requestPullRequestReviewers(ref: PullRequestRef, reviewers: List<PullRequestReviewerCandidate>, requested: Boolean) = gatedValue { it.requestPullRequestReviewers(ref, reviewers, requested) }
    override suspend fun loadPullRequestLabelCandidates(ref: PullRequestRef) = gatedValue { it.loadPullRequestLabelCandidates(ref) }
    override suspend fun setPullRequestLabels(ref: PullRequestRef, labels: List<String>, applied: Boolean) = gatedValue { it.setPullRequestLabels(ref, labels, applied) }
    override suspend fun loadPullRequestLinkedThreads(ref: PullRequestRef) = gatedValue { it.loadPullRequestLinkedThreads(ref) }
    override suspend fun loadThreadPullRequests(environmentId: String, threadId: String) = gatedValue { it.loadThreadPullRequests(environmentId, threadId) }
    override suspend fun linkThreadPullRequest(environmentId: String, threadId: String, input: String) = gatedValue { it.linkThreadPullRequest(environmentId, threadId, input) }
    override suspend fun unlinkThreadPullRequest(environmentId: String, threadId: String, url: String) = gatedValue { it.unlinkThreadPullRequest(environmentId, threadId, url) }
    override suspend fun setThreadPullRequestWatch(environmentId: String, threadId: String, url: String, watching: Boolean) = gatedValue { it.setThreadPullRequestWatch(environmentId, threadId, url, watching) }

    // GoatRichContentHost, Wave12GCloudCoreCalls, ComposerAttachHostCalls
    override fun observeEnvironmentLink(environmentId: String): StateFlow<EnvironmentLinkPhase> =
        linkFlows.computeIfAbsent(environmentId) { envId ->
            gatedFlow(EnvironmentLinkPhase.DISCONNECTED, SharingStarted.WhileSubscribed(5_000L)) { it.observeEnvironmentLink(envId) }
        }
    override fun observeConnection(environmentId: String): Flow<Long> = combine(cutoverState, resolvedClientFlow) { s, c -> s to c }
        .flatMapLatest { (s, c) -> if (isAllowed(s) && c != null) c.observeConnection(environmentId) else flowOf(0L) }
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
            gatedFlow(false, SharingStarted.WhileSubscribed(5_000L)) { it.observeAwaitingUser(environmentId, threadId) }
        }
    override fun heldThreadRefs() = currentClient()?.heldThreadRefs().orEmpty()
    override fun threadsOnCodexSession(session: String) = currentClient()?.threadsOnCodexSession(session).orEmpty()

    // ArtifactParityHost
    override fun subscribeArtifacts(environmentId: String): String? = currentAs<ArtifactParityHost>()?.subscribeArtifacts(environmentId)
    override fun unsubscribeArtifacts(environmentId: String, subId: String) {
        currentAs<ArtifactParityHost>()?.unsubscribeArtifacts(environmentId, subId)
    }
    override suspend fun createArtifact(environmentId: String, title: String, kind: String, text: String, threadId: String?, projectId: String?): HostCallResult<ArtifactWrite> =
        resolveAs<ArtifactParityHost>()?.createArtifact(environmentId, title, kind, text, threadId, projectId)
            ?: HostCallResult.Failure(HostCallError(HostCallError.NOT_CONNECTED, reason("Artifact creation unavailable.")))
    override suspend fun updateArtifact(environmentId: String, artifactId: String, expectedVersion: Int, text: String): HostCallResult<ArtifactWrite> =
        resolveAs<ArtifactParityHost>()?.updateArtifact(environmentId, artifactId, expectedVersion, text)
            ?: HostCallResult.Failure(HostCallError(HostCallError.NOT_CONNECTED, reason("Artifact update unavailable.")))
    override suspend fun promoteArtifact(environmentId: String, threadId: String, path: String, title: String?, kind: String?): HostCallResult<ArtifactWrite> =
        resolveAs<ArtifactParityHost>()?.promoteArtifact(environmentId, threadId, path, title, kind)
            ?: HostCallResult.Failure(HostCallError(HostCallError.NOT_CONNECTED, reason("Artifact promote unavailable.")))
    override suspend fun saveArtifactToWorkspace(environmentId: String, artifactId: String, version: Int, threadId: String, path: String, overwrite: Boolean): HostCallResult<ArtifactSavedToWorkspace> =
        resolveAs<ArtifactParityHost>()?.saveArtifactToWorkspace(environmentId, artifactId, version, threadId, path, overwrite)
            ?: HostCallResult.Failure(HostCallError(HostCallError.NOT_CONNECTED, reason("Artifact save unavailable.")))

    override suspend fun refreshCloudAccount() = gatedValue { it.refreshCloudAccount() }
    override suspend fun signInCloudAccount() = gatedValue { it.signInCloudAccount() }
    override suspend fun cancelCloudSignIn() = gatedValue { it.cancelCloudSignIn() }
    override suspend fun continueCloudSignIn() = gatedValue { it.continueCloudSignIn() }
    override suspend fun signOutCloudAccount() = gatedAction { it.signOutCloudAccount() }
    override suspend fun requestCloudMachineApproval(nodeId: String) = gatedValue { it.requestCloudMachineApproval(nodeId) }
    override suspend fun loadLatestCloudRun(threadId: String) = gatedValue { it.loadLatestCloudRun(threadId) }
    override suspend fun retryCloudRun(threadId: String) = gatedAction { it.retryCloudRun(threadId) }
    override suspend fun loadManagedProjects() = gatedValue { it.loadManagedProjects() }
    override suspend fun loadManagedProjectThreads(groupId: String, members: Set<CheckoutKey>) = gatedValue { it.loadManagedProjectThreads(groupId, members) }
    override suspend fun deleteManagedProject(environmentId: String, projectId: String, force: Boolean) = gatedAction { it.deleteManagedProject(environmentId, projectId, force) }
    override suspend fun updateManagedProject(environmentId: String, projectId: String, update: ProjectMetadataUpdate) = gatedAction { it.updateManagedProject(environmentId, projectId, update) }
    override suspend fun setManagedProjectActionsEnabled(environmentId: String, projectId: String, enabled: Boolean) = gatedAction { it.setManagedProjectActionsEnabled(environmentId, projectId, enabled) }
    override suspend fun inspectMeshJoinQr(payload: ApproveQrPayload.MeshJoin) = gatedValue { it.inspectMeshJoinQr(payload) }
    override suspend fun inspectTempWebQr(payload: ApproveQrPayload.TempWeb) = gatedValue { it.inspectTempWebQr(payload) }
    override suspend fun resolvePhoneApprovalContext(nodeId: String) = gatedValue { it.resolvePhoneApprovalContext(nodeId) }
    override suspend fun approveMeshJoinQr(nodeId: String, body: MeshApprovalRequest) = gatedAction { it.approveMeshJoinQr(nodeId, body) }
    override suspend fun approveTempWebQr(body: TempWebApprovalRequest) = gatedAction { it.approveTempWebQr(body) }
    override suspend fun requestApprovalKeyBinding(nodeId: String, body: BindApprovalKeyRequest) = gatedValue { it.requestApprovalKeyBinding(nodeId, body) }
    override suspend fun loadPendingIncomingShares(ingestNative: Boolean) = gatedValue { it.loadPendingIncomingShares(ingestNative) }
    override suspend fun consumeIncomingShare(id: String) = gatedAction { it.consumeIncomingShare(id) }

    override suspend fun getComposerFileAttachmentCapability(environmentId: String) = gatedValue { it.getComposerFileAttachmentCapability(environmentId) }
    override suspend fun getQuestionAttachmentsCapability(environmentId: String) = gatedValue { it.getQuestionAttachmentsCapability(environmentId) }
    override suspend fun getThreadPersistenceState(threadId: String) = gatedValue { it.getThreadPersistenceState(threadId) }
    override suspend fun setThreadPersistenceEnabled(threadId: String, enabled: Boolean) = gatedValue { it.setThreadPersistenceEnabled(threadId, enabled) }

    // InboxQueueClient, ThreadsListActionsClient, ThreadExtendedActionsClient
    override val inboxQueue: StateFlow<InboxQueueSnapshot> = gatedLazyStateFlow(InboxQueueSnapshot()) { (it as? InboxQueueClient)?.inboxQueue }
    override fun openInboxRequest(itemId: String) { currentAs<InboxQueueClient>()?.openInboxRequest(itemId) }
    override fun closeInboxRequest(itemId: String) { currentAs<InboxQueueClient>()?.closeInboxRequest(itemId) }
    override fun retryInboxRequest(itemId: String) { currentAs<InboxQueueClient>()?.retryInboxRequest(itemId) }
    override suspend fun respondInboxApproval(ref: InboxRequestRef, decision: String) = optAction<InboxQueueClient>("Inbox unavailable.") { it.respondInboxApproval(ref, decision) }
    override suspend fun answerInboxQuestions(ref: InboxRequestRef, answers: Map<String, InboxQuestionAnswer>) = optAction<InboxQueueClient>("Inbox unavailable.") { it.answerInboxQuestions(ref, answers) }
    override suspend fun answerInboxDecision(ref: InboxRequestRef, optionId: String) = optAction<InboxQueueClient>("Inbox unavailable.") { it.answerInboxDecision(ref, optionId) }
    override suspend fun respondInboxHandoff(ref: InboxRequestRef, action: InboxHandoffAction) = optAction<InboxQueueClient>("Inbox unavailable.") { it.respondInboxHandoff(ref, action) }
    override suspend fun openInboxSecret(ref: InboxRequestRef) = optAction<InboxQueueClient>("Inbox unavailable.") { it.openInboxSecret(ref) }
    override suspend fun answerInboxSecret(ref: InboxRequestRef, answer: InboxSecretReply) = optAction<InboxQueueClient>("Inbox unavailable.") { it.answerInboxSecret(ref, answer) }

    override val supportedActionCalls: Set<ThreadListActionCall> get() = currentAs<ThreadsListActionsClient>()?.supportedActionCalls ?: emptySet()
    override suspend fun settleThread(threadId: String) = optAction<ThreadsListActionsClient>("Thread actions unavailable.") { it.settleThread(threadId) }
    override suspend fun unsettleThread(threadId: String) = optAction<ThreadsListActionsClient>("Thread actions unavailable.") { it.unsettleThread(threadId) }
    override suspend fun snoozeThread(threadId: String, snoozedUntilEpochMs: Long, wakeLabel: String?) = optAction<ThreadsListActionsClient>("Thread actions unavailable.") { it.snoozeThread(threadId, snoozedUntilEpochMs, wakeLabel) }
    override suspend fun unsnoozeThread(threadId: String) = optAction<ThreadsListActionsClient>("Thread actions unavailable.") { it.unsnoozeThread(threadId) }
    override suspend fun stopThread(threadId: String) = optAction<ThreadsListActionsClient>("Thread actions unavailable.") { it.stopThread(threadId) }
    override suspend fun markThreadRead(threadId: String, visitedAtEpochMs: Long) = optAction<ThreadsListActionsClient>("Thread actions unavailable.") { it.markThreadRead(threadId, visitedAtEpochMs) }
    override suspend fun markThreadUnread(threadId: String) = optAction<ThreadsListActionsClient>("Thread actions unavailable.") { it.markThreadUnread(threadId) }
    override fun cancelWaitingRead(threadId: String) { currentAs<ThreadsListActionsClient>()?.cancelWaitingRead(threadId) }
    override suspend fun renameThread(threadId: String, title: String) = optAction<ThreadsListActionsClient>("Thread actions unavailable.") { it.renameThread(threadId, title) }
    override suspend fun deleteThread(threadId: String) = optAction<ThreadsListActionsClient>("Thread actions unavailable.") { it.deleteThread(threadId) }
    override suspend fun archiveThread(threadId: String) = optAction<ThreadsListActionsClient>("Thread actions unavailable.") { it.archiveThread(threadId) }
    override suspend fun pinThread(threadId: String, restoreOrderKey: String?) = optAction<ThreadsListActionsClient>("Thread actions unavailable.") { it.pinThread(threadId, restoreOrderKey) }
    override suspend fun unpinThread(threadId: String) = optAction<ThreadsListActionsClient>("Thread actions unavailable.") { it.unpinThread(threadId) }
    override suspend fun moveThread(threadId: String, direction: ThreadMoveDirection) = optAction<ThreadsListActionsClient>("Thread actions unavailable.") { it.moveThread(threadId, direction) }
    override suspend fun setThreadAutoSettle(threadId: String, enabled: Boolean) = optAction<ThreadsListActionsClient>("Thread actions unavailable.") { it.setThreadAutoSettle(threadId, enabled) }
    override suspend fun turnThreadIntoProject(threadId: String) = optAction<ThreadsListActionsClient>("Thread actions unavailable.") { it.turnThreadIntoProject(threadId) }
    override suspend fun regenerateThreadTitle(threadId: String) = optAction<ThreadsListActionsClient>("Thread actions unavailable.") { it.regenerateThreadTitle(threadId) }
    override suspend fun forkThread(threadId: String, newWorktree: Boolean) = optPair<ThreadsListActionsClient>("Thread actions unavailable.") { it.forkThread(threadId, newWorktree) }
    override suspend fun discardPendingDraft(draftKey: String) = optAction<ThreadsListActionsClient>("Thread actions unavailable.") { it.discardPendingDraft(draftKey) }
    override suspend fun readSoftDeleteReceipts(environmentId: String) = resolveAs<ThreadsListActionsClient>()?.readSoftDeleteReceipts(environmentId)

    override suspend fun clearThreadSession(threadId: String) = optAction<ThreadExtendedActionsClient>("Session clear unavailable.") { it.clearThreadSession(threadId) }
    override suspend fun createSideChat(threadId: String, prompt: String?) = optPair<ThreadExtendedActionsClient>("Side chat unavailable.") { it.createSideChat(threadId, prompt) }
    override suspend fun resumableSideChat(threadId: String) = optValue<ThreadExtendedActionsClient, String?>("Side chat unavailable.") { it.resumableSideChat(threadId) }
    override fun sideChats(threadId: String) = combine(cutoverState, resolvedClientFlow) { state, client -> (client as? ThreadExtendedActionsClient)?.takeIf { isAllowed(state) } }
        .flatMapLatest { it?.sideChats(threadId) ?: flowOf(ThreadSideChats()) }
    override fun noteOpenedSideChat(threadId: String, sideChatId: String) { currentAs<ThreadExtendedActionsClient>()?.noteOpenedSideChat(threadId, sideChatId) }
    override suspend fun rewindThreadBranch(threadId: String, targetRunId: String, newText: String?, clientRequestId: String?) = optAction<ThreadExtendedActionsClient>("Branch rewind unavailable.") { it.rewindThreadBranch(threadId, targetRunId, newText, clientRequestId) }
    override suspend fun switchThreadBranch(threadId: String, targetRunId: String) = optAction<ThreadExtendedActionsClient>("Branch switch unavailable.") { it.switchThreadBranch(threadId, targetRunId) }
    override suspend fun preCompactForkThread(threadId: String) = optPair<ThreadExtendedActionsClient>("Pre-compact fork unavailable.") { it.preCompactForkThread(threadId) }
    override suspend fun sendChatApproval(threadId: String, text: String, binding: ChatApprovalBinding) = optAction<ThreadExtendedActionsClient>("Chat approval unavailable.") { it.sendChatApproval(threadId, text, binding) }
    override suspend fun stopStalledWork(workerThreadId: String, runId: String, lastActivityAt: String) = optAction<ThreadExtendedActionsClient>("Stall stop unavailable.") { it.stopStalledWork(workerThreadId, runId, lastActivityAt) }
    override suspend fun waitOnStalledWork(workerThreadId: String, runId: String, lastActivityAt: String) = optAction<ThreadExtendedActionsClient>("Stall wait unavailable.") { it.waitOnStalledWork(workerThreadId, runId, lastActivityAt) }
    override suspend fun editQueuedInput(threadId: String, inputId: String, text: String) = optAction<ThreadExtendedActionsClient>("Queue edit unavailable.") { it.editQueuedInput(threadId, inputId, text) }
    override suspend fun reorderQueuedInputs(threadId: String, inputIds: List<String>) = optAction<ThreadExtendedActionsClient>("Queue reorder unavailable.") { it.reorderQueuedInputs(threadId, inputIds) }
    override suspend fun promoteQueuedToSteer(threadId: String, inputId: String) =
        resolveAs<ThreadExtendedActionsClient>()?.promoteQueuedToSteer(threadId, inputId)
            ?: resolveThreadControlOps()?.promoteQueuedToSteer(threadId, inputId)
            ?: CoreActionResult.Unavailable(reason("Promote to steer unavailable."))

    // ThreadControlOperationsClient (PAR-07: forwards all 16 thread control RPCs incl. resyncItem)
    private suspend fun resolveThreadControlOps(): ThreadControlOperationsClient? =
        resolveClient()?.let(::resolveThreadControlOperationsClient)
    private suspend inline fun threadControlAction(fallback: String, block: (ThreadControlOperationsClient) -> CoreActionResult): CoreActionResult =
        resolveThreadControlOps()?.let(block) ?: CoreActionResult.Unavailable(reason(fallback))

    override suspend fun goalControl(threadId: String, action: GoalControlAction) = threadControlAction("Goal control unavailable.") { it.goalControl(threadId, action) }
    override suspend fun persistenceControl(threadId: String, action: PersistenceControlAction, expectedRunId: String) = threadControlAction("Persistence control unavailable.") { it.persistenceControl(threadId, action, expectedRunId) }
    override suspend fun mergeBack(threadId: String, targetThreadId: String, runId: String?) = threadControlAction("Merge back unavailable.") { it.mergeBack(threadId, targetThreadId, runId) }
    override suspend fun restoreThreadWorkspace(threadId: String, mode: WorkspaceRestoreMode) = threadControlAction("Workspace restore unavailable.") { it.restoreThreadWorkspace(threadId, mode) }
    override suspend fun changeThreadWorkspace(threadId: String, workspaceStrategy: ThreadWorkspaceStrategy, expectedWorktreePath: NullableGuard<String>, expectedBranch: NullableGuard<String>) =
        threadControlAction("Workspace change unavailable.") { it.changeThreadWorkspace(threadId, workspaceStrategy, expectedWorktreePath, expectedBranch) }
    override suspend fun reorderQueuedInputs(threadId: String, inputIds: List<String>, expectedQueueRevision: Long?) =
        threadControlAction("Queue reorder unavailable.") { it.reorderQueuedInputs(threadId, inputIds, expectedQueueRevision) }
    override suspend fun stopHeldTurn(threadId: String, nativeTurnId: String) = threadControlAction("Stop held turn unavailable.") { it.stopHeldTurn(threadId, nativeTurnId) }
    override suspend fun revertCheckpoint(threadId: String, restoreFiles: Boolean, turn: Int?, undo: Boolean) =
        threadControlAction("Checkpoint revert unavailable.") { it.revertCheckpoint(threadId, restoreFiles, turn, undo) }
    override suspend fun approveWorktreeScript(threadId: String, expectedRunId: String, expectedDigest: String) =
        threadControlAction("Worktree script approval unavailable.") { it.approveWorktreeScript(threadId, expectedRunId, expectedDigest) }
    override suspend fun resyncItem(environmentId: String?, subId: String, itemId: String) =
        threadControlAction("Item resync unavailable.") { it.resyncItem(environmentId, subId, itemId) }
    override suspend fun editQueuedInput(threadId: String, inputId: String, text: String, expectedQueueRevision: Long?) =
        threadControlAction("Queue edit unavailable.") { it.editQueuedInput(threadId, inputId, text, expectedQueueRevision) }
    override suspend fun resumeQueue(threadId: String, expectedQueueRevision: Long?) = threadControlAction("Queue resume unavailable.") { it.resumeQueue(threadId, expectedQueueRevision) }
    override suspend fun stopAgents(threadId: String, targets: List<StopAgentTargetSpec>) = threadControlAction("Stop agents unavailable.") { it.stopAgents(threadId, targets) }
    override suspend fun getTurnItem(threadId: String, itemId: String, runId: String?): CoreValueResult<JSONObject> =
        resolveThreadControlOps()?.getTurnItem(threadId, itemId, runId) ?: CoreValueResult.Failure(reason("Turn item lookup unavailable."), isUnavailable = true)
    override suspend fun setMachineInterest(environmentId: String?, machineNodeId: String, machineName: String, level: MachineInterestLevel) =
        threadControlAction("Machine interest unavailable.") { it.setMachineInterest(environmentId, machineNodeId, machineName, level) }

    // ThreadsTerminalClient, ThreadsListClient, FleetHubClient, Library, RemoteMachines, Memory, BotLibrary
    override val threadsTerminals: StateFlow<List<ThreadsTerminalSummary>> = gatedFlow(emptyList()) { (it as? ThreadsTerminalClient)?.threadsTerminals }
    override suspend fun loadThreadsTerminals() = optValue<ThreadsTerminalClient, List<ThreadsTerminalSummary>>("Terminals unavailable.") { it.loadThreadsTerminals() }
    override suspend fun closeTerminal(environmentId: String, threadId: String, terminalId: String) =
        optValue<ThreadsTerminalClient, TerminalSnapshot>("Terminals unavailable.") { it.closeTerminal(environmentId, threadId, terminalId) }
    override val threadsListMetadata: StateFlow<Map<String, ThreadListItemMetadata>> = gatedPassthroughStateFlow(emptyMap()) { (it as? ThreadsListClient)?.threadsListMetadata }
    override val pendingThreadDrafts: StateFlow<List<PendingThreadDraft>> = gatedFlow(emptyList()) { (it as? ThreadsListClient)?.pendingThreadDrafts }
    override val launchedThreads: StateFlow<si.goat.mobile.features.threads.launched.LaunchedThreadsClient?> = gatedFlow(null) { (it as? ThreadsListClient)?.launchedThreads }
    override val mainListFill: StateFlow<si.goat.mobile.features.threads.list.MainListFill> =
        gatedFlow(si.goat.mobile.features.threads.list.MainListFill()) { (it as? ThreadsListClient)?.mainListFill }
    override fun fillMore(groups: List<si.goat.mobile.core.ffi.RustFillGroupId>) { currentAs<ThreadsListClient>()?.fillMore(groups) }
    override fun retryFill() { currentAs<ThreadsListClient>()?.retryFill() }
    override val projectsVersion: StateFlow<Long> = gatedFlow(0L) { (it as? ThreadsListClient)?.projectsVersion }
    override fun currentLaunchPageSources() = currentAs<ThreadsListClient>()?.currentLaunchPageSources().orEmpty()
    override suspend fun loadThreadsIndexPage(request: ThreadsIndexPageRequest) = optValue<ThreadsListClient, ThreadsIndexPageResult>("Threads list unavailable.") { it.loadThreadsIndexPage(request) }
    override suspend fun markThreadsRead(threadIds: List<String>, visitedAtEpochMs: Long) = optAction<ThreadsListClient>("Threads list unavailable.") { it.markThreadsRead(threadIds, visitedAtEpochMs) }
    override suspend fun acknowledgeThreadWoke(threadId: String, visitedAtEpochMs: Long) = optAction<ThreadsListClient>("Threads list unavailable.") { it.acknowledgeThreadWoke(threadId, visitedAtEpochMs) }
    override suspend fun loadShellSummaryCounts() = optValue<ThreadsListClient, Map<String, ThreadsShellMachineCounts>>("Threads list unavailable.") { it.loadShellSummaryCounts() }
    override val fleetHubId: StateFlow<String?> = gatedLazyStateFlow(null) { (it as? FleetHubClient)?.fleetHubId }
    override suspend fun setFleetHub(id: String) = optAction<FleetHubClient>("Changing the main computer is unavailable.") { it.setFleetHub(id) }
    override val libraryProjects: StateFlow<List<LibraryProject>> = gatedLazyStateFlow(emptyList()) { (it as? GoatLibraryClient)?.libraryProjects }
    override val libraryPhoneCapabilities: StateFlow<Map<String, LibraryPhoneCapabilities>> = gatedFlow(emptyMap()) { (it as? GoatLibraryClient)?.libraryPhoneCapabilities }
    override val remoteMachines: StateFlow<Map<String, String>> = gatedLazyStateFlow(emptyMap()) { (it as? GoatRemoteMachinesSource)?.remoteMachines }

    override suspend fun memoryStatus(environmentId: String) = resolveAs<GoatMemoryClient>()?.memoryStatus(environmentId)
    override suspend fun memoryListFiles(environmentId: String) =
        (resolveAs<GoatMemoryClient>() ?: throw MemoryClientException(reason("Host memory unavailable."), "not_available")).memoryListFiles(environmentId)
    override suspend fun memoryReadFile(environmentId: String, path: String) =
        (resolveAs<GoatMemoryClient>() ?: throw MemoryClientException(reason("Host memory unavailable."), "not_available")).memoryReadFile(environmentId, path)
    override suspend fun listBotNotes(environmentId: String) =
        (resolveAs<GoatMemoryClient>() ?: throw BotNotesException("ChannelGatewayError", reason("Bot notes unavailable."))).listBotNotes(environmentId)
    override suspend fun listBotLibraryFiles(environmentId: String) =
        (resolveAs<GoatBotLibraryClient>() ?: throw IllegalStateException(reason("Bot library unavailable."))).listBotLibraryFiles(environmentId)
    override suspend fun readBotLibraryFile(environmentId: String, relativePath: String) =
        (resolveAs<GoatBotLibraryClient>() ?: throw IllegalStateException(reason("Bot library unavailable."))).readBotLibraryFile(environmentId, relativePath)
}
