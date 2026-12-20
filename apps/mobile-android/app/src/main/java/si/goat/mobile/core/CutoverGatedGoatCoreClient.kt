package si.goat.mobile.core

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flatMapLatest
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import si.goat.mobile.CutoverMigrationState
import si.goat.mobile.core.pairing.AccountSessionSnapshot
import si.goat.mobile.core.pairing.ConnectHubIntent
import si.goat.mobile.core.pairing.HubConnectResult
import si.goat.mobile.core.pairing.PairingConnectionsSnapshot
import si.goat.mobile.core.pairing.PairingHost
import si.goat.mobile.core.pairing.PenIdentityOutcome
import si.goat.mobile.core.pairing.PenMachinesSnapshot
import si.goat.mobile.core.pairing.PenPairingOutcome
import si.goat.mobile.core.pairing.PenPairingRequest
import si.goat.mobile.core.pairing.PenPairingView
import si.goat.mobile.core.pairing.PullRequestRouting
import si.goat.mobile.features.goatbotfull.GoatBotFullService
import si.goat.mobile.features.pullrequests.data.PullRequestCoreCalls
import si.goat.mobile.features.settingssuite.SettingsSuiteService
import java.util.concurrent.ConcurrentHashMap

/**
 * Fail-closed cutover gate wrapping the live [GoatCoreClient] (1:1 mirror of iOS
 * `CutoverGatedGoatCoreClient.swift`).
 *
 * Strictly prevents ANY SQLite open, Pen dial, or encrypted-secret read until startup
 * `expo-secure-store` cutover settles to [CutoverMigrationState.NoLegacyData] or
 * [CutoverMigrationState.Completed]. [underlyingProvider] is NEVER invoked while gated or on the
 * main thread.
 */
