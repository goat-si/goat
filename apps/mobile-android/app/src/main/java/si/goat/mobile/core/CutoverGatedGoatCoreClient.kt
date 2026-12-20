package si.goat.mobile.core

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
import si.goat.mobile.CutoverMigrationState
import si.goat.mobile.core.pairing.AccountSessionSnapshot
import si.goat.mobile.core.pairing.HubConnectResult
import si.goat.mobile.core.pairing.PairingConnectionsSnapshot
import si.goat.mobile.core.pairing.PairingHost
import si.goat.mobile.core.pairing.PenIdentityOutcome
import si.goat.mobile.core.pairing.PenMachinesSnapshot
import si.goat.mobile.core.pairing.PenPairingOutcome
import si.goat.mobile.core.pairing.PenPairingRequest
import si.goat.mobile.core.pairing.PenPairingView
import si.goat.mobile.features.goatbotfull.GoatBotFullService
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
) : GoatCoreClient by delegates.coreProxy,
    GoatBotRosterClient by delegates,
    ThreadsTerminalClient by delegates,
    LiveTerminalStreamClient by delegates,
    PushRegistrationClient by delegates,
    ClientPresenceClient by delegates,
    OAuthCallbackClient by delegates,
    InboxQueueClient by delegates,
    ThreadsListActionsClient by delegates,
    ThreadsListClient by delegates,
    FleetHubClient by delegates,
    GoatLibraryClient by delegates,
    GoatMemoryClient by delegates,
    GoatBotLibraryClient by delegates,
    GoatRemoteMachinesSource by delegates,
    LiveViewHostRpc by delegates,
    ThreadExtendedActionsClient by delegates {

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
        penChannel, cutoverState, underlyingProvider, scope, ioDispatcher, preferencesStore,
        resolvedClientFlow, CutoverGatedGoatCoreClientDelegates(scope, cutoverState, resolvedClientFlow),
    )

    private val resolveMutex = Mutex()
    private val preferencesLock = Any()
    private val gatedPreferences = MutableStateFlow(preferencesStore?.load() ?: AppPreferences())
    private val observedThreadFlows = ConcurrentHashMap<String, StateFlow<ThreadDetailSnapshot?>>()
    private val observedDeltaFlows = ConcurrentHashMap<String, StateFlow<String>>()
    private val linkFlows = ConcurrentHashMap<String, StateFlow<EnvironmentLinkPhase>>()
    private val awaitingFlows = ConcurrentHashMap<String, StateFlow<Boolean>>()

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

    private fun currentClient(): GoatCoreClient? =
        if (isCutoverAllowed()) resolvedClientFlow.value else null

    /**
     * Forwards [GoatCoreClient.supportsNewTaskCatalog] from the already-resolved underlying client
     * once cutover is allowed; never invokes [underlyingProvider] or touches a store (N18-201).
     */
    override val supportsNewTaskCatalog: Boolean
        get() = currentClient()?.supportsNewTaskCatalog == true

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

    private fun gatedWorkspaceSnapshot(state: CutoverMigrationState) = WorkspaceSnapshot(
        connectionState = CoreConnectionState.Unbound(gateReason(state)),
        activeEnvironmentName = null, accountInitial = "G", needsYouCount = 0,
        bots = emptyList(), threads = emptyList(), inboxItems = emptyList(), librarySections = emptyList(), hosts = emptyList(),
        cacheSummary = ClientCacheSummary(), isOffline = false,
        isLoading = state is CutoverMigrationState.Pending || state is CutoverMigrationState.Running,
    )

    private val pairingActionProxy: PairingHost = delegates.subServiceProxy(
        iface = PairingHost::class.java,
        targetOf = { it.pairingHost },
        failClosed = { CoreActionResult.Unavailable(gateReason()) },
    )

    override val pairingHost: PairingHost = object : PairingHost by pairingActionProxy {
        override val connections: StateFlow<PairingConnectionsSnapshot> =
            delegates.gatedFlow(PairingConnectionsSnapshot(attached = false, loaded = false)) { it.pairingHost.connections }

        override val accountSession: StateFlow<AccountSessionSnapshot> =
            delegates.gatedFlow(AccountSessionSnapshot()) { it.pairingHost.accountSession }

        override suspend fun connectHub(pairingUrl: String, routeFor: String?, preferRoute: Boolean): HubConnectResult =
            resolveActiveClientOffMain()?.pairingHost?.connectHub(pairingUrl, routeFor, preferRoute)
                ?: HubConnectResult.Failed(gateReason().ifBlank { PairingHost.NOT_ATTACHED }, diagnosis = null)

        override suspend fun hubDependentsNotice(environmentId: String, hubLabel: String): String? =
            resolveActiveClientOffMain()?.pairingHost?.hubDependentsNotice(environmentId, hubLabel)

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
    }

    override val workspace: StateFlow<WorkspaceSnapshot> = delegates.gatedFlow(
        initialValue = gatedWorkspaceSnapshot(cutoverState.value),
        fallbackFlow = { flowOf(gatedWorkspaceSnapshot(it)) },
    ) { it.workspace }

    override val pairingState: StateFlow<PairingState> = delegates.gatedFlow(
        initialValue = PairingState.Unbound(gateReason()),
        fallbackFlow = { flowOf(PairingState.Unbound(gateReason(it))) },
    ) { it.pairingState }

    override val preferences: StateFlow<AppPreferences> = delegates.gatedFlow(
        initialValue = gatedPreferences.value,
        fallbackFlow = { gatedPreferences },
    ) { it.preferences }

    override val newTaskCatalog: StateFlow<NewTaskCatalog> get() = delegates.newTaskCatalog
    override val settingsSuite: SettingsSuiteService get() = delegates.settingsSuite
    override fun goatBotFull(botId: String?, rosterEnvironmentId: String?): GoatBotFullService =
        delegates.goatBotFull(botId, rosterEnvironmentId)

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
            delegates.gatedFlow(null, SharingStarted.WhileSubscribed(5_000L)) { it.observeThread(id) }
        }

    override fun observeStreamingDelta(threadId: String): StateFlow<String> =
        observedDeltaFlows.computeIfAbsent(threadId) { id ->
            delegates.gatedFlow("", SharingStarted.WhileSubscribed(5_000L)) { it.observeStreamingDelta(id) }
        }

    // GoatRichContentHost non-suspend members (suspend HostCallResult methods delegated to coreProxy)
    override fun observeEnvironmentLink(environmentId: String): StateFlow<EnvironmentLinkPhase> =
        linkFlows.computeIfAbsent(environmentId) { envId ->
            delegates.gatedFlow(EnvironmentLinkPhase.DISCONNECTED, SharingStarted.WhileSubscribed(5_000L)) {
                it.observeEnvironmentLink(envId)
            }
        }
    override fun conversationThreadFor(environmentId: String, threadId: String, requested: String?): String =
        currentClient()?.conversationThreadFor(environmentId, threadId, requested) ?: threadId
    override fun observeAwaitingUser(environmentId: String, threadId: String): StateFlow<Boolean> =
        awaitingFlows.computeIfAbsent("$environmentId::$threadId") {
            delegates.gatedFlow(false, SharingStarted.WhileSubscribed(5_000L)) { it.observeAwaitingUser(environmentId, threadId) }
        }
    override fun heldThreadRefs(): List<HeldThreadRef> = currentClient()?.heldThreadRefs().orEmpty()

    private suspend inline fun <T> gatedValue(block: (GoatCoreClient) -> CoreValueResult<T>): CoreValueResult<T> =
        resolveActiveClientOffMain()?.let(block) ?: CoreValueResult.Failure(gateReason(), isUnavailable = true)

    private suspend inline fun updatePref(
        transform: (AppPreferences) -> AppPreferences,
        forward: (GoatCoreClient) -> CoreActionResult,
    ): CoreActionResult {
        synchronized(preferencesLock) {
            val next = transform(gatedPreferences.value)
            gatedPreferences.value = next
            preferencesStore?.save(next)
        }
        return resolveActiveClientOffMain()?.let(forward) ?: CoreActionResult.Accepted
    }

    // Local-persisted preference writers (all other GoatCoreClient & superinterface suspend
    // methods fail-closed via failClosedTemplate + remapFailClosed and forward via coreProxy).
    override suspend fun updateAppTheme(mode: AppThemeMode) = updatePref({ it.copy(themeMode = mode) }) { it.updateAppTheme(mode) }
    @Suppress("DEPRECATION", "OVERRIDE_DEPRECATION")
    override suspend fun setThemeId(themeId: String) = updatePref({ it.withThemeId(themeId) }) { it.setThemeId(themeId) }
    override suspend fun setThemeIdForAppearance(darkTheme: Boolean, themeId: String) =
        updatePref({ it.withThemeIdForAppearance(darkTheme, themeId) }) { it.setThemeIdForAppearance(darkTheme, themeId) }
    override suspend fun setDynamicColorEnabled(enabled: Boolean) =
        updatePref({ it.withDynamicColorEnabled(enabled) }) { it.setDynamicColorEnabled(enabled) }
    override suspend fun setNotificationPrivacy(mode: NotificationPrivacyMode) =
        updatePref({ it.copy(notificationPrivacy = mode) }) { it.setNotificationPrivacy(mode) }
}
