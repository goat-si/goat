package si.goat.mobile.core.rpc

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.flowOf
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.features.pairing.pairing.AccountSessionSnapshot
import si.goat.mobile.features.pairing.pairing.ConnectHubIntent
import si.goat.mobile.features.pairing.pairing.HubConnectResult
import si.goat.mobile.features.pairing.pairing.PairingConnectionsSnapshot
import si.goat.mobile.features.pairing.pairing.PairingHost
import si.goat.mobile.features.pairing.pairing.PenIdentityOutcome
import si.goat.mobile.features.pairing.pairing.PenPairingOutcome
import si.goat.mobile.features.pairing.pairing.PenPairingRequest
import si.goat.mobile.features.pairing.pairing.PenPairingView
import si.goat.mobile.features.pairing.pairing.PullRequestRouting
import si.goat.mobile.features.artifacts.ArtifactParityHost
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.prs.data.PullRequestCoreCalls
import si.goat.mobile.features.settings.SettingsSuiteService
import java.util.concurrent.ConcurrentHashMap
import java.util.UUID
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.storage.AppPreferencesStore
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.core.auth.ClientCacheSummary
import si.goat.mobile.core.push.ClientPresenceClient
import si.goat.mobile.features.threads.ComposerAttachHostCalls
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.core.ffi.PenOpenSocketRequest
import si.goat.mobile.core.ffi.UniFFINativeClientBridge
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.FleetHubClient
import si.goat.mobile.features.git.GitHostCalls
import si.goat.mobile.features.bots.GoatBotLibraryClient
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.library.GoatLibraryClient
import si.goat.mobile.features.library.GoatMemoryClient
import si.goat.mobile.features.library.GoatRemoteMachinesSource
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.devtools.LiveTerminalStreamClient
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.core.media.MediaHostCalls
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskFleetStartRequest
import si.goat.mobile.core.models.NewTaskFleetStartResult
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskStartRequest
import si.goat.mobile.features.notes.NotesHostCalls
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.core.auth.OAuthCallbackClient
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.devtools.PrActionKind
import si.goat.mobile.features.devtools.PrFilter
import si.goat.mobile.core.push.PushRegistrationClient
import si.goat.mobile.features.threads.ThreadControlOperationsClient
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadRequestCalls
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.ThreadsTerminalClient
import si.goat.mobile.features.usage.UsageScopedTarget
import si.goat.mobile.features.usage.UsageWindowRequest
import si.goat.mobile.core.auth.Wave12GCloudCoreCalls
import si.goat.mobile.core.models.WorkspaceSnapshot

/**
 * A [GoatCoreClient] that forwards to another one. The app binds a chain of these around the live client, so code that
 * needs the live client asks [unwrapLiveCoreClient] instead of testing for a concrete class: every new wrapper
 * implements this and keeps working.
 */
internal interface GoatCoreClientWrapper {
    /** The client this one forwards to, or null while startup still gates it. */
    val wrappedCoreClient: GoatCoreClient?
}

/** The live client behind any wrappers; null for demo and unbound clients, and while startup still gates it. */
internal tailrec fun GoatCoreClient.unwrapLiveCoreClient(): LiveGoatCoreClient? {
    if (this is LiveGoatCoreClient) return this
    val inner = (this as? GoatCoreClientWrapper)?.wrappedCoreClient ?: return null
    return inner.unwrapLiveCoreClient()
}

/**
 * Awaits startup cutover settlement when wrapped by [CutoverGatedGoatCoreClient] and returns the
 * live client behind any wrappers, or `null` (fail-closed) if cutover fails/is incomplete or the
 * client is not live-backed.
 */
internal suspend fun GoatCoreClient.awaitLiveCoreClient(): LiveGoatCoreClient? {
    var current: GoatCoreClient = this
    while (true) {
        if (current is LiveGoatCoreClient) return current
        current = when (current) {
            is CutoverGatedGoatCoreClient -> current.awaitResolvedClient() ?: return null
            is GoatCoreClientWrapper -> current.wrappedCoreClient ?: return null
            else -> return null
        }
    }
}