@OptIn(ExperimentalCoroutinesApi::class)
class CutoverGatedGoatCoreClient private constructor(
    override val penChannel: PenChannel,
    private val cutoverState: StateFlow<CutoverMigrationState>,
    private val underlyingProvider: () -> GoatCoreClient,
    private val scope: CoroutineScope,
    private val ioDispatcher: CoroutineDispatcher,
    private val preferencesStore: AppPreferencesStore?,
    private val resolvedClientFlow: MutableStateFlow<GoatCoreClient?>,
    private val delegates: CutoverGatedGoatCoreClientDelegates,
) : GoatCoreClient,
    GoatBotRosterClient,
    ThreadsTerminalClient by delegates,
    LiveTerminalStreamClient by delegates,
    PushRegistrationClient by delegates,
    ClientPresenceClient by delegates,
    OAuthCallbackClient by delegates,
    GitHostCalls by delegates,
    NotesHostCalls by delegates,
    MediaHostCalls by delegates,
    PullRequestCoreCalls by delegates,
    GoatRichContentHost by delegates,
    Wave12GCloudCoreCalls by delegates,
    ComposerAttachHostCalls by delegates,
    InboxQueueClient by delegates,
    ThreadsListActionsClient by delegates,
    ThreadsTerminalClient by delegates,
    ThreadsListClient by delegates,
    FleetHubClient by delegates,
    GoatLibraryClient by delegates,
    GoatMemoryClient by delegates,
    GoatBotLibraryClient by delegates,
    GoatRemoteMachinesSource by delegates,
    LiveViewHostRpc by delegates {

    constructor(
        penChannel: PenChannel,
        cutoverState: StateFlow<CutoverMigrationState>,
        underlyingProvider: () -> GoatCoreClient,
        scope: CoroutineScope = CoroutineScope(SupervisorJob() + Dispatchers.IO),
        ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
        preferencesStore: AppPreferencesStore? = null,
    ) : this(
        penChannel = penChannel,
        cutoverState = cutoverState,
        underlyingProvider = underlyingProvider,
        scope = scope,
        ioDispatcher = ioDispatcher,
        preferencesStore = preferencesStore,
        resolvedClientFlow = MutableStateFlow(null),
    )

    private constructor(
        penChannel: PenChannel,
        cutoverState: StateFlow<CutoverMigrationState>,
        underlyingProvider: () -> GoatCoreClient,
        scope: CoroutineScope,
        ioDispatcher: CoroutineDispatcher,
        preferencesStore: AppPreferencesStore?,
        resolvedClientFlow: MutableStateFlow<GoatCoreClient?>,
    ) : this(
        penChannel = penChannel,
        cutoverState = cutoverState,
        underlyingProvider = underlyingProvider,
        scope = scope,
        ioDispatcher = ioDispatcher,
        preferencesStore = preferencesStore,
        resolvedClientFlow = resolvedClientFlow,
        delegates = CutoverGatedGoatCoreClientDelegates(scope, cutoverState, resolvedClientFlow),
    )

    private val resolveMutex = Mutex()
    private val preferencesLock = Any()

    private val gatedPreferences = MutableStateFlow(preferencesStore?.load() ?: AppPreferences())

    init {
        delegates.resolveClient = ::resolveActiveClientOffMain
        delegates.gateMessage = ::gateReason
        scope.launch(ioDispatcher) {
            cutoverState.collect { state ->
                if (isCutoverAllowed(state) && resolvedClientFlow.value == null) {
                    resolveActiveClientOffMain()
                }
            }
        }
    }

    private fun isCutoverAllowed(state: CutoverMigrationState = cutoverState.value): Boolean =
        state is CutoverMigrationState.NoLegacyData || state is CutoverMigrationState.Completed

    /**
     * Forwards [GoatCoreClient.supportsNewTaskCatalog] from the already-resolved underlying client
     * once cutover is allowed; never invokes [underlyingProvider] or touches a store (N18-201).
     */
    override val supportsNewTaskCatalog: Boolean
        get() = if (isCutoverAllowed()) resolvedClientFlow.value?.supportsNewTaskCatalog == true else false

    private fun gateReason(state: CutoverMigrationState = cutoverState.value): String = when (state) {
        CutoverMigrationState.Pending,
        CutoverMigrationState.Running,
        -> "Waiting for secure storage cutover to complete."

        is CutoverMigrationState.Incomplete ->
            "Secure storage cutover is incomplete (${state.report.failures.size} failed keys). Retry cutover to continue."

        is CutoverMigrationState.Failed ->
            "Secure storage cutover failed (${state.errorCategory}). Retry cutover to continue."

        CutoverMigrationState.NoLegacyData,
        is CutoverMigrationState.Completed,
        -> ""
    }

    private fun gatedWorkspaceSnapshot(state: CutoverMigrationState): WorkspaceSnapshot =
        WorkspaceSnapshot(
            connectionState = CoreConnectionState.Unbound(gateReason(state)),
            activeEnvironmentName = null,
            accountInitial = "G",
            needsYouCount = 0,
            bots = emptyList(),
            threads = emptyList(),
            inboxItems = emptyList(),
            librarySections = emptyList(),
            hosts = emptyList(),
            cacheSummary = ClientCacheSummary(),
            isOffline = false,
            isLoading = state is CutoverMigrationState.Pending || state is CutoverMigrationState.Running,
        )

    override val pairingHost: PairingHost = object : PairingHost {
        override val connections: StateFlow<PairingConnectionsSnapshot> =
            combine(cutoverState, resolvedClientFlow) { state, client -> state to client }
                .flatMapLatest { (state, client) ->
                    if (isCutoverAllowed(state) && client != null) client.pairingHost.connections
                    else flowOf(PairingConnectionsSnapshot(attached = false, loaded = false))
                }
                .stateIn(scope, SharingStarted.Eagerly, PairingConnectionsSnapshot(attached = false, loaded = false))

        override val accountSession: StateFlow<AccountSessionSnapshot> =
            combine(cutoverState, resolvedClientFlow) { state, client -> state to client }
                .flatMapLatest { (state, client) ->
                    if (isCutoverAllowed(state) && client != null) client.pairingHost.accountSession
                    else flowOf(AccountSessionSnapshot())
                }
                .stateIn(scope, SharingStarted.Eagerly, AccountSessionSnapshot())

        override suspend fun connectHub(pairingUrl: String, routeFor: String?, preferRoute: Boolean): HubConnectResult =
            resolveActiveClientOffMain()?.pairingHost?.connectHub(pairingUrl, routeFor, preferRoute)
                ?: HubConnectResult.Failed(gateReason().ifBlank { PairingHost.NOT_ATTACHED }, diagnosis = null)

        override suspend fun rememberHub(intent: ConnectHubIntent, environmentId: String): CoreActionResult =
            gatedAction { it.pairingHost.rememberHub(intent, environmentId) }

        override suspend fun hubDependentsNotice(environmentId: String, hubLabel: String): String? =
            resolveActiveClientOffMain()?.pairingHost?.hubDependentsNotice(environmentId, hubLabel)

        override suspend fun removeEnvironment(environmentId: String): CoreActionResult =
            gatedAction { it.pairingHost.removeEnvironment(environmentId) }

        override suspend fun runPenPairing(request: PenPairingRequest, onView: (PenPairingView) -> Unit): PenPairingOutcome =
            resolveActiveClientOffMain()?.pairingHost?.runPenPairing(request, onView)
                ?: PenPairingOutcome.Failed(gateReason().ifBlank { PairingHost.NOT_ATTACHED })

        override suspend fun awaitPenIdentity(): PenIdentityOutcome =
            resolveActiveClientOffMain()?.pairingHost?.awaitPenIdentity() ?: PenIdentityOutcome.PENDING

        override suspend fun cancelPenPairing(discardPending: Boolean) {
            resolveActiveClientOffMain()?.pairingHost?.cancelPenPairing(discardPending)
        }

        override suspend fun discardPendingPen(nodeId: String?) {
            resolveActiveClientOffMain()?.pairingHost?.discardPendingPen(nodeId)
        }

        override suspend fun verifyPenRoute(routeFor: String, payload: String?, resumeNodeId: String?): String? =
            resolveActiveClientOffMain()?.pairingHost?.verifyPenRoute(routeFor, payload, resumeNodeId)
                ?: gateReason().ifBlank { PairingHost.NOT_ATTACHED }

        override suspend fun inspectPenInvite(payload: String): String? {
            // Cold-start `goat2-native-dev://pair?pen=...` links invoke `inspectPenInvite` once
            // while startup secure-storage cutover is still `Pending`/`Running`. Suspend until
            // cutover settles (fail-closed on `Incomplete`/`Failed`) so `IncomingPenLinkCard`
            // does not falsely lock to "Invalid pairing link".
            val settled = cutoverState.first {
                it !is CutoverMigrationState.Pending && it !is CutoverMigrationState.Running
            }
            if (!isCutoverAllowed(settled)) return null
            return resolveActiveClientOffMain()?.pairingHost?.inspectPenInvite(payload)
        }

        override suspend fun listPenMachines(): CoreValueResult<PenMachinesSnapshot> =
            gatedValue { it.pairingHost.listPenMachines() }

        override suspend fun recoverPenIdentities(): CoreActionResult =
            gatedAction { it.pairingHost.recoverPenIdentities() }

        override suspend fun reconnectEnvironment(environmentId: String): CoreActionResult =
            gatedAction { it.pairingHost.reconnectEnvironment(environmentId) }

        override suspend fun setEnvironmentEnabled(environmentId: String, enabled: Boolean): CoreActionResult =
            gatedAction { it.pairingHost.setEnvironmentEnabled(environmentId, enabled) }

        override suspend fun updateEnvironment(environmentId: String, label: String, url: String): CoreActionResult =
            gatedAction { it.pairingHost.updateEnvironment(environmentId, label, url) }

        override suspend fun setPullRequestRouting(environmentId: String, routing: PullRequestRouting): CoreActionResult =
            gatedAction { it.pairingHost.setPullRequestRouting(environmentId, routing) }

        override suspend fun beginAccountSignIn(): CoreActionResult =
            gatedAction { it.pairingHost.beginAccountSignIn() }

        override suspend fun continueAccountSignIn(): CoreActionResult =
            gatedAction { it.pairingHost.continueAccountSignIn() }

        override suspend fun cancelAccountSignIn(): CoreActionResult =
            gatedAction { it.pairingHost.cancelAccountSignIn() }

        override suspend fun connectAccountMachine(nodeId: String): CoreActionResult =
            gatedAction { it.pairingHost.connectAccountMachine(nodeId) }

        override suspend fun signOutAccount(): CoreActionResult =
            gatedAction { it.pairingHost.signOutAccount() }
    }

    override val workspace: StateFlow<WorkspaceSnapshot> = combine(cutoverState, resolvedClientFlow) { state, client ->
        state to client
    }
        .flatMapLatest { (state, client) ->
            if (isCutoverAllowed(state) && client != null) {
                client.workspace
            } else {
                flowOf(gatedWorkspaceSnapshot(state))
            }
        }
        .stateIn(
            scope = scope,
            started = SharingStarted.Eagerly,
            // Never invoke underlyingProvider() synchronously on the caller/main thread.
            initialValue = gatedWorkspaceSnapshot(cutoverState.value),
        )

    override val pairingState: StateFlow<PairingState> = combine(cutoverState, resolvedClientFlow) { state, client ->
        state to client
    }
        .flatMapLatest { (state, client) ->
            if (isCutoverAllowed(state) && client != null) {
                client.pairingState
            } else {
                flowOf(PairingState.Unbound(gateReason(state)))
            }
        }
        .stateIn(
            scope = scope,
            started = SharingStarted.Eagerly,
            initialValue = PairingState.Unbound(gateReason()),
        )

    override val preferences: StateFlow<AppPreferences> = combine(cutoverState, resolvedClientFlow) { state, client ->
        state to client
    }
        .flatMapLatest { (state, client) ->
            if (isCutoverAllowed(state) && client != null) {
                client.preferences
            } else {
                gatedPreferences
            }
        }
        .stateIn(
            scope = scope,
            started = SharingStarted.Eagerly,
            initialValue = gatedPreferences.value,
        )

    private val observedThreadFlows = ConcurrentHashMap<String, StateFlow<ThreadDetailSnapshot?>>()
    private val observedDeltaFlows = ConcurrentHashMap<String, StateFlow<String>>()

    private suspend fun resolveActiveClientOffMain(): GoatCoreClient? {
        if (!isCutoverAllowed()) return null
        resolvedClientFlow.value?.let { return it }
        return resolveMutex.withLock {
            if (!isCutoverAllowed()) return@withLock null
            resolvedClientFlow.value?.let { return@withLock it }
            withContext(ioDispatcher) { underlyingProvider() }.also { resolved ->
                resolvedClientFlow.value = resolved
            }
        }
    }

    override fun threadKey(environmentId: String, threadId: String): String =
        HostScopedThreadId.format(environmentId, HostScopedThreadId.parse(threadId).threadId)

    override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> =
        observedThreadFlows.computeIfAbsent(threadId) { id ->
            combine(cutoverState, resolvedClientFlow) { state, client -> state to client }
                .flatMapLatest { (state, client) ->
                    if (isCutoverAllowed(state) && client != null) {
                        client.observeThread(id)
                    } else {
                        flowOf(null)
                    }
                }
                .stateIn(
                    scope = scope,
                    started = SharingStarted.WhileSubscribed(5_000L),
                    initialValue = null,
                )
        }

    override fun observeStreamingDelta(threadId: String): StateFlow<String> =
        observedDeltaFlows.computeIfAbsent(threadId) { id ->
            combine(cutoverState, resolvedClientFlow) { state, client -> state to client }
                .flatMapLatest { (state, client) ->
                    if (isCutoverAllowed(state) && client != null) {
                        client.observeStreamingDelta(id)
                    } else {
                        flowOf("")
                    }
                }
                .stateIn(
                    scope = scope,
                    started = SharingStarted.WhileSubscribed(5_000L),
                    initialValue = "",
                )
        }

    private suspend inline fun gatedAction(block: (GoatCoreClient) -> CoreActionResult): CoreActionResult {
        val client = resolveActiveClientOffMain() ?: return CoreActionResult.Unavailable(gateReason())
        return block(client)
    }

    private suspend inline fun gatedPair(
        block: (GoatCoreClient) -> Pair<CoreActionResult, String?>,
    ): Pair<CoreActionResult, String?> {
        val client = resolveActiveClientOffMain() ?: return CoreActionResult.Unavailable(gateReason()) to null
        return block(client)
    }

    private suspend inline fun <T> gatedValue(
        block: (GoatCoreClient) -> CoreValueResult<T>,
    ): CoreValueResult<T> {
        val client = resolveActiveClientOffMain()
            ?: return CoreValueResult.Failure(gateReason(), isUnavailable = true)
        return block(client)
    }

    private val roster get() = if (isCutoverAllowed()) resolvedClientFlow.value as? GoatBotRosterClient else null
    private fun rosterReason() = gateReason().ifBlank { "Bots unavailable." }
    override val botRoster = combine(cutoverState, resolvedClientFlow) { state, client ->
        if (isCutoverAllowed(state)) client as? GoatBotRosterClient else null
    }.flatMapLatest { it?.botRoster ?: flowOf(BotRosterSnapshot()) }
        .stateIn(scope, SharingStarted.Eagerly, BotRosterSnapshot())
    override fun selectBotRosterMachine(id: String?) =
        roster?.selectBotRosterMachine(id) ?: CoreActionResult.Unavailable(rosterReason())
    override fun botCreationAvailability(id: String) =
        roster?.botCreationAvailability(id) ?: BotCreationAvailability(false, rosterReason())
    override fun botCreationCapabilities(environmentId: String) =
        roster?.botCreationCapabilities(environmentId) ?: BotCreationCapabilities()
    override fun botCreationModels(environmentId: String) = roster?.botCreationModels(environmentId).orEmpty()
    override suspend fun retryBotRoster() = roster?.retryBotRoster() ?: CoreActionResult.Unavailable(rosterReason())
    override suspend fun createBot(environmentId: String, name: String, purpose: String, avatar: String, requestId: String) =
        roster?.createBot(environmentId, name, purpose, avatar, requestId) ?: CoreValueResult.Failure(rosterReason(), true)
    override suspend fun createBotWithProfile(environmentId: String, profile: BotCreationProfile, requestId: String) =
        roster?.createBotWithProfile(environmentId, profile, requestId) ?: CoreValueResult.Failure(rosterReason(), true)
    override suspend fun botAvatarImage(environmentId: String, url: String) =
        checkNotNull(roster) { rosterReason() }.botAvatarImage(environmentId, url)
    override suspend fun generateBotAvatar(environmentId: String, prompt: String) =
        checkNotNull(roster) { rosterReason() }.generateBotAvatar(environmentId, prompt)
    override suspend fun uploadBotAvatar(environmentId: String, bytes: ByteArray, mimeType: String) =
        checkNotNull(roster) { rosterReason() }.uploadBotAvatar(environmentId, bytes, mimeType)

    override suspend fun refreshWorkspace() = gatedAction { it.refreshWorkspace() }
    override suspend fun submitPairingLink(rawLink: String) = gatedAction { it.submitPairingLink(rawLink) }
    override suspend fun switchActiveHost(hostId: String) = gatedAction { it.switchActiveHost(hostId) }
    override suspend fun reconnectActiveHost() = gatedAction { it.reconnectActiveHost() }
    override suspend fun disconnectHost(hostId: String) = gatedAction { it.disconnectHost(hostId) }
    override suspend fun removeHost(hostId: String) = gatedAction { it.removeHost(hostId) }
    override suspend fun createThread(title: String?, botId: String?) =
        gatedPair { it.createThread(title, botId) }
    override suspend fun toggleThreadPin(threadId: String) = gatedAction { it.toggleThreadPin(threadId) }
    override suspend fun setThreadArchived(threadId: String, archived: Boolean) =
        gatedAction { it.setThreadArchived(threadId, archived) }
    override suspend fun loadMoreThreads() = gatedAction { it.loadMoreThreads() }
    override suspend fun respondToInboxItem(itemId: String, approve: Boolean) =
        gatedAction { it.respondToInboxItem(itemId, approve) }
    override suspend fun answerInboxQuestion(itemId: String, answer: String) =
        gatedAction { it.answerInboxQuestion(itemId, answer) }
    override suspend fun snoozeInboxItem(itemId: String, durationLabel: String) =
        gatedAction { it.snoozeInboxItem(itemId, durationLabel) }
    override suspend fun unsnoozeInboxItem(itemId: String) = gatedAction { it.unsnoozeInboxItem(itemId) }
    override suspend fun markInboxItemRead(itemId: String) = gatedAction { it.markInboxItemRead(itemId) }
    override suspend fun markAllInboxRead() = gatedAction { it.markAllInboxRead() }
    override suspend fun sendMessage(threadId: String, text: String) =
        gatedAction { it.sendMessage(threadId, text) }
    override suspend fun sendMessageWithOptions(
        threadId: String,
        text: String,
        selection: ComposerSelection,
        attachments: List<ComposerAttachment>,
    ) = gatedAction { it.sendMessageWithOptions(threadId, text, selection, attachments) }
    override suspend fun stopThreadRun(threadId: String) = gatedAction { it.stopThreadRun(threadId) }
    override suspend fun updateComposerSelection(threadId: String, selection: ComposerSelection) =
        gatedAction { it.updateComposerSelection(threadId, selection) }
    override suspend fun respondToApproval(threadId: String, requestId: String, decision: ProviderApprovalDecision) =
        gatedAction { it.respondToApproval(threadId, requestId, decision) }
    override suspend fun submitUserInput(threadId: String, requestId: String, answers: Map<String, List<String>>) =
        gatedAction { it.submitUserInput(threadId, requestId, answers) }
    override suspend fun submitUserInputWithAttachments(threadId: String, requestId: String, answers: Map<String, List<String>>, attachmentsByQuestionId: Map<String, List<ComposerAttachment>>) =
        gatedAction { it.submitUserInputWithAttachments(threadId, requestId, answers, attachmentsByQuestionId) }
    override suspend fun dismissUserInput(threadId: String, requestId: String) =
        gatedAction { it.dismissUserInput(threadId, requestId) }
    override suspend fun respondToInlineApproval(threadId: String, approvalId: String, approve: Boolean) =
        gatedAction { it.respondToInlineApproval(threadId, approvalId, approve) }
    override suspend fun answerInlineAsk(
        threadId: String,
        askId: String,
        answer: String,
        attachments: List<ComposerAttachment>,
    ) = gatedAction { it.answerInlineAsk(threadId, askId, answer, attachments) }
    override suspend fun dismissInlineAsk(threadId: String, askId: String) =
        gatedAction { it.dismissInlineAsk(threadId, askId) }
    override suspend fun loadOlderThreadHistory(threadId: String) =
        gatedAction { it.loadOlderThreadHistory(threadId) }
    override suspend fun retryOutboxItem(threadId: String, outboxId: String) =
        gatedAction { it.retryOutboxItem(threadId, outboxId) }
    override suspend fun cancelOutboxItem(threadId: String, outboxId: String) =
        gatedAction { it.cancelOutboxItem(threadId, outboxId) }
    override suspend fun clearThreadUnreadBelow(threadId: String) =
        gatedAction { it.clearThreadUnreadBelow(threadId) }

    private fun updateGatedPreferences(transform: (AppPreferences) -> AppPreferences) {
        synchronized(preferencesLock) {
            val next = transform(gatedPreferences.value)
            gatedPreferences.value = next
            preferencesStore?.save(next)
        }
    }

    override suspend fun updateAppTheme(mode: AppThemeMode): CoreActionResult {
        updateGatedPreferences { it.copy(themeMode = mode) }
        return resolveActiveClientOffMain()?.updateAppTheme(mode) ?: CoreActionResult.Accepted
    }

    override suspend fun setThemeId(themeId: String): CoreActionResult {
        updateGatedPreferences { it.withThemeId(themeId) }
        return resolveActiveClientOffMain()?.setThemeId(themeId) ?: CoreActionResult.Accepted
    }

    override suspend fun setThemeIdForAppearance(darkTheme: Boolean, themeId: String): CoreActionResult {
        updateGatedPreferences { it.withThemeIdForAppearance(darkTheme, themeId) }
        return resolveActiveClientOffMain()?.setThemeIdForAppearance(darkTheme, themeId) ?: CoreActionResult.Accepted
    }

    override suspend fun setDynamicColorEnabled(enabled: Boolean): CoreActionResult {
        updateGatedPreferences { it.withDynamicColorEnabled(enabled) }
        return resolveActiveClientOffMain()?.setDynamicColorEnabled(enabled) ?: CoreActionResult.Accepted
    }

    override suspend fun setNotificationPrivacy(mode: NotificationPrivacyMode): CoreActionResult {
        updateGatedPreferences { it.copy(notificationPrivacy = mode) }
        return resolveActiveClientOffMain()?.setNotificationPrivacy(mode) ?: CoreActionResult.Accepted
    }

    override suspend fun clearVolatileCache() = gatedAction { it.clearVolatileCache() }

    override suspend fun loadDiffSnapshot(threadId: String?, scope: DiffScope) =
        gatedValue { it.loadDiffSnapshot(threadId, scope) }
    override suspend fun loadDiffFile(threadId: String?, scope: DiffScope, path: String) =
        gatedValue { it.loadDiffFile(threadId, scope, path) }
    override suspend fun toggleDiffFileReviewed(threadId: String?, scope: DiffScope, path: String) =
        gatedValue { it.toggleDiffFileReviewed(threadId, scope, path) }
    override suspend fun loadDiffReviewComments(threadId: String?, path: String) =
        gatedValue { it.loadDiffReviewComments(threadId, path) }
    override suspend fun loadFilesSnapshot(threadId: String?, dirPath: String) =
        gatedValue { it.loadFilesSnapshot(threadId, dirPath) }
    override suspend fun setDirectoryExpanded(threadId: String?, dirPath: String, expanded: Boolean) =
        gatedValue { it.setDirectoryExpanded(threadId, dirPath, expanded) }
    override suspend fun loadFilePreview(threadId: String?, path: String, startLine: Int, endLine: Int) =
        gatedValue { it.loadFilePreview(threadId, path, startLine, endLine) }
    override suspend fun searchFiles(threadId: String?, query: String, limit: Int) =
        gatedValue { it.searchFiles(threadId, query, limit) }
    override suspend fun invalidateFilePath(threadId: String?, path: String) =
        gatedValue { it.invalidateFilePath(threadId, path) }
    override suspend fun loadTerminalSnapshot(threadId: String?) =
        gatedValue { it.loadTerminalSnapshot(threadId) }
    override suspend fun selectTerminalSession(sessionId: String) =
        gatedValue { it.selectTerminalSession(sessionId) }
    override suspend fun createTerminalSession(threadId: String?, cwd: String?, title: String?) =
        gatedValue { it.createTerminalSession(threadId, cwd, title) }
    override suspend fun sendTerminalInput(sessionId: String, input: String) =
        gatedValue { it.sendTerminalInput(sessionId, input) }
    override suspend fun clearTerminalScrollback(sessionId: String) =
        gatedValue { it.clearTerminalScrollback(sessionId) }
    override suspend fun reconnectTerminalSession(sessionId: String) =
        gatedValue { it.reconnectTerminalSession(sessionId) }
    override suspend fun closeTerminalSession(sessionId: String) =
        gatedValue { it.closeTerminalSession(sessionId) }
    override suspend fun loadPullRequests(filter: PrFilter) =
        gatedValue { it.loadPullRequests(filter) }
    override suspend fun loadPullRequestDetail(prId: String) =
        gatedValue { it.loadPullRequestDetail(prId) }
    override suspend fun setPullRequestWatched(prId: String, watched: Boolean) =
        gatedValue { it.setPullRequestWatched(prId, watched) }
    override suspend fun performPullRequestAction(prId: String, action: PrActionKind) =
        gatedValue { it.performPullRequestAction(prId, action) }

    override suspend fun loadUsageSummary(
        window: UsageWindowRequest,
        environmentIds: Set<String>?,
        refresh: Boolean,
    ): CoreValueResult<UsageSnapshotData> = gatedValue { it.loadUsageSummary(window, environmentIds, refresh) }

    override suspend fun refreshUsageLimits(
        environmentIds: Set<String>?,
    ): CoreValueResult<UsageSnapshotData> = gatedValue { it.refreshUsageLimits(environmentIds) }

    override suspend fun loadScopedUsageLedger(target: UsageScopedTarget, refresh: Boolean): CoreValueResult<ScopedUsageLedgerData> =
        gatedValue { it.loadScopedUsageLedger(target, refresh) }

    override suspend fun consumeUsageResetCredit(environmentId: String, accountId: String, creditId: String?): CoreValueResult<UsageResetCreditOutcome> =
        gatedValue { it.consumeUsageResetCredit(environmentId, accountId, creditId) }

    override suspend fun enableCursorKeychainUsage(environmentId: String): CoreActionResult =
        gatedAction { it.enableCursorKeychainUsage(environmentId) }

    override suspend fun loadFleetUsageSnapshot(): CoreValueResult<UsageFleetOverview> =
        gatedValue { it.loadFleetUsageSnapshot() }

    override val newTaskCatalog: StateFlow<NewTaskCatalog> get() = delegates.newTaskCatalog
    override suspend fun loadNewTaskModels(environmentId: String, projectId: String) = gatedValue { it.loadNewTaskModels(environmentId, projectId) }
    override suspend fun loadNewTaskBranches(environmentId: String, projectId: String, query: String, cursor: String?) = gatedValue { it.loadNewTaskBranches(environmentId, projectId, query, cursor) }
    override suspend fun checkoutNewTaskBranch(environmentId: String, projectId: String, branch: String) = gatedValue { it.checkoutNewTaskBranch(environmentId, projectId, branch) }
    override suspend fun startNewTask(request: NewTaskStartRequest) = gatedValue { it.startNewTask(request) }
    override suspend fun rememberNewTaskProject(ref: NewTaskProjectRef) = gatedAction { it.rememberNewTaskProject(ref) }
    override suspend fun findPullRequestThread(environmentId: String, projectId: String, repository: String, number: Int) = gatedValue { it.findPullRequestThread(environmentId, projectId, repository, number) }
    override suspend fun loadPullRequestHead(environmentId: String, projectId: String, repository: String, number: Int) = gatedValue { it.loadPullRequestHead(environmentId, projectId, repository, number) }
    override suspend fun prepareFleetStartAttachments(transportEnvironmentId: String, requestId: String, attachments: List<ComposerAttachment>) = gatedValue { it.prepareFleetStartAttachments(transportEnvironmentId, requestId, attachments) }
    override suspend fun startFleetThread(request: NewTaskFleetStartRequest): NewTaskFleetStartResult =
        resolveActiveClientOffMain()?.startFleetThread(request) ?: NewTaskFleetStartResult.Refused(gateReason())
    override suspend fun reconnectNewTaskEnvironment(environmentId: String) = gatedAction { it.reconnectNewTaskEnvironment(environmentId) }
    override suspend fun openNewTaskFleetMachine(transportEnvironmentId: String, machineEnvironmentId: String) = gatedValue { it.openNewTaskFleetMachine(transportEnvironmentId, machineEnvironmentId) }
    override suspend fun rememberNewTaskExecutionMachine(hostEnvironmentId: String, machineEnvironmentId: String) = gatedAction { it.rememberNewTaskExecutionMachine(hostEnvironmentId, machineEnvironmentId) }

    override val settingsSuite: SettingsSuiteService get() = delegates.settingsSuite
    override fun goatBotFull(botId: String?, rosterEnvironmentId: String?): GoatBotFullService = delegates.goatBotFull(botId, rosterEnvironmentId)

    override suspend fun loadPaletteProjects() = gatedValue { it.loadPaletteProjects() }
    override suspend fun searchThreadMessages(environmentIds: List<String>, query: String) = gatedValue { it.searchThreadMessages(environmentIds, query) }
    override suspend fun hostMemoryAvailable(environmentId: String) = gatedValue { it.hostMemoryAvailable(environmentId) }

    override suspend fun forkThreadFromMessage(threadId: String, messageId: String) = gatedPair { it.forkThreadFromMessage(threadId, messageId) }
}
