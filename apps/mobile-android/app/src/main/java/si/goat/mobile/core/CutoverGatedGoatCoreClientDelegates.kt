package si.goat.mobile.core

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
import si.goat.mobile.CutoverMigrationState
import si.goat.mobile.features.goatbotfull.GoatBotFullService
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settingssuite.SettingsSuiteService
import java.lang.reflect.InvocationTargetException
import java.lang.reflect.Method
import java.lang.reflect.Proxy
import java.util.concurrent.ConcurrentHashMap
import kotlin.coroutines.Continuation
import kotlin.coroutines.intrinsics.startCoroutineUninterceptedOrReturn
import kotlin.coroutines.intrinsics.suspendCoroutineUninterceptedOrReturn

/**
 * Fail-closed proxy and side-interface delegate hub for [CutoverGatedGoatCoreClient].
 *
 * Uses R8-safe uniform-return JVM dynamic proxies (never inspecting obfuscated method names or
 * generic signatures) so adding new methods to host call interfaces automatically inherits
 * fail-closed cutover gating and post-cutover forwarding without hand-written boilerplate.
 */
@OptIn(ExperimentalCoroutinesApi::class)
internal class CutoverGatedGoatCoreClientDelegates private constructor(
    private val scope: CoroutineScope,
    private val cutoverState: StateFlow<CutoverMigrationState>,
    private val resolvedClientFlow: MutableStateFlow<GoatCoreClient?>,
    private val gate: GateHooks,
    private val inboxProxy: InboxQueueClient,
    private val threadListActionsProxy: ThreadsListActionsClient,
    private val threadExtendedActionsProxy: ThreadExtendedActionsClient,
) : GoatBotRosterClient,
    InboxQueueClient by inboxProxy,
    ThreadsListActionsClient by threadListActionsProxy,
    ThreadExtendedActionsClient by threadExtendedActionsProxy,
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

    internal class GateHooks(
        private val cutoverState: StateFlow<CutoverMigrationState>,
        private val resolvedClientFlow: MutableStateFlow<GoatCoreClient?>,
    ) {
        lateinit var resolveClient: suspend () -> GoatCoreClient?
        lateinit var gateMessage: () -> String

        fun isAllowed(state: CutoverMigrationState = cutoverState.value): Boolean =
            state is CutoverMigrationState.NoLegacyData || state is CutoverMigrationState.Completed

        fun currentClient(): GoatCoreClient? =
            if (isAllowed()) resolvedClientFlow.value else null

        fun reason(fallback: String = ""): String = gateMessage().ifBlank { fallback }

        fun actionUnavailable(fallback: String = ""): CoreActionResult =
            CoreActionResult.Unavailable(reason(fallback))

        fun <T> valueUnavailable(fallback: String = ""): CoreValueResult<T> =
            CoreValueResult.Failure(reason(fallback), isUnavailable = true)

        fun <T> m4cOffline(): M4CResult<T> =
            M4CResult.Failure(M4CServiceError.Offline(reason("Cutover pending.")))

        @Suppress("UNCHECKED_CAST")
        fun <T : Any> uniformProxy(
            iface: Class<T>,
            targetOf: (GoatCoreClient) -> T?,
            failClosed: (Method, Array<Any?>) -> Any?,
        ): T = Proxy.newProxyInstance(iface.classLoader, arrayOf(iface)) { proxy, method, rawArgs ->
            val args = rawArgs ?: emptyArray()
            if (method.declaringClass == Any::class.java) {
                return@newProxyInstance when (method.name) {
                    "equals" -> proxy === args.firstOrNull()
                    "hashCode" -> System.identityHashCode(proxy)
                    "toString" -> "CutoverGatedProxy(${iface.simpleName})"
                    else -> null
                }
            }
            if (!isAllowed()) return@newProxyInstance failClosed(method, args)
            currentClient()?.let(targetOf)?.let { target ->
                return@newProxyInstance invokeUnwrapped(method, target, args)
            }
            val params = method.parameterTypes
            if (params.isEmpty() || params.last() != Continuation::class.java) {
                return@newProxyInstance failClosed(method, args)
            }
            val callerCont = args.last() as Continuation<Any?>
            val runner: suspend () -> Any? = {
                val target = resolveClient()?.let(targetOf)
                if (target == null) {
                    failClosed(method, args)
                } else {
                    suspendCoroutineUninterceptedOrReturn { innerCont ->
                        val forwarded = args.copyOf()
                        forwarded[forwarded.lastIndex] = innerCont
                        invokeUnwrapped(method, target, forwarded)
                    }
                }
            }
            runner.startCoroutineUninterceptedOrReturn(callerCont)
        } as T

        inline fun <reified T : Any> optionalActionProxy(fallback: String): T =
            uniformProxy(T::class.java, { it as? T }) { _, _ -> actionUnavailable(fallback) }
    }

    constructor(
        scope: CoroutineScope,
        cutoverState: StateFlow<CutoverMigrationState>,
        resolvedClientFlow: MutableStateFlow<GoatCoreClient?>,
    ) : this(scope, cutoverState, resolvedClientFlow, GateHooks(cutoverState, resolvedClientFlow))

    private constructor(
        scope: CoroutineScope,
        cutoverState: StateFlow<CutoverMigrationState>,
        resolvedClientFlow: MutableStateFlow<GoatCoreClient?>,
        gate: GateHooks,
    ) : this(
        scope = scope,
        cutoverState = cutoverState,
        resolvedClientFlow = resolvedClientFlow,
        gate = gate,
        inboxProxy = gate.optionalActionProxy("Inbox unavailable."),
        threadListActionsProxy = gate.optionalActionProxy("Thread actions unavailable."),
        threadExtendedActionsProxy = gate.optionalActionProxy("Thread action unavailable."),
    )

    var resolveClient: suspend () -> GoatCoreClient?
        get() = gate.resolveClient
        set(value) { gate.resolveClient = value }

    var gateMessage: () -> String
        get() = gate.gateMessage
        set(value) { gate.gateMessage = value }

    private val terminalSessionFlows = ConcurrentHashMap<String, StateFlow<TerminalSessionItem?>>()
    private val failClosedTemplate: GoatCoreClient by lazy {
        UnboundGoatCoreClient(penChannel = PenChannel.DEV, unboundReason = "")
    }

    internal val coreProxy: GoatCoreClient = gate.uniformProxy(
        iface = GoatCoreClient::class.java,
        targetOf = { it },
        failClosed = { method, args ->
            remapFailClosed(invokeUnwrapped(method, failClosedTemplate, args), gate.gateMessage())
        },
    )

    internal fun <T : Any> subServiceProxy(
        iface: Class<T>,
        targetOf: (GoatCoreClient) -> T?,
        failClosed: () -> Any?,
    ): T = gate.uniformProxy(iface, targetOf) { _, _ -> failClosed() }

    internal fun <T> gatedFlow(
        initialValue: T,
        started: SharingStarted = SharingStarted.Eagerly,
        fallbackFlow: (CutoverMigrationState) -> Flow<T> = { flowOf(initialValue) },
        liveFlow: (GoatCoreClient) -> Flow<T>?,
    ): StateFlow<T> = combine(cutoverState, resolvedClientFlow) { state, client -> state to client }
        .flatMapLatest { (state, client) ->
            (if (gate.isAllowed(state) && client != null) liveFlow(client) else null) ?: fallbackFlow(state)
        }
        .stateIn(scope, started, initialValue)

    private inline fun <reified C : Any> currentAs(): C? = gate.currentClient() as? C
    private suspend inline fun <reified C : Any> resolveAs(): C? = gate.resolveClient() as? C

    val newTaskCatalog: StateFlow<NewTaskCatalog> = gatedFlow(NewTaskCatalog.NotAttached) { it.newTaskCatalog }

    val settingsSuite: SettingsSuiteService =
        gate.uniformProxy(SettingsSuiteService::class.java, { it.settingsSuite }) { _, _ -> gate.m4cOffline<Any?>() }

    fun goatBotFull(botId: String?, rosterEnvironmentId: String?): GoatBotFullService {
        val delegate = gate.uniformProxy(
            iface = GoatBotFullService::class.java,
            targetOf = { it.goatBotFull(botId, rosterEnvironmentId) },
            failClosed = { _, _ -> gate.m4cOffline<Any?>() },
        )
        return object : GoatBotFullService by delegate {
            override suspend fun loadAvatarImage(url: String): ByteArray? =
                gate.resolveClient()?.goatBotFull(botId, rosterEnvironmentId)?.loadAvatarImage(url)

            override fun observeUpdates(): Flow<Unit> =
                combine(cutoverState, resolvedClientFlow) { state, client -> state to client }
                    .flatMapLatest { (state, client) ->
                        if (gate.isAllowed(state) && client != null) {
                            client.goatBotFull(botId, rosterEnvironmentId).observeUpdates()
                        } else {
                            flowOf()
                        }
                    }
        }
    }

    // GoatBotRosterClient
    private val roster get() = currentAs<GoatBotRosterClient>()
    private fun rosterReason() = gate.reason("Bots unavailable.")
    override val botRoster: StateFlow<BotRosterSnapshot> =
        gatedFlow(BotRosterSnapshot()) { (it as? GoatBotRosterClient)?.botRoster }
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

    // InboxQueueClient (suspend methods delegated to inboxProxy)
    override val inboxQueue: StateFlow<InboxQueueSnapshot> =
        gatedFlow(InboxQueueSnapshot()) { (it as? InboxQueueClient)?.inboxQueue }

    // ThreadsListActionsClient (CoreActionResult methods delegated to threadListActionsProxy)
    override val supportedActionCalls: Set<ThreadListActionCall>
        get() = currentAs<ThreadsListActionsClient>()?.supportedActionCalls ?: emptySet()
    override suspend fun forkThread(threadId: String, newWorktree: Boolean): Pair<CoreActionResult, String?> =
        resolveAs<ThreadsListActionsClient>()?.forkThread(threadId, newWorktree)
            ?: (gate.actionUnavailable("Thread actions unavailable.") to null)
    override suspend fun readSoftDeleteReceipts(environmentId: String): Boolean? =
        resolveAs<ThreadsListActionsClient>()?.readSoftDeleteReceipts(environmentId)

    // ThreadExtendedActionsClient (CoreActionResult methods delegated to threadExtendedActionsProxy)
    override suspend fun createSideChat(threadId: String, prompt: String?): Pair<CoreActionResult, String?> =
        resolveAs<ThreadExtendedActionsClient>()?.createSideChat(threadId, prompt)
            ?: (gate.actionUnavailable("Side chat unavailable.") to null)
    override suspend fun preCompactForkThread(threadId: String): Pair<CoreActionResult, String?> =
        resolveAs<ThreadExtendedActionsClient>()?.preCompactForkThread(threadId)
            ?: (gate.actionUnavailable("Pre-compact fork unavailable.") to null)

    // LiveTerminalStreamClient
    override fun observeTerminalSession(sessionId: String): StateFlow<TerminalSessionItem?> =
        terminalSessionFlows.computeIfAbsent(sessionId) { id ->
            gatedFlow(null, SharingStarted.WhileSubscribed(5_000L)) {
                (it as? LiveTerminalStreamClient)?.observeTerminalSession(id)
            }
        }
    override suspend fun resizeTerminalSession(sessionId: String, cols: Int, rows: Int, threadId: String?) =
        resolveAs<LiveTerminalStreamClient>()?.resizeTerminalSession(sessionId, cols, rows, threadId)
            ?: gate.valueUnavailable("Terminals unavailable.")

    // PushRegistrationClient, ClientPresenceClient, OAuthCallbackClient
    override val pushRegistrationState: StateFlow<PushRegistrationState> =
        gatedFlow(PushRegistrationState()) { (it as? PushRegistrationClient)?.pushRegistrationState }
    override suspend fun registerFcmPushToken(token: String, environmentId: String?) =
        resolveAs<PushRegistrationClient>()?.registerFcmPushToken(token, environmentId)
            ?: gate.actionUnavailable("Push registration unavailable.")
    override suspend fun unregisterFcmPushToken(environmentId: String?) =
        resolveAs<PushRegistrationClient>()?.unregisterFcmPushToken(environmentId)
            ?: gate.actionUnavailable("Push registration unavailable.")
    override fun setActiveThreadPresence(environmentId: String, rawThreadId: String) {
        currentAs<ClientPresenceClient>()?.setActiveThreadPresence(environmentId, rawThreadId)
    }
    override fun clearActiveThreadPresence(environmentId: String?, rawThreadId: String?) {
        currentAs<ClientPresenceClient>()?.clearActiveThreadPresence(environmentId, rawThreadId)
    }
    override suspend fun handleOAuthCallback(callbackUrl: String) =
        resolveAs<OAuthCallbackClient>()?.handleOAuthCallback(callbackUrl)
            ?: gate.valueUnavailable("OAuth sign-in is unavailable.")

    // LiveViewHostRpc (including TF5-E frame-bus listeners)
    override val liveViewDispatcher: CoroutineDispatcher
        get() = currentAs<LiveViewHostRpc>()?.liveViewDispatcher ?: Dispatchers.IO
    override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?) =
        resolveAs<LiveViewHostRpc>()?.performLiveViewRpc(environmentId, method, params, clientRequestId)
            ?: gate.valueUnavailable("Live view host is unavailable.")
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
                .first { (state, c) -> gate.isAllowed(state) && c is LiveViewHostRpc }
            val rpc = client as LiveViewHostRpc
            synchronized(lock) { if (!closed) handle = attach(rpc) }
        }
        return AutoCloseable {
            val toClose = synchronized(lock) { closed = true; handle.also { handle = null } }
            job.cancel()
            toClose?.close()
        }
    }
    override fun registerPreviewFrameListener(subId: String, listener: (JSONObject) -> Unit) =
        attachLiveViewListenerWhenResolved { it.registerPreviewFrameListener(subId, listener) }
    override fun registerLiveViewControlListener(threadId: String, listener: (JSONObject) -> Unit) =
        attachLiveViewListenerWhenResolved { it.registerLiveViewControlListener(threadId, listener) }
    override fun registerBoardUpdateListener(listener: (JSONObject) -> Unit) =
        attachLiveViewListenerWhenResolved { it.registerBoardUpdateListener(listener) }
    override fun registerBrowserTabOwnerListener(listener: (String, JSONObject) -> Unit) =
        attachLiveViewListenerWhenResolved { it.registerBrowserTabOwnerListener(listener) }
    override fun registerComputerUseStateListener(listener: (String, JSONObject) -> Unit) =
        attachLiveViewListenerWhenResolved { it.registerComputerUseStateListener(listener) }
    override suspend fun performDeviceHttpGet(environmentId: String?, path: String) =
        resolveAs<LiveViewHostRpc>()?.performDeviceHttpGet(environmentId, path)
            ?: gate.valueUnavailable("Device preview HTTP is unavailable.")
    override suspend fun performDeviceHttpPost(environmentId: String?, path: String, bodyJson: String) =
        resolveAs<LiveViewHostRpc>()?.performDeviceHttpPost(environmentId, path, bodyJson)
            ?: gate.valueUnavailable("Device preview HTTP is unavailable.")
    override suspend fun fetchDeviceHttpBytes(environmentId: String?, path: String) =
        resolveAs<LiveViewHostRpc>()?.fetchDeviceHttpBytes(environmentId, path)
            ?: gate.valueUnavailable("Device preview HTTP is unavailable.")

    // ThreadsTerminalClient, ThreadsListClient, FleetHubClient, Library, RemoteMachines
    override val threadsTerminals: StateFlow<List<ThreadsTerminalSummary>> =
        gatedFlow(emptyList()) { (it as? ThreadsTerminalClient)?.threadsTerminals }
    override suspend fun loadThreadsTerminals() =
        resolveAs<ThreadsTerminalClient>()?.loadThreadsTerminals() ?: gate.valueUnavailable("Terminals unavailable.")
    override val threadsListMetadata: StateFlow<Map<String, ThreadListItemMetadata>> =
        gatedFlow(emptyMap()) { (it as? ThreadsListClient)?.threadsListMetadata }
    override val pendingThreadDrafts: StateFlow<List<PendingThreadDraft>> =
        gatedFlow(emptyList()) { (it as? ThreadsListClient)?.pendingThreadDrafts }
    override suspend fun loadThreadsIndexPage(request: ThreadsIndexPageRequest) =
        resolveAs<ThreadsListClient>()?.loadThreadsIndexPage(request) ?: gate.valueUnavailable("Threads list unavailable.")
    override suspend fun markThreadsRead(threadIds: List<String>, visitedAtEpochMs: Long) =
        resolveAs<ThreadsListClient>()?.markThreadsRead(threadIds, visitedAtEpochMs)
            ?: gate.actionUnavailable("Threads list unavailable.")
    override suspend fun acknowledgeThreadWoke(threadId: String, visitedAtEpochMs: Long) =
        resolveAs<ThreadsListClient>()?.acknowledgeThreadWoke(threadId, visitedAtEpochMs)
            ?: gate.actionUnavailable("Threads list unavailable.")
    override suspend fun loadShellSummaryCounts() =
        resolveAs<ThreadsListClient>()?.loadShellSummaryCounts() ?: gate.valueUnavailable("Threads list unavailable.")
    override val fleetHubId: StateFlow<String?> =
        gatedFlow(null) { (it as? FleetHubClient)?.fleetHubId }
    override suspend fun setFleetHub(id: String) =
        resolveAs<FleetHubClient>()?.setFleetHub(id) ?: gate.actionUnavailable("Fleet hub unavailable.")
    override val libraryProjects: StateFlow<List<LibraryProject>> =
        gatedFlow(emptyList()) { (it as? GoatLibraryClient)?.libraryProjects }
    override val libraryPhoneCapabilities: StateFlow<Map<String, LibraryPhoneCapabilities>> =
        gatedFlow(emptyMap()) { (it as? GoatLibraryClient)?.libraryPhoneCapabilities }
    override val remoteMachines: StateFlow<Map<String, String>> =
        gatedFlow(emptyMap()) { (it as? GoatRemoteMachinesSource)?.remoteMachines }

    // GoatMemoryClient & GoatBotLibraryClient (preserve explicit throwing contracts)
    override suspend fun memoryStatus(environmentId: String) = resolveAs<GoatMemoryClient>()?.memoryStatus(environmentId)
    override suspend fun memoryListFiles(environmentId: String) =
        (resolveAs<GoatMemoryClient>() ?: throw MemoryClientException(gate.reason("Host memory unavailable."), "not_available"))
            .memoryListFiles(environmentId)
    override suspend fun memoryReadFile(environmentId: String, path: String) =
        (resolveAs<GoatMemoryClient>() ?: throw MemoryClientException(gate.reason("Host memory unavailable."), "not_available"))
            .memoryReadFile(environmentId, path)
    override suspend fun listBotNotes(environmentId: String) =
        (resolveAs<GoatMemoryClient>() ?: throw BotNotesException("ChannelGatewayError", gate.reason("Bot notes unavailable.")))
            .listBotNotes(environmentId)
    override suspend fun listBotLibraryFiles(environmentId: String) =
        (resolveAs<GoatBotLibraryClient>() ?: throw IllegalStateException(gate.reason("Bot library unavailable.")))
            .listBotLibraryFiles(environmentId)
    override suspend fun readBotLibraryFile(environmentId: String, relativePath: String) =
        (resolveAs<GoatBotLibraryClient>() ?: throw IllegalStateException(gate.reason("Bot library unavailable.")))
            .readBotLibraryFile(environmentId, relativePath)

    companion object {
        private fun remapFailClosed(result: Any?, reason: String): Any? = when (result) {
            is CoreActionResult -> CoreActionResult.Unavailable(reason)
            is CoreValueResult.Failure -> CoreValueResult.Failure(reason, isUnavailable = true)
            is HostCallResult.Failure -> HostCallResult.Failure(HostCallError(HostCallError.NOT_CONNECTED, reason))
            is NewTaskFleetStartResult.Refused -> NewTaskFleetStartResult.Refused(reason)
            is Pair<*, *> -> if (result.first is CoreActionResult) CoreActionResult.Unavailable(reason) to result.second else result
            else -> result
        }

        private fun invokeUnwrapped(method: Method, target: Any, args: Array<Any?>): Any? =
            try {
                method.invoke(target, *args)
            } catch (error: InvocationTargetException) {
                throw error.targetException ?: error
            }
    }
}