/** Whether this client serves a paired host. Already true while startup gates it, so callers may cache the answer. */
internal fun GoatCoreClient.isLiveBacked(): Boolean = this is LiveGoatCoreClient || this is GoatCoreClientWrapper

/** The Rust Pen transport that the live client's sockets share, or null without the native bridge. */
internal val LiveGoatCoreClient.rawPenTransport: Any?
    get() = (runtime.bridge as? UniFFINativeClientBridge)?.penTransport

/**
 * Dial options for one more Pen socket to the connected host [environmentId] (live voice, device video), next to its
 * main socket. Null when that host is not directly connected. Reads the phone key, so call it off the main thread.
 * Mirrors iOS `LiveGoatCoreClient+Voice.swift` `openLiveVoiceV2Socket`.
 */
internal fun LiveGoatCoreClient.sidePenSocketRequest(environmentId: String, wsPath: String, purpose: String): PenOpenSocketRequest? {
    val envId = environmentId.trim().ifEmpty { return null }
    if (runtime.resolveAttachedSocket(envId) == null) return null
    val host = runtime.hostLookup(envId) ?: return null
    val identity = phoneIdentityFor(host)
    val fallbackRelays = runCatching { runtime.bridge.compiledRelays() }.getOrElse { penChannel.compiledDefaultRelays() }
    return PenOpenSocketRequest(
        socketId = "$purpose-${UUID.randomUUID()}",
        generation = 1L,
        nodeId = host.nodeId,
        remoteNoisePubB64 = host.remoteNoisePubB64,
        localNoiseKeyB64 = identity.noiseKeyB64,
        localSignKeyB64 = "",
        relays = MobileWireFfi.resolvePenRelays(host.relays, host.direct, fallbackRelays),
        fallbackRelays = if (host.direct.isNotEmpty() && host.relays.isEmpty()) emptyList() else fallbackRelays,
        direct = host.direct,
        service = LiveGoatCoreClientPairing.PEN_SERVICE_NAME,
        wsPath = wsPath,
    )
}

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
    private val scope: CoroutineScope,
    private val ioDispatcher: CoroutineDispatcher,
    private val preferencesStore: AppPreferencesStore?,
    private val resolvedClientFlow: MutableStateFlow<GoatCoreClient?>,
    private val resolver: suspend () -> GoatCoreClient?,
    private val delegates: CutoverGatedGoatCoreClientDelegates,
) : GoatCoreClient,
    GoatCoreClientWrapper,
    si.goat.mobile.features.threads.detail.ThreadResendActionsClient,
    ThreadRequestCalls by delegates,
    GitHostCalls by delegates,
    NotesHostCalls by delegates,
    MediaHostCalls by delegates,
    PullRequestCoreCalls by delegates,
    GoatRichContentHost by delegates,
    ArtifactParityHost by delegates,
    Wave12GCloudCoreCalls by delegates,
    ComposerAttachHostCalls by delegates,
    GoatBotRosterClient by delegates,
    ThreadsTerminalClient by delegates,
    LiveTerminalStreamClient by delegates,
    PushRegistrationClient by delegates,
    ClientPresenceClient by delegates,
    OAuthCallbackClient by delegates,
    InboxQueueClient by delegates,
    ThreadsListActionsClient by delegates,
    ThreadExtendedActionsClient by delegates,
    ThreadControlOperationsClient by delegates,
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
        scope = scope,
        ioDispatcher = ioDispatcher,
        preferencesStore = preferencesStore,
        resolvedClientFlow = MutableStateFlow(null),
        resolver = createResolver(cutoverState, underlyingProvider, ioDispatcher),
    )

    private constructor(
        penChannel: PenChannel,
        cutoverState: StateFlow<CutoverMigrationState>,
        scope: CoroutineScope,
        ioDispatcher: CoroutineDispatcher,
        preferencesStore: AppPreferencesStore?,
        resolvedClientFlow: MutableStateFlow<GoatCoreClient?>,
        resolver: suspend (MutableStateFlow<GoatCoreClient?>) -> GoatCoreClient?,
    ) : this(
        penChannel = penChannel,
        cutoverState = cutoverState,
        scope = scope,
        ioDispatcher = ioDispatcher,
        preferencesStore = preferencesStore,
        resolvedClientFlow = resolvedClientFlow,
        resolver = { resolver(resolvedClientFlow) },
        delegates = CutoverGatedGoatCoreClientDelegates(
            scope = scope,
            cutoverState = cutoverState,
            resolvedClientFlow = resolvedClientFlow,
            resolveClient = { resolver(resolvedClientFlow) },
            gateMessage = { gateReasonFor(cutoverState.value) },
        ),
    )

    private val preferencesLock = Any()
    private var preferencesHydrated = preferencesStore == null
    private val gatedPreferences = MutableStateFlow(AppPreferences())
    private val observedThreadFlows = ConcurrentHashMap<String, StateFlow<ThreadDetailSnapshot?>>()
    private val observedDeltaFlows = ConcurrentHashMap<String, StateFlow<String>>()

    init {
        preferencesStore?.let { store ->
            scope.launch(ioDispatcher) {
                val loaded = runCatching { store.load() }.getOrNull() ?: return@launch
                synchronized(preferencesLock) {
                    if (!preferencesHydrated) {
                        gatedPreferences.value = loaded
                        preferencesHydrated = true
                    }
                }
            }
        }
        scope.launch(ioDispatcher) {
            cutoverState.collect { state ->
                if (isCutoverAllowed(state) && resolvedClientFlow.value == null) {
                    resolver()
                }
            }
        }
    }

    private fun gateReason(state: CutoverMigrationState = cutoverState.value): String = gateReasonFor(state)

    override val wrappedCoreClient: GoatCoreClient?
        get() = if (isCutoverAllowed(cutoverState.value)) resolvedClientFlow.value else null

    /**
     * Suspends until startup cutover leaves [CutoverMigrationState.Pending]/[CutoverMigrationState.Running]
     * and returns the resolved underlying client when cutover allows startup, or `null` (fail-closed)
     * when cutover ends in [CutoverMigrationState.Incomplete] or [CutoverMigrationState.Failed].
     */
    internal suspend fun awaitResolvedClient(): GoatCoreClient? {
        val settled = cutoverState.first {
            it !is CutoverMigrationState.Pending && it !is CutoverMigrationState.Running
        }
        return if (isCutoverAllowed(settled)) resolver() else null
    }

    /**
     * Forwards [GoatCoreClient.supportsNewTaskCatalog] from the already-resolved underlying client
     * once cutover is allowed; never invokes [underlyingProvider] or touches a store (N18-201).
     */
    override val supportsNewTaskCatalog: Boolean
        get() = if (isCutoverAllowed(cutoverState.value)) resolvedClientFlow.value?.supportsNewTaskCatalog == true else false

    private fun gatedWorkspaceSnapshot(state: CutoverMigrationState) = WorkspaceSnapshot(
        connectionState = CoreConnectionState.Unbound(gateReason(state)),
        activeEnvironmentName = null, accountInitial = "G", needsYouCount = 0,
        bots = emptyList(), threads = emptyList(), inboxItems = emptyList(), librarySections = emptyList(), hosts = emptyList(),
        cacheSummary = ClientCacheSummary(), isOffline = false,
        isLoading = state is CutoverMigrationState.Pending || state is CutoverMigrationState.Running,
    )

    override val pairingHost: PairingHost = object : PairingHost {
        private suspend inline fun pairingAction(block: (PairingHost) -> CoreActionResult): CoreActionResult =
            resolver()?.pairingHost?.let(block) ?: CoreActionResult.Unavailable(gateReason().ifBlank { PairingHost.NOT_ATTACHED })

        override val connections: StateFlow<PairingConnectionsSnapshot> =
            delegates.gatedFlow(PairingConnectionsSnapshot(attached = false, loaded = false)) { it.pairingHost.connections }
        override val accountSession: StateFlow<AccountSessionSnapshot> =
            delegates.gatedFlow(AccountSessionSnapshot()) { it.pairingHost.accountSession }
        override suspend fun connectHub(pairingUrl: String, routeFor: String?, preferRoute: Boolean) =
            resolver()?.pairingHost?.connectHub(pairingUrl, routeFor, preferRoute)
                ?: HubConnectResult.Failed(gateReason().ifBlank { PairingHost.NOT_ATTACHED }, diagnosis = null)
        override suspend fun rememberHub(intent: ConnectHubIntent, environmentId: String) = pairingAction { it.rememberHub(intent, environmentId) }
        override suspend fun hubDependentsNotice(environmentId: String, hubLabel: String) = resolver()?.pairingHost?.hubDependentsNotice(environmentId, hubLabel)
        override suspend fun removeEnvironment(environmentId: String) = pairingAction { it.removeEnvironment(environmentId) }
        override suspend fun runPenPairing(request: PenPairingRequest, onView: (PenPairingView) -> Unit) =
            resolver()?.pairingHost?.runPenPairing(request, onView) ?: PenPairingOutcome.Failed(gateReason().ifBlank { PairingHost.NOT_ATTACHED })
        override suspend fun runPenPairing(
            request: PenPairingRequest, scanned: Boolean, confirmNewKeys: suspend (machine: String) -> Boolean, onView: (PenPairingView) -> Unit,
        ) = resolver()?.pairingHost?.runPenPairing(request, scanned, confirmNewKeys, onView)
            ?: PenPairingOutcome.Failed(gateReason().ifBlank { PairingHost.NOT_ATTACHED })
        override suspend fun awaitPenIdentity() = resolver()?.pairingHost?.awaitPenIdentity() ?: PenIdentityOutcome.PENDING
        override suspend fun cancelPenPairing(discardPending: Boolean) { resolver()?.pairingHost?.cancelPenPairing(discardPending) }
        override suspend fun discardPendingPen(nodeId: String?) { resolver()?.pairingHost?.discardPendingPen(nodeId) }
        override suspend fun verifyPenRoute(routeFor: String, payload: String?, resumeNodeId: String?) =
            resolver()?.pairingHost?.verifyPenRoute(routeFor, payload, resumeNodeId) ?: gateReason().ifBlank { PairingHost.NOT_ATTACHED }
        override suspend fun inspectPenInvite(payload: String): String? {
            // Cold-start `goat2-native-dev://pair?pen=...` links invoke `inspectPenInvite` while
            // cutover is still Pending/Running; wait for settlement (fail-closed on Incomplete/Failed).
            val settled = cutoverState.first { it !is CutoverMigrationState.Pending && it !is CutoverMigrationState.Running }
            return if (isCutoverAllowed(settled)) resolver()?.pairingHost?.inspectPenInvite(payload) else null
        }
        override suspend fun listPenMachines() = gatedValue { it.pairingHost.listPenMachines() }
        override suspend fun recoverPenIdentities() = pairingAction { it.recoverPenIdentities() }
        override suspend fun reconnectEnvironment(environmentId: String) = pairingAction { it.reconnectEnvironment(environmentId) }
        override suspend fun setEnvironmentEnabled(environmentId: String, enabled: Boolean) = pairingAction { it.setEnvironmentEnabled(environmentId, enabled) }
        override suspend fun updateEnvironment(environmentId: String, label: String, url: String) = pairingAction { it.updateEnvironment(environmentId, label, url) }
        override suspend fun setPullRequestRouting(environmentId: String, routing: PullRequestRouting) = pairingAction { it.setPullRequestRouting(environmentId, routing) }
        override suspend fun beginAccountSignIn() = pairingAction { it.beginAccountSignIn() }
        override suspend fun continueAccountSignIn() = pairingAction { it.continueAccountSignIn() }
        override suspend fun cancelAccountSignIn() = pairingAction { it.cancelAccountSignIn() }
        override suspend fun connectAccountMachine(nodeId: String) = pairingAction { it.connectAccountMachine(nodeId) }
        override suspend fun signOutAccount() = pairingAction { it.signOutAccount() }
    }

    override val workspace: StateFlow<WorkspaceSnapshot> =
        delegates.gatedFlow(gatedWorkspaceSnapshot(cutoverState.value), fallbackFlow = { flowOf(gatedWorkspaceSnapshot(it)) }) { it.workspace }
    override val pairingState: StateFlow<PairingState> =
        delegates.gatedFlow(PairingState.Unbound(gateReason()), fallbackFlow = { flowOf(PairingState.Unbound(gateReason(it))) }) { it.pairingState }
    override val preferences: StateFlow<AppPreferences> =
        delegates.gatedFlow(gatedPreferences.value, fallbackFlow = { gatedPreferences }) { it.preferences }
    override val newTaskCatalog: StateFlow<NewTaskCatalog> get() = delegates.newTaskCatalog
    override val settingsSuite: SettingsSuiteService get() = delegates.settingsSuite
    override fun goatBotFull(botId: String?, rosterEnvironmentId: String?): GoatBotFullService = delegates.goatBotFull(botId, rosterEnvironmentId)

    override fun threadKey(environmentId: String, threadId: String): String =
        HostScopedThreadId.format(environmentId, HostScopedThreadId.parse(threadId).threadId)
    override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> =
        observedThreadFlows.computeIfAbsent(threadId) { id -> delegates.gatedFlow(null, SharingStarted.WhileSubscribed(5_000L)) { it.observeThread(id) } }
    override fun observeStreamingDelta(threadId: String): StateFlow<String> =
        observedDeltaFlows.computeIfAbsent(threadId) { id -> delegates.gatedFlow("", SharingStarted.WhileSubscribed(5_000L)) { it.observeStreamingDelta(id) } }

    private suspend inline fun gatedAction(block: (GoatCoreClient) -> CoreActionResult): CoreActionResult =
        resolver()?.let(block) ?: CoreActionResult.Unavailable(gateReason())
    private suspend inline fun gatedPair(block: (GoatCoreClient) -> Pair<CoreActionResult, String?>): Pair<CoreActionResult, String?> =
        resolver()?.let(block) ?: (CoreActionResult.Unavailable(gateReason()) to null)
    private suspend inline fun <T> gatedValue(block: (GoatCoreClient) -> CoreValueResult<T>): CoreValueResult<T> =
        resolver()?.let(block) ?: CoreValueResult.Failure(gateReason(), isUnavailable = true)

    private suspend inline fun updatePref(transform: (AppPreferences) -> AppPreferences, forward: (GoatCoreClient) -> CoreActionResult): CoreActionResult {
        val store = preferencesStore
        val needsHydrate = store != null && synchronized(preferencesLock) { !preferencesHydrated }
        val loadedBeforeWrite = if (needsHydrate) {
            withContext(ioDispatcher) { runCatching { store!!.load() }.getOrNull() }
        } else {
            null
        }
        val next = synchronized(preferencesLock) {
            val base = if (!preferencesHydrated && loadedBeforeWrite != null) {
                loadedBeforeWrite
            } else {
                gatedPreferences.value
            }
            val updated = transform(base)
            gatedPreferences.value = updated
            preferencesHydrated = true
            updated
        }
        if (store != null) {
            withContext(ioDispatcher) { store.save(next) }
        }
        return resolver()?.let(forward) ?: CoreActionResult.Accepted
    }

    override suspend fun updateAppTheme(mode: AppThemeMode) = updatePref({ it.copy(themeMode = mode) }) { it.updateAppTheme(mode) }
    @Suppress("DEPRECATION", "OVERRIDE_DEPRECATION")
    override suspend fun setThemeId(themeId: String): CoreActionResult {
        val systemDark = preferencesStore?.isSystemDarkTheme() == true
        return updatePref({ it.withThemeId(themeId, systemDarkTheme = systemDark) }) { it.setThemeId(themeId) }
    }
    override suspend fun setThemeIdForAppearance(darkTheme: Boolean, themeId: String) = updatePref({ it.withThemeIdForAppearance(darkTheme, themeId) }) { it.setThemeIdForAppearance(darkTheme, themeId) }
    override suspend fun setDynamicColorEnabled(enabled: Boolean) = updatePref({ it.withDynamicColorEnabled(enabled) }) { it.setDynamicColorEnabled(enabled) }
    override suspend fun setNotificationPrivacy(mode: NotificationPrivacyMode) = updatePref({ it.copy(notificationPrivacy = mode) }) { it.setNotificationPrivacy(mode) }

    override suspend fun refreshWorkspace() = gatedAction { it.refreshWorkspace() }
    override suspend fun submitPairingLink(rawLink: String) = gatedAction { it.submitPairingLink(rawLink) }
    override suspend fun switchActiveHost(hostId: String) = gatedAction { it.switchActiveHost(hostId) }
    override suspend fun reconnectActiveHost() = gatedAction { it.reconnectActiveHost() }
    override suspend fun disconnectHost(hostId: String) = gatedAction { it.disconnectHost(hostId) }
    override suspend fun removeHost(hostId: String) = gatedAction { it.removeHost(hostId) }
    override suspend fun createThread(title: String?, botId: String?) = gatedPair { it.createThread(title, botId) }
    override suspend fun toggleThreadPin(threadId: String) = gatedAction { it.toggleThreadPin(threadId) }
    override suspend fun setThreadArchived(threadId: String, archived: Boolean) = gatedAction { it.setThreadArchived(threadId, archived) }
    override suspend fun loadMoreThreads() = gatedAction { it.loadMoreThreads() }
    override suspend fun respondToInboxItem(itemId: String, approve: Boolean) = gatedAction { it.respondToInboxItem(itemId, approve) }
    override suspend fun answerInboxQuestion(itemId: String, answer: String) = gatedAction { it.answerInboxQuestion(itemId, answer) }
    override suspend fun snoozeInboxItem(itemId: String, durationLabel: String) = gatedAction { it.snoozeInboxItem(itemId, durationLabel) }
    override suspend fun unsnoozeInboxItem(itemId: String) = gatedAction { it.unsnoozeInboxItem(itemId) }
    override suspend fun markInboxItemRead(itemId: String) = gatedAction { it.markInboxItemRead(itemId) }
    override suspend fun markAllInboxRead() = gatedAction { it.markAllInboxRead() }
    override suspend fun sendMessage(threadId: String, text: String) = gatedAction { it.sendMessage(threadId, text) }
    override suspend fun sendMessageWithOptions(threadId: String, text: String, selection: ComposerSelection, attachments: List<ComposerAttachment>) =
        gatedAction { it.sendMessageWithOptions(threadId, text, selection, attachments) }
    override suspend fun stopThreadRun(threadId: String) = gatedAction { it.stopThreadRun(threadId) }
    override suspend fun updateComposerSelection(threadId: String, selection: ComposerSelection) = gatedAction { it.updateComposerSelection(threadId, selection) }
    override suspend fun respondToResend(threadId: String, requestId: String, resend: Boolean) = gatedAction {
        (it as? si.goat.mobile.features.threads.detail.ThreadResendActionsClient)?.respondToResend(threadId, requestId, resend)
            ?: CoreActionResult.Unavailable("Resend requires a connected host.")
    }
    override suspend fun forkThreadFromMessage(threadId: String, messageId: String) = gatedPair { it.forkThreadFromMessage(threadId, messageId) }
    override suspend fun loadOlderThreadHistory(threadId: String) = gatedAction { it.loadOlderThreadHistory(threadId) }
    override suspend fun retryOutboxItem(threadId: String, outboxId: String) = gatedAction { it.retryOutboxItem(threadId, outboxId) }
    override suspend fun cancelOutboxItem(threadId: String, outboxId: String) = gatedAction { it.cancelOutboxItem(threadId, outboxId) }
    override suspend fun clearThreadUnreadBelow(threadId: String) = gatedAction { it.clearThreadUnreadBelow(threadId) }
    override suspend fun clearVolatileCache() = gatedAction { it.clearVolatileCache() }

    override suspend fun loadDiffSnapshot(threadId: String?, scope: DiffScope) = gatedValue { it.loadDiffSnapshot(threadId, scope) }
    override suspend fun loadDiffFile(threadId: String?, scope: DiffScope, path: String) = gatedValue { it.loadDiffFile(threadId, scope, path) }
    override suspend fun toggleDiffFileReviewed(threadId: String?, scope: DiffScope, path: String) = gatedValue { it.toggleDiffFileReviewed(threadId, scope, path) }
    override suspend fun loadDiffReviewComments(threadId: String?, path: String) = gatedValue { it.loadDiffReviewComments(threadId, path) }
    override suspend fun loadFilesSnapshot(threadId: String?, dirPath: String) = gatedValue { it.loadFilesSnapshot(threadId, dirPath) }
    override suspend fun setDirectoryExpanded(threadId: String?, dirPath: String, expanded: Boolean) = gatedValue { it.setDirectoryExpanded(threadId, dirPath, expanded) }
    override suspend fun loadFilePreview(threadId: String?, path: String, startLine: Int, endLine: Int) = gatedValue { it.loadFilePreview(threadId, path, startLine, endLine) }
    override suspend fun searchFiles(threadId: String?, query: String, limit: Int) = gatedValue { it.searchFiles(threadId, query, limit) }
    override suspend fun invalidateFilePath(threadId: String?, path: String) = gatedValue { it.invalidateFilePath(threadId, path) }
    override suspend fun loadTerminalSnapshot(threadId: String?) = gatedValue { it.loadTerminalSnapshot(threadId) }
    override suspend fun selectTerminalSession(sessionId: String) = gatedValue { it.selectTerminalSession(sessionId) }
    override suspend fun createTerminalSession(threadId: String?, cwd: String?, title: String?) = gatedValue { it.createTerminalSession(threadId, cwd, title) }
    override suspend fun sendTerminalInput(sessionId: String, input: String) = gatedValue { it.sendTerminalInput(sessionId, input) }
    override suspend fun clearTerminalScrollback(sessionId: String) = gatedValue { it.clearTerminalScrollback(sessionId) }
    override suspend fun reconnectTerminalSession(sessionId: String) = gatedValue { it.reconnectTerminalSession(sessionId) }
    override suspend fun closeTerminalSession(sessionId: String) = gatedValue { it.closeTerminalSession(sessionId) }
    override suspend fun loadPullRequests(filter: PrFilter) = gatedValue { it.loadPullRequests(filter) }
    override suspend fun loadPullRequestDetail(prId: String) = gatedValue { it.loadPullRequestDetail(prId) }
    override suspend fun setPullRequestWatched(prId: String, watched: Boolean) = gatedValue { it.setPullRequestWatched(prId, watched) }
    override suspend fun performPullRequestAction(prId: String, action: PrActionKind) = gatedValue { it.performPullRequestAction(prId, action) }

    override suspend fun loadUsageSummary(window: UsageWindowRequest, environmentIds: Set<String>?, refresh: Boolean) = gatedValue { it.loadUsageSummary(window, environmentIds, refresh) }
    override suspend fun refreshUsageLimits(environmentIds: Set<String>?) = gatedValue { it.refreshUsageLimits(environmentIds) }
    override suspend fun loadScopedUsageLedger(target: UsageScopedTarget, refresh: Boolean) = gatedValue { it.loadScopedUsageLedger(target, refresh) }
    override suspend fun consumeUsageResetCredit(environmentId: String, accountId: String, creditId: String?) = gatedValue { it.consumeUsageResetCredit(environmentId, accountId, creditId) }
    override suspend fun loadFleetUsageSnapshot() = gatedValue { it.loadFleetUsageSnapshot() }

    override suspend fun loadNewTaskModels(environmentId: String, projectId: String) = gatedValue { it.loadNewTaskModels(environmentId, projectId) }
    override suspend fun loadNewTaskBranches(environmentId: String, projectId: String, query: String, cursor: String?) = gatedValue { it.loadNewTaskBranches(environmentId, projectId, query, cursor) }
    override suspend fun checkoutNewTaskBranch(environmentId: String, projectId: String, branch: String) = gatedValue { it.checkoutNewTaskBranch(environmentId, projectId, branch) }
    override suspend fun startNewTask(request: NewTaskStartRequest) = gatedValue { it.startNewTask(request) }
    override suspend fun rememberNewTaskProject(ref: NewTaskProjectRef) = gatedAction { it.rememberNewTaskProject(ref) }
    override suspend fun findPullRequestThread(environmentId: String, projectId: String, repository: String, number: Int) = gatedValue { it.findPullRequestThread(environmentId, projectId, repository, number) }
    override suspend fun loadPullRequestHead(environmentId: String, projectId: String, repository: String, number: Int) = gatedValue { it.loadPullRequestHead(environmentId, projectId, repository, number) }
    override suspend fun prepareFleetStartAttachments(transportEnvironmentId: String, requestId: String, attachments: List<ComposerAttachment>) = gatedValue { it.prepareFleetStartAttachments(transportEnvironmentId, requestId, attachments) }
    override suspend fun startFleetThread(request: NewTaskFleetStartRequest) = resolver()?.startFleetThread(request) ?: NewTaskFleetStartResult.Refused(gateReason())
    override suspend fun reconnectNewTaskEnvironment(environmentId: String) = gatedAction { it.reconnectNewTaskEnvironment(environmentId) }
    override suspend fun openNewTaskFleetMachine(transportEnvironmentId: String, machineEnvironmentId: String) = gatedValue { it.openNewTaskFleetMachine(transportEnvironmentId, machineEnvironmentId) }
    override suspend fun rememberNewTaskExecutionMachine(hostEnvironmentId: String, machineEnvironmentId: String) = gatedAction { it.rememberNewTaskExecutionMachine(hostEnvironmentId, machineEnvironmentId) }

    override suspend fun loadPaletteProjects() = gatedValue { it.loadPaletteProjects() }
    override suspend fun searchThreadMessages(environmentIds: List<String>, query: String) = gatedValue { it.searchThreadMessages(environmentIds, query) }
    override suspend fun hostMemoryAvailable(environmentId: String) = gatedValue { it.hostMemoryAvailable(environmentId) }
    override suspend fun promoteQueuedToSteer(threadId: String, inputId: String) = delegates.promoteQueuedToSteer(threadId, inputId)

    companion object {
        private fun isCutoverAllowed(state: CutoverMigrationState): Boolean =
            state is CutoverMigrationState.NoLegacyData || state is CutoverMigrationState.Completed

        private fun gateReasonFor(state: CutoverMigrationState): String = when (state) {
            CutoverMigrationState.Pending, CutoverMigrationState.Running -> "Waiting for secure storage cutover to complete."
            is CutoverMigrationState.Incomplete -> "Secure storage cutover is incomplete (${state.report.failures.size} failed keys). Retry cutover to continue."
            is CutoverMigrationState.Failed -> "Secure storage cutover failed (${state.errorCategory}). Retry cutover to continue."
            CutoverMigrationState.NoLegacyData, is CutoverMigrationState.Completed -> ""
        }

        private fun createResolver(
            cutoverState: StateFlow<CutoverMigrationState>,
            underlyingProvider: () -> GoatCoreClient,
            ioDispatcher: CoroutineDispatcher,
        ): suspend (MutableStateFlow<GoatCoreClient?>) -> GoatCoreClient? {
            val mutex = Mutex()
            return { resolvedFlow ->
                if (!isCutoverAllowed(cutoverState.value)) null
                else resolvedFlow.value ?: mutex.withLock {
                    if (!isCutoverAllowed(cutoverState.value)) null
                    else resolvedFlow.value ?: withContext(ioDispatcher) { underlyingProvider() }.also {
                        resolvedFlow.value = it
                        si.goat.mobile.features.settings.AttachedLiveSettings.notifyResolved()
                    }
                }
            }
        }
    }
}
