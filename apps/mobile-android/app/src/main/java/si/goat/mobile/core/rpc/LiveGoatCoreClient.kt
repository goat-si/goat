package si.goat.mobile.core.rpc

import si.goat.mobile.features.library.projects.signing.AndroidBiometricApprovalSigner
import si.goat.mobile.features.bots.LiveGoatBotOutbox
import android.content.Context
import android.net.Uri
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import org.json.JSONObject
import si.goat.mobile.app.GoatBridgeLifecycleParticipant
import si.goat.mobile.app.GoatMemoryTrimParticipant
import si.goat.mobile.app.MemoryPressureLevel
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.core.auth.ClientCacheSummary
import si.goat.mobile.core.auth.CloudAuthHttpTransport
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.LiveCloudAndNewTaskCalls
import si.goat.mobile.core.auth.MobileOAuthContract
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.core.auth.OAuthCallbackClient
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.auth.Wave12GCloudCoreCalls
import si.goat.mobile.core.ffi.FfiBoundaryMetricsSnapshot
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.NativeClientSurface
import si.goat.mobile.core.ffi.RustActiveRemoteSubscription
import si.goat.mobile.core.ffi.RustRemoteFleetPeerInput
import si.goat.mobile.core.ffi.RustRemotePeerReachability
import si.goat.mobile.core.ffi.RustRemoteSubscriptionCapabilities
import si.goat.mobile.core.ffi.RustRemoteSubscriptionPlan
import si.goat.mobile.core.ffi.RustRemoteSubscriptionTopic
import si.goat.mobile.core.ffi.RustRemoteSubscriptionTransportMode
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.core.media.LiveAttachmentUpload
import si.goat.mobile.core.media.LiveGoatRichContentHost
import si.goat.mobile.core.media.LiveMediaHostCalls
import si.goat.mobile.core.media.LiveRichContentHost
import si.goat.mobile.core.media.MediaHostCalls
import si.goat.mobile.core.media.attachmentUploader
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskFleetStartRequest
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskStartRequest
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.push.ClientPresenceClient
import si.goat.mobile.core.push.GoatPushMessageHandler
import si.goat.mobile.core.push.LivePushGateway
import si.goat.mobile.core.push.PhoneAlertPoster
import si.goat.mobile.core.push.SealedPushProvisioner
import si.goat.mobile.core.push.SealedPushStore
import si.goat.mobile.core.push.PushRegistrationClient
import si.goat.mobile.core.storage.AppPreferencesStore
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.BackgroundSocketClose
import si.goat.mobile.core.transport.FleetHubClient
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.LiveThreadsAndFleetClients
import si.goat.mobile.core.transport.NetworkConnectivityPolicy
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.features.artifacts.ArtifactParityHost
import si.goat.mobile.features.bots.GoatBotLibraryClient
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.features.bots.LiveBotAvatarCache
import si.goat.mobile.features.bots.LiveBotRoster
import si.goat.mobile.features.bots.LiveGoatBotFullService
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.features.devtools.LiveTerminalStreamClient
import si.goat.mobile.features.devtools.LiveThreadsTerminalsStore
import si.goat.mobile.features.devtools.PrActionKind
import si.goat.mobile.features.devtools.PrFilter
import si.goat.mobile.features.devtools.TerminalDimensions
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.git.GitHostCalls
import si.goat.mobile.features.git.LiveGitHostCalls
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.features.library.GoatLibraryClient
import si.goat.mobile.features.library.GoatMemoryClient
import si.goat.mobile.features.library.GoatRemoteMachinesSource
import si.goat.mobile.features.library.LiveLibraryAndMemoryClients
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.features.notes.LiveNotesHostCalls
import si.goat.mobile.features.notes.NotesHostCalls
import si.goat.mobile.features.pairing.pairing.PairingHost
import si.goat.mobile.features.prs.LivePullRequestCoreCalls
import si.goat.mobile.features.prs.PullRequestRoutingPermissions
import si.goat.mobile.features.prs.data.PullRequestCoreCalls
import si.goat.mobile.features.richcontent.markdown.RichMarkdownBlockCache
import si.goat.mobile.features.settings.LiveSettingsSuiteService
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.features.settings.earlierPullRequestRoutingImpl
import si.goat.mobile.features.settings.provideraccounts.ProviderAccentPreferences
import si.goat.mobile.features.threads.ComposerAttachHostCalls
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.LiveInboxAndThreadsActions
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.features.threads.ThreadControlOperationsClient
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.ThreadsTerminalClient
import si.goat.mobile.features.threads.UserInputQuestion
import si.goat.mobile.features.threads.detail.ThreadDeliverySourceResolver
import si.goat.mobile.features.threads.detail.ThreadMarkdownBlockCache
import si.goat.mobile.features.threads.detail.ThreadMessageParseCache
import si.goat.mobile.features.threads.detail.ThreadResendActionsClient
import si.goat.mobile.features.usage.UsageScopedTarget
import si.goat.mobile.features.usage.UsageSnapshotData
import si.goat.mobile.features.usage.UsageWindowRequest
import java.io.InputStream
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Real-hub `M1-INT` Megazord implementation of [GoatCoreClient] on Android, wiring R-19B remote
 * peer subscription planning and compile-time Kotlin delegation (zero reflection, R8-safe).
 */
class LiveGoatCoreClient private constructor(
    override val penChannel: PenChannel,
    private val bridge: NativeClientBridge,
    private val secretStore: SecureSecretStore?,
    ioDispatcher: CoroutineDispatcher,
    private val preferencesStore: AppPreferencesStore?,
    private val missingKeyText: (String) -> String,
    private val clockMs: () -> Long,
    applicationContext: Context?,
    private val alertContext: Context?,
    penHttpExecute: (suspend (JSONObject, ByteArray?) -> JSONObject)? = null,
    openAttachmentStream: ((Uri) -> InputStream?)? = null,
    private val surfaces: LiveGoatCoreClientSurfaces,
    private val hostDelegates: LiveGoatCoreClientHostDelegates,
    private val cloudHttpTransportOverride: CloudAuthHttpTransport? = null,
    private val browserLauncherOverride: ((String) -> Boolean)? = null,
    private val pushGatewayOverride: LivePushGateway? = null,
    private val penHttpExecutorOverride: (suspend (JSONObject, ByteArray?) -> JSONObject)? = null,
    private val cloudLoginBaseUrl: String = MobileOAuthContract.DEFAULT_LOGIN_URL,
    private val cloudAllowLoopbackHttp: Boolean = false,
) : GoatCoreClient, GoatBridgeLifecycleParticipant, GoatMemoryTrimParticipant, LiveTerminalStreamClient,
    ClientPresenceClient, OAuthCallbackClient, ThreadResendActionsClient,
    GoatBotRosterClient by hostDelegates, ThreadExtendedActionsClient by hostDelegates,
    PushRegistrationClient by hostDelegates, LiveViewHostRpc by hostDelegates,
    GitHostCalls by surfaces, NotesHostCalls by surfaces, MediaHostCalls by surfaces,
    PullRequestCoreCalls by surfaces, GoatRichContentHost by surfaces, ArtifactParityHost by surfaces,
    Wave12GCloudCoreCalls by surfaces, ComposerAttachHostCalls by surfaces, InboxQueueClient by surfaces,
    ThreadsListActionsClient by surfaces, ThreadControlOperationsClient by surfaces,
    ThreadsTerminalClient by surfaces, ThreadsListClient by surfaces, FleetHubClient by surfaces,
    GoatLibraryClient by surfaces, GoatMemoryClient by surfaces, GoatBotLibraryClient by surfaces,
    GoatRemoteMachinesSource by surfaces {

    constructor(
        penChannel: PenChannel, bridge: NativeClientBridge, secretStore: SecureSecretStore? = null,
        ioDispatcher: CoroutineDispatcher = Dispatchers.IO, preferencesStore: AppPreferencesStore? = null,
        missingKeyText: (String) -> String = { "Pair $it again." }, clockMs: () -> Long = { System.currentTimeMillis() },
        applicationContext: Context? = null, alertContext: Context? = null,
        penHttpExecute: (suspend (JSONObject, ByteArray?) -> JSONObject)? = null,
        openAttachmentStream: ((Uri) -> InputStream?)? = null,
    ) : this(
        penChannel, bridge, secretStore, ioDispatcher, preferencesStore, missingKeyText, clockMs,
        applicationContext, alertContext, penHttpExecute, openAttachmentStream,
        LiveGoatCoreClientSurfaces(), LiveGoatCoreClientHostDelegates(),
    )

    internal constructor(
        penChannel: PenChannel, bridge: NativeClientBridge, secretStore: SecureSecretStore? = null,
        ioDispatcher: CoroutineDispatcher = Dispatchers.IO, preferencesStore: AppPreferencesStore? = null,
        clockMs: () -> Long = { System.currentTimeMillis() }, applicationContext: Context? = null,
        alertContext: Context? = null, cloudHttpTransport: CloudAuthHttpTransport? = null,
        browserLauncher: ((String) -> Boolean)? = null, pushGateway: LivePushGateway? = null,
        penHttpExecutor: (suspend (JSONObject, ByteArray?) -> JSONObject)? = null,
        cloudLoginBaseUrl: String = MobileOAuthContract.DEFAULT_LOGIN_URL, cloudAllowLoopbackHttp: Boolean = false,
    ) : this(
        penChannel, bridge, secretStore, ioDispatcher, preferencesStore, { "Pair $it again." }, clockMs,
        applicationContext, alertContext, null, null, LiveGoatCoreClientSurfaces(), LiveGoatCoreClientHostDelegates(),
        cloudHttpTransport, browserLauncher, pushGateway, penHttpExecutor, cloudLoginBaseUrl, cloudAllowLoopbackHttp,
    )

    private val threadFlows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
    private val streamingDeltaFlows = ConcurrentHashMap<String, MutableStateFlow<String>>()
    private val pushPolicySentSocketByEnv = ConcurrentHashMap<String, String>()
    private val remoteProvidersSentSocketByKey = ConcurrentHashMap<String, String>()
    private val quiescedInBackground = AtomicBoolean(false)
    private val bridgeResumed = AtomicBoolean(true)
    @Volatile private var bridgeLifecycleOwnedByDriver = false
    @Volatile private var bridgeMemoryOwnedByDriver = false
    @Volatile private var visible = true
    @Volatile private var lastForegroundSurface: NativeClientSurface = NativeClientSurface.Workspace

    override val nativeClientBridge: NativeClientBridge get() = bridge
    override fun setBridgeLifecycleOwnedByDriver(owned: Boolean) { bridgeLifecycleOwnedByDriver = owned }
    override fun setBridgeMemoryOwnedByDriver(owned: Boolean) { bridgeMemoryOwnedByDriver = owned }

    private val alertPoster: PhoneAlertPoster? = (alertContext ?: applicationContext)?.let { ctx ->
        PhoneAlertPoster(
            ctx.applicationContext, foreground = { visible }, pushRegistered = { it in pushController.pushRegistrationState.value.registeredEnvironments },
            sendsPhoneAlerts = { runtime.frames.hostSupportsCapability(it, PhoneAlertPoster.PHONE_ALERTS_CAPABILITY) },
        ) { env, id ->
            _workspace.value.threads.firstOrNull { r -> r.environmentId == env && (r.id == id || r.id == HostScopedThreadId.format(env, id)) }?.title
        }
    }

    private val _workspace = MutableStateFlow(
        WorkspaceSnapshot(
            connectionState = CoreConnectionState.Disconnected, activeEnvironmentName = null, accountInitial = "G",
            needsYouCount = 0, bots = emptyList(), threads = emptyList(), inboxItems = emptyList(),
            librarySections = emptyList(), hosts = emptyList(), cacheSummary = ClientCacheSummary(),
        ),
    )
    override val workspace: StateFlow<WorkspaceSnapshot> = _workspace.asStateFlow()
    override val supportsNewTaskCatalog: Boolean = true

    private val _pairingState = MutableStateFlow<PairingState>(PairingState.Ready)
    override val pairingState: StateFlow<PairingState> = _pairingState.asStateFlow()

    private val preferencesLock = Any()
    private val _preferences = MutableStateFlow(preferencesStore?.load() ?: AppPreferences())
    override val preferences: StateFlow<AppPreferences> = _preferences.asStateFlow()

    private lateinit var pairingController: LiveGoatCoreClientPairing
    private lateinit var hostConnector: LiveGoatCoreClientHostConnector

    internal val runtime = LiveGoatCoreClientRuntime(
        penChannel = penChannel,
        onAlertFrame = alertPoster?.let { p -> { env, raw -> p.onFrame(env, raw, _preferences.value.notificationPrivacy) } },
        bridge = bridge, workspaceFlow = _workspace, pairingFlow = _pairingState,
        threadFlows = threadFlows, streamingDeltaFlows = streamingDeltaFlows,
        hostLookup = { pairingController.getHost(it) }, allHostsProvider = { pairingController.allHosts() },
        reconnectHostCallback = { hostConnector.dialHost(it) }, ioDispatcher = ioDispatcher, clockMs = clockMs,
        cardsCursorStore = applicationContext?.let { ctx ->
            LiveGoatCoreClientCardsPolicy.createBoundedBaselineStore(
                ctx.applicationContext.getSharedPreferences(CARDS_CURSORS_PREFS_NAME, Context.MODE_PRIVATE),
            )
        },
    ).also { it.frames.usageAndCatalog.accentPreferences = ProviderAccentPreferences(alertContext ?: applicationContext) }

    private val penHttp = LiveGoatCoreClientHostConnector.createPenHttp(
        penChannel, runtime, { pairingController }, ioDispatcher, penHttpExecute ?: penHttpExecutorOverride,
    )
    private val botAvatarCache = LiveBotAvatarCache()
    private val optimisticAttachments = LiveOptimisticAttachmentCache(runtime)

    private val attachmentUploaderFactory: ((String) -> LiveAttachmentUpload)? =
        (openAttachmentStream ?: applicationContext?.let { it.contentResolver::openInputStream })?.let { opener ->
            runtime.attachmentUploader(opener, penHttp) { envId, tid, attId, name, mime, bytes ->
                optimisticAttachments.cache(envId, tid, attId, name, mime, bytes)
                surfaces.richContent.cacheOptimisticAttachment(envId, tid, attId, name, mime, bytes)
            }
        }

    internal val cloudAuthController = LiveGoatCoreClientHostConnector.createCloudAuthController(
        bridge, penChannel, secretStore, { pairingController }, penHttp, _workspace,
        { hostConnector.reconnectHostById(it) }, applicationContext, cloudLoginBaseUrl, cloudAllowLoopbackHttp,
        cloudHttpTransportOverride, browserLauncherOverride, ioDispatcher, clockMs,
    )

    private val sealedPush: SealedPushProvisioner? = secretStore?.let { SealedPushProvisioner(SealedPushStore(it)) }
    private val pushController = LiveGoatCoreClientHostConnector.createPushController(
        bridge, runtime, { pairingController }, cloudAuthController, pushGatewayOverride, ioDispatcher, sealedPush,
    )

    private val backgroundClose = BackgroundSocketClose(
        scope = runtime.scope,
        pushRegistered = pushController.pushRegistrationState.map { it.registeredEnvironments }.distinctUntilChanged(),
        connections = runtime.fastRecovery.connections,
        openConnections = runtime::connectedEnvironmentIds,
        sendsPhoneAlerts = { runtime.frames.hostSupportsCapability(it, PhoneAlertPoster.PHONE_ALERTS_CAPABILITY) },
        isBusy = { runtime.fastRecovery.isSending(it) || runtime.rpc.isWaiting(it) },
        close = { LiveGoatCoreClientRuntimeSocketLifecycle.closeInBackground(runtime, it) },
        reopen = ::dialInBackground,
    )

    private val roster = LiveBotRoster(
        runtime, workspace, { pairingController.getHost(it) != null },
        { hostConnector.reconnectHostById(it) }, penHttp, botAvatarCache,
    )
    private val richContent = LiveGoatRichContentHost(runtime, workspace, threadFlows, penHttp, secretStore)

    private val actions = LiveGoatCoreClientActions(
        runtime, bridge, _workspace, threadFlows, { pairingController.allHosts() }, clockMs,
        uploader = attachmentUploaderFactory,
        onAttachmentBoundToLogicalEnv = optimisticAttachments::aliasForLogicalEnv,
        answerAttachmentError = {
            applicationContext?.getString(si.goat.mobile.R.string.a8_composer_answer_files_unsupported)
                ?: "Files can't be attached to an answer yet. Answer without the file, then send the file as a normal message in this thread."
        },
    )

    init {
        applicationContext?.let { context -> runtime.alreadyAnsweredError = { context.getString(si.goat.mobile.R.string.b34_question_already_answered) } }
    }

    private val terminalsStore = LiveThreadsTerminalsStore(runtime)
    private val devSurfaces = LiveGoatCoreClientDevSurfaces(
        performRpc = { envId, method, params, cid -> runtime.performCanonicalRpc(envId, method, params, cid) },
        subscribeTopic = { scopeId, envId, topic, params -> runtime.subscribeOnHost(scopeId, envId, topic, params) },
        sendFireAndForget = { envId, frame -> runtime.sendFireAndForgetFrame(envId, frame) },
        terminalsStore = terminalsStore, terminalState = runtime.frames.terminalState, runtime = runtime,
        subscribeTopicWithId = { scopeId, envId, topic, params -> runtime.subscribeOnHostWithId(scopeId, envId, topic, params) },
        unsubscribeTopic = { envId, subId -> runtime.unsubscribeOnHost(envId, subId) },
    )
    private val liveSettingsSuite = LiveSettingsSuiteService(
        runtime = runtime, reconnectHost = { hostConnector.reconnectHostById(it) },
        removeHost = ::removeHost, switchActiveHost = ::switchActiveHost,
        updateHostConnection = { e, l, u -> hostConnector.updateHost(e, l, u) },
        addHostDirectAddress = { e, a -> hostConnector.addHostDirectAddress(e, a) },
        removeHostDirectAddress = { e, a -> hostConnector.removeHostDirectAddress(e, a) },
        pairedHostLookup = { pairingController.getHost(it) },
        contextProvider = { si.goat.mobile.features.settings.LiveSettingsSuiteRuntimeBindings.appContext ?: applicationContext ?: alertContext },
        liveViewHttpProvider = { this }, cloudCallsProvider = { this },
    )
    private val botServices = ConcurrentHashMap<Pair<String?, String?>, GoatBotFullService>()

    override val settingsSuite: SettingsSuiteService get() = liveSettingsSuite
    override fun goatBotFull(botId: String?, rosterEnvironmentId: String?): GoatBotFullService =
        botServices.computeIfAbsent(botId to rosterEnvironmentId) { (bId, envId) ->
            LiveGoatBotFullService(bId, envId, runtime, liveSettingsSuite, penHttp, botAvatarCache, attachmentUploaderFactory)
        }

    init {
        hostConnector = LiveGoatCoreClientHostConnector(
            bridge, runtime, _workspace, { pairingController }, pushController, botAvatarCache,
            terminalsStore, missingKeyText, { visible }, clockMs, sealedPush,
        )
        pairingController = LiveGoatCoreClientPairing(
            bridge = bridge, penChannel = penChannel, secretStore = secretStore,
            onPairingState = { _pairingState.value = it },
            onHostPaired = { host ->
                hostConnector.clearPhoneKeyProblem(host.environmentId)
                runtime.clearUserDisconnected(host.environmentId)
                try {
                    pairingController.saveActiveHostId(host.environmentId)
                    runtime.activeEnvironmentId = host.environmentId
                } finally {
                    runtime.rebuildHostList()
                }
            },
            onOpenManagedSocket = { host, identity -> runtime.openManagedSocket(host, identity) },
            ioDispatcher = ioDispatcher, clockMs = clockMs,
            approvalSigner = { applicationContext?.let(::AndroidBiometricApprovalSigner) },
        )
        pairingController.earlierRouting = liveSettingsSuite.earlierPullRequestRoutingImpl()
        runtime.pullRequestRouting = PullRequestRoutingPermissions(
            read = pairingController::getPullRequestRouting,
            write = { id, routing -> pairingHost.setPullRequestRouting(id, routing) },
        )
        hostDelegates.roster = roster; hostDelegates.actions = actions
        hostDelegates.push = pushController; hostDelegates.liveView = LiveGoatCoreClientLiveViewRpc(runtime, penHttp)
        surfaces.git = LiveGitHostCalls(runtime); surfaces.notes = LiveNotesHostCalls(runtime)
        surfaces.media = LiveMediaHostCalls(penHttp); surfaces.pullRequests = LivePullRequestCoreCalls(runtime)
        surfaces.richContent = LiveRichContentHost(runtime, penHttp); surfaces.terminals = terminalsStore

        sealedPush?.let { keys -> runtime.onPushSealKey = { env, socket, raw -> LiveGoatCoreClientHostConnector.onPushSealKey(runtime, keys, env, socket, raw) } }
        runtime.frames.onTerminalFrame = terminalsStore::handleInboundTerminalFrame
        runtime.onInboundBinaryFrame = { envId, payload -> terminalsStore.handleInboundTerminalBinaryFrame(envId, payload) != null }
        runtime.frames.onCardsCaughtUp = { envId -> runtime.firstCards.noteShown(envId); terminalsStore.onCardsCaughtUp(envId); maybeSendSetPushPolicy(envId) }
        runtime.frames.onHostStatusUpdated = { envId, status -> roster.onHostStatusUpdated(envId, status); maybeSendSetPushPolicy(envId) }
        runtime.frames.onEnvironmentDisconnectedCallback = { envId ->
            pushPolicySentSocketByEnv.remove(envId)
            remoteProvidersSentSocketByKey.keys.removeAll { it.startsWith("$envId::") }
            runtime.rpc.clearHostGateFlags(envId)
            terminalsStore.onEnvironmentDisconnected(envId)
        }
        runtime.outboxSync.onEnsureRemoteProviders = ::ensureRemoteProvidersSubscribed
        runtime.waitingReads.onDue = runtime.readMarks::resume
        applicationContext?.applicationContext?.let { ctx ->
            runtime.outboxSync.appStorageDirsProvider = { listOfNotNull(ctx.filesDir, ctx.cacheDir) }
            runtime.outboxSync.uploads.attach(ctx)
            runtime.waitingReads.attach(ctx)
            runtime.outboxSync.quoteForms.attach(ctx)
        }
        runtime.frames.onArtifactFrame = { envId, frame -> richContent.handleArtifactUpdatedFrame(envId, frame) }
        runtime.frames.onRecordAttachmentThread = { envId, tid, attId ->
            optimisticAttachments.recordThread(envId, tid, attId)
            surfaces.richContent.recordAttachmentThread(envId, tid, attId)
        }
        runtime.frames.onAttentionFrame = alertPoster?.let { p -> { env, raw -> p.onAttention(env, raw, _preferences.value.notificationPrivacy) } }
        runtime.frames.onPushTargetAvailable = applicationContext?.let { ctx -> { env -> GoatPushMessageHandler.syncTokenForClient(ctx, this, environmentId = env) } }

        surfaces.cloudAndNewTask = LiveCloudAndNewTaskCalls(
            runtime, actions, cloudAuthController, { hostConnector.reconnectHostById(it) }, ::loadUsageSummary, attachmentUploaderFactory,
        )
        surfaces.inboxAndThreads = LiveInboxAndThreadsActions(runtime, actions)
        surfaces.threadsAndFleet = LiveThreadsAndFleetClients(runtime, actions, surfaces.cloudAndNewTask, ::switchActiveHost, ::loadMoreThreads)
        surfaces.libraryAndMemory = LiveLibraryAndMemoryClients(runtime, surfaces.richContent)

        runCatching { bridge.subscribeWake { _, _ -> runtime.scheduleDrain() } }
        runtime.paintHotShellFromCache()
        hostConnector.startStartupDialing()
        runtime.scheduleDrain()
    }

    override val pairingHost: PairingHost by lazy { hostConnector.buildPairingHost(workspace, cloudAuthController) }
    internal fun phoneIdentityFor(host: si.goat.mobile.core.transport.PersistedPairedHost): si.goat.mobile.core.ffi.PenPhoneIdentityRecord = pairingController.phoneIdentityFor(host)
    fun ffiMetricsSnapshot(): FfiBoundaryMetricsSnapshot = runCatching { bridge.ffiMetrics() }.getOrDefault(FfiBoundaryMetricsSnapshot())
    internal fun scheduleDrain() = runtime.scheduleDrain()
    internal fun hasPendingReconnectTimer(environmentId: String): Boolean = runtime.reconnect.hasPendingTimer(environmentId)

    // ---- Thread Observation ----

    override fun threadKey(environmentId: String, threadId: String): String {
        val parsed = HostScopedThreadId.parse(threadId)
        val remote = MobileWireFfi.parseRemoteThreadId(parsed.threadId) ?: MobileWireFfi.parseRemoteThreadId(threadId.trim())
        return if (remote != null) {
            val env = LiveGoatCoreClientProjections.canonicalizeMachineNodeId(remote.machineNodeId, runtime.frames.localNodeIdToEnvironmentIdSnapshot())
                ?: remote.machineNodeId
            HostScopedThreadId.format(env, remote.rawThreadId)
        } else HostScopedThreadId.format(environmentId, parsed.threadId)
    }

    override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val flow = threadFlows.getOrPut(scoped.compositeId) { MutableStateFlow(runtime.defaultThreadSnapshot(scoped.compositeId)) }
        runtime.touchThreadFlow(scoped.compositeId)
        if (scoped.environmentId.isNotEmpty() && scoped.threadId.isNotEmpty()) {
            showSurface(scoped.environmentId, scoped.threadId)
            ensureRemoteProvidersForEnvironment(scoped.environmentId)
            runtime.subscribeForScreen(scoped)
            runtime.setActiveThreadPresence(scoped.environmentId, scoped.threadId)
        }
        runtime.evictIdleThreadFlowsIfNeeded()
        return flow.asStateFlow()
    }

    override fun observeStreamingDelta(threadId: String): StateFlow<String> =
        streamingDeltaFlows.getOrPut(runtime.resolveScopedThreadId(threadId).compositeId) { MutableStateFlow("") }.asStateFlow()

    // ---- Workspace, Pairing, Inbox, Composer & Outbox ----

    override suspend fun refreshWorkspace() = hostConnector.refreshWorkspace()
    override suspend fun submitPairingLink(rawLink: String) = pairingController.submitPairingLink(rawLink)
    override suspend fun switchActiveHost(hostId: String): CoreActionResult =
        hostConnector.switchActiveHost(hostId).also { ensureRemoteProvidersForEnvironment(hostId) }
    override suspend fun disconnectHost(hostId: String) = hostConnector.disconnectHost(hostId)
    override suspend fun removeHost(hostId: String) = hostConnector.removeHost(hostId)
    override suspend fun reconnectActiveHost(): CoreActionResult =
        runtime.activeEnvironmentId?.let { hostConnector.reconnectHostById(it) } ?: CoreActionResult.Unavailable("No host selected.")

    override suspend fun createThread(title: String?, botId: String?) = actions.createThread(title, botId)
    override suspend fun toggleThreadPin(threadId: String) = actions.toggleThreadPin(threadId)
    override suspend fun setThreadArchived(threadId: String, archived: Boolean) = actions.setThreadArchived(threadId, archived)
    override suspend fun loadMoreThreads() = actions.loadMoreThreads()
    override suspend fun respondToInboxItem(itemId: String, approve: Boolean) = surfaces.inboxAndThreads.respondToInboxItem(itemId, approve)
    override suspend fun answerInboxQuestion(itemId: String, answer: String) = surfaces.inboxAndThreads.answerInboxText(itemId, answer.trim())
    override suspend fun snoozeInboxItem(itemId: String, durationLabel: String) = actions.snoozeInboxItem(itemId, durationLabel)
    override suspend fun unsnoozeInboxItem(itemId: String) = actions.unsnoozeInboxItem(itemId)
    override suspend fun markInboxItemRead(itemId: String) = actions.markInboxItemRead(itemId)
    override suspend fun markAllInboxRead() = actions.markAllInboxRead()
    override suspend fun sendMessage(threadId: String, text: String) = sendMessageWithOptions(threadId, text, ComposerSelection(), emptyList())
    override suspend fun sendMessageWithOptions(threadId: String, text: String, selection: ComposerSelection, attachments: List<ComposerAttachment>) =
        actions.sendMessageWithOptions(threadId, text, selection, attachments)
    override suspend fun stopThreadRun(threadId: String) = actions.stopThreadRun(threadId)
    override suspend fun updateComposerSelection(threadId: String, selection: ComposerSelection) = actions.updateComposerSelection(threadId, selection)
    override suspend fun respondToResend(threadId: String, requestId: String, resend: Boolean) = actions.respondToResend(threadId, requestId, resend)
    override suspend fun respondToApproval(threadId: String, requestId: String, decision: ProviderApprovalDecision) = actions.respondToApproval(threadId, requestId, decision)
    override suspend fun loadWholeApproval(threadId: String, requestId: String) = runtime.loadWholeApproval(threadId, requestId)
    override suspend fun submitUserInput(threadId: String, requestId: String, answers: Map<String, List<String>>) = actions.submitUserInput(threadId, requestId, answers)
    override suspend fun submitUserInputWithAttachments(threadId: String, requestId: String, answers: Map<String, List<String>>, attachmentsByQuestionId: Map<String, List<ComposerAttachment>>) =
        actions.submitUserInput(threadId, requestId, answers, attachmentsByQuestionId)
    override suspend fun dismissUserInput(threadId: String, requestId: String) = actions.dismissUserInput(threadId, requestId)
    override suspend fun respondToInlineApproval(threadId: String, approvalId: String, approve: Boolean) = actions.respondToInlineApproval(threadId, approvalId, approve)
    override suspend fun answerInlineAsk(threadId: String, askId: String, answer: String, attachments: List<ComposerAttachment>) =
        actions.answerInlineAsk(threadId, askId, answer, attachments)
    override suspend fun answerQuestionInWords(threadId: String, askId: String, answer: String, listed: UserInputQuestion?) =
        actions.answerInlineAsk(threadId, askId, answer, isQuestion = true, listed = listed)
    override suspend fun dismissInlineAsk(threadId: String, askId: String) = actions.dismissInlineAsk(threadId, askId)
    override suspend fun retryOutboxItem(threadId: String, outboxId: String) = thenSendWaiting(outboxId) { actions.retryOutboxItem(threadId, outboxId) }
    override suspend fun cancelOutboxItem(threadId: String, outboxId: String) = thenSendWaiting(outboxId) { actions.cancelOutboxItem(threadId, outboxId) }

    /** The messages behind this one waited for it, so they go out now. */
    private suspend fun thenSendWaiting(outboxId: String, action: suspend () -> CoreActionResult): CoreActionResult {
        val carrier = runtime.bridge.listOutboxEntries(null).firstOrNull { it.entryId == outboxId }?.environmentId
        return action().also { if (carrier != null) LiveGoatBotOutbox.drain(runtime, carrier) }
    }

    override suspend fun promoteQueuedToSteer(threadId: String, inputId: String) = actions.promoteQueuedToSteer(threadId, inputId)
    override suspend fun loadOlderThreadHistory(threadId: String) = runtime.loadOlderThreadHistory(threadId)

    override suspend fun clearThreadUnreadBelow(threadId: String): CoreActionResult {
        threadFlows[runtime.resolveScopedThreadId(threadId).compositeId]?.update { c -> if (c == null || c.unreadBelowCount == 0) c else c.copy(unreadBelowCount = 0) }
        return CoreActionResult.Accepted
    }

    override suspend fun loadThreadAttachment(environmentId: String, threadId: String?, attachmentId: String): HostCallResult<HostMediaPayload> {
        optimisticAttachments.lookup(environmentId, attachmentId)?.let { return HostCallResult.Success(it) }
        return richContent.loadThreadAttachment(environmentId, optimisticAttachments.resolveThreadId(environmentId, threadId, attachmentId), attachmentId)
    }

    // ---- Preferences, Cache, Dev Surfaces, Usage & NewTask ----

    override suspend fun updateAppTheme(mode: AppThemeMode) = updatePreferences { it.copy(themeMode = mode) }
    @Suppress("DEPRECATION")
    override suspend fun setThemeId(themeId: String) = updatePreferences { it.withThemeId(themeId) }
    override suspend fun setThemeIdForAppearance(darkTheme: Boolean, themeId: String) = updatePreferences { it.withThemeIdForAppearance(darkTheme, themeId) }
    override suspend fun setDynamicColorEnabled(enabled: Boolean) = updatePreferences { it.withDynamicColorEnabled(enabled) }
    override suspend fun setNotificationPrivacy(mode: NotificationPrivacyMode) = updatePreferences { it.copy(notificationPrivacy = mode) }

    private fun updatePreferences(transform: (AppPreferences) -> AppPreferences): CoreActionResult {
        synchronized(preferencesLock) {
            val next = transform(_preferences.value); _preferences.value = next; preferencesStore?.save(next)
        }
        return CoreActionResult.Accepted
    }

    override suspend fun clearVolatileCache(): CoreActionResult {
        bridge.clearVolatileCache()
        _workspace.update { it.copy(cacheSummary = it.cacheSummary.copy(volatileBytes = 0L, durableMetadataPreserved = true, lastClearedLabel = "Just now")) }
        return CoreActionResult.Accepted
    }

    override suspend fun loadDiffSnapshot(threadId: String?, scope: DiffScope) = devSurfaces.loadDiffSnapshot(threadId, scope)
    override suspend fun loadDiffFile(threadId: String?, scope: DiffScope, path: String) = devSurfaces.loadDiffFile(threadId, scope, path)
    override suspend fun toggleDiffFileReviewed(threadId: String?, scope: DiffScope, path: String) = devSurfaces.toggleDiffFileReviewed(threadId, scope, path)
    override suspend fun loadDiffReviewComments(threadId: String?, path: String) = devSurfaces.loadDiffReviewComments(threadId, path)
    override suspend fun loadFilesSnapshot(threadId: String?, dirPath: String) = devSurfaces.loadFilesSnapshot(threadId, dirPath)
    override suspend fun setDirectoryExpanded(threadId: String?, dirPath: String, expanded: Boolean) = devSurfaces.loadFilesSnapshot(threadId, dirPath)
    override suspend fun loadFilePreview(threadId: String?, path: String, startLine: Int, endLine: Int) = devSurfaces.loadFilePreview(threadId, path, startLine, endLine)
    override suspend fun searchFiles(threadId: String?, query: String, limit: Int) = devSurfaces.searchFiles(threadId, query, limit)
    override suspend fun invalidateFilePath(threadId: String?, path: String) = devSurfaces.loadFilesSnapshot(threadId, path)
    override suspend fun loadTerminalSnapshot(threadId: String?) = devSurfaces.loadTerminalSnapshot(threadId)
    override suspend fun selectTerminalSession(sessionId: String) = devSurfaces.selectTerminalSession(sessionId)
    override suspend fun createTerminalSession(threadId: String?, cwd: String?, title: String?) = devSurfaces.createTerminalSession(threadId, cwd, title)
    override suspend fun sendTerminalInput(sessionId: String, input: String) = devSurfaces.sendTerminalInput(sessionId, input)
    override suspend fun clearTerminalScrollback(sessionId: String) = devSurfaces.clearTerminalScrollback(sessionId)
    override suspend fun reconnectTerminalSession(sessionId: String) = devSurfaces.reconnectTerminalSession(sessionId)
    override suspend fun closeTerminalSession(sessionId: String) = devSurfaces.closeTerminalSession(sessionId)
    override suspend fun closeTerminal(environmentId: String, threadId: String, terminalId: String) =
        devSurfaces.closeTerminal(environmentId, threadId, terminalId)
    override fun observeTerminalSession(sessionId: String): StateFlow<TerminalSessionItem?> = runtime.frames.terminalState.observeSession(sessionId)
    override suspend fun resizeTerminalSession(sessionId: String, cols: Int, rows: Int, threadId: String?): CoreValueResult<TerminalDimensions> =
        devSurfaces.resizeTerminalSession(sessionId, cols, rows, threadId)
    override suspend fun handleOAuthCallback(callbackUrl: String) = cloudAuthController.completeOAuthCallback(callbackUrl)
    override suspend fun loadPullRequests(filter: PrFilter) = devSurfaces.loadPullRequests(filter)
    override suspend fun loadPullRequestDetail(prId: String) = devSurfaces.loadPullRequestDetail(prId)
    override suspend fun setPullRequestWatched(prId: String, watched: Boolean) = devSurfaces.setPullRequestWatched(prId, watched)
    override suspend fun performPullRequestAction(prId: String, action: PrActionKind) = devSurfaces.performPullRequestAction(prId, action)
    override suspend fun loadUsageSummary(window: UsageWindowRequest, environmentIds: Set<String>?, refresh: Boolean): CoreValueResult<UsageSnapshotData> =
        actions.loadUsageSummary(window, environmentIds, refresh)
    override suspend fun refreshUsageLimits(environmentIds: Set<String>?): CoreValueResult<UsageSnapshotData> =
        actions.loadUsageSummary(UsageWindowRequest("1970-01-01", "2099-12-31", "UTC"), environmentIds, refresh = true)

    override val newTaskCatalog: StateFlow<NewTaskCatalog> get() = surfaces.cloudAndNewTask.newTaskCatalog
    override suspend fun loadNewTaskModels(environmentId: String, projectId: String) = surfaces.cloudAndNewTask.loadNewTaskModels(environmentId, projectId)
    override suspend fun loadNewTaskBranches(environmentId: String, projectId: String, query: String, cursor: String?) = surfaces.cloudAndNewTask.loadNewTaskBranches(environmentId, projectId, query, cursor)
    override suspend fun checkoutNewTaskBranch(environmentId: String, projectId: String, branch: String) = surfaces.cloudAndNewTask.checkoutNewTaskBranch(environmentId, projectId, branch)
    override suspend fun startNewTask(request: NewTaskStartRequest) = surfaces.cloudAndNewTask.startNewTask(request)
    override suspend fun rememberNewTaskProject(ref: NewTaskProjectRef) = surfaces.cloudAndNewTask.rememberNewTaskProject(ref)
    override suspend fun findPullRequestThread(environmentId: String, projectId: String, repository: String, number: Int) = surfaces.cloudAndNewTask.findPullRequestThread(environmentId, projectId, repository, number)
    override suspend fun loadPullRequestHead(environmentId: String, projectId: String, repository: String, number: Int) = surfaces.cloudAndNewTask.loadPullRequestHead(environmentId, projectId, repository, number)
    override suspend fun prepareFleetStartAttachments(transportEnvironmentId: String, requestId: String, attachments: List<ComposerAttachment>) = surfaces.cloudAndNewTask.prepareFleetStartAttachments(transportEnvironmentId, requestId, attachments)
    override suspend fun startFleetThread(request: NewTaskFleetStartRequest) = surfaces.cloudAndNewTask.startFleetThread(request)
    override suspend fun reconnectNewTaskEnvironment(environmentId: String) = surfaces.cloudAndNewTask.reconnectNewTaskEnvironment(environmentId)
    override suspend fun openNewTaskFleetMachine(transportEnvironmentId: String, machineEnvironmentId: String) = surfaces.cloudAndNewTask.openNewTaskFleetMachine(transportEnvironmentId, machineEnvironmentId)
    override suspend fun rememberNewTaskExecutionMachine(hostEnvironmentId: String, machineEnvironmentId: String) = surfaces.cloudAndNewTask.rememberNewTaskExecutionMachine(hostEnvironmentId, machineEnvironmentId)
    override suspend fun loadPaletteProjects() = surfaces.cloudAndNewTask.loadPaletteProjects()
    override suspend fun searchThreadMessages(environmentIds: List<String>, query: String) = surfaces.cloudAndNewTask.searchThreadMessages(environmentIds, query)
    override suspend fun hostMemoryAvailable(environmentId: String) = surfaces.cloudAndNewTask.hostMemoryAvailable(environmentId)
    override suspend fun loadScopedUsageLedger(target: UsageScopedTarget, refresh: Boolean) = surfaces.cloudAndNewTask.loadScopedUsageLedger(target, refresh)
    override suspend fun consumeUsageResetCredit(environmentId: String, accountId: String, creditId: String?) = surfaces.cloudAndNewTask.consumeUsageResetCredit(environmentId, accountId, creditId)
    override suspend fun loadFleetUsageSnapshot() = surfaces.cloudAndNewTask.loadFleetUsageSnapshot()
    override suspend fun forkThreadFromMessage(threadId: String, messageId: String) = surfaces.cloudAndNewTask.forkThreadFromMessage(threadId, messageId)

    // ---- Presence, R-19B Peer Subscriptions, Lifecycle & Memory Trim ----

    override fun setActiveThreadPresence(environmentId: String, rawThreadId: String) = runtime.setActiveThreadPresence(environmentId, rawThreadId)

    override fun enterThread(environmentId: String, rawThreadId: String, screen: Any) {
        // A bot chat is not observed as a thread, and its turn needs a watched connection too.
        if (environmentId.isNotBlank() && rawThreadId.isNotBlank()) showSurface(environmentId, rawThreadId)
        runtime.enterThread(environmentId, rawThreadId, screen)
    }

    /** A link names the machine by its node, and the frames come from the paired computer. */
    private fun watchedEnvironmentId(environmentId: String): String =
        LiveGoatCoreClientProjections.canonicalizeMachineNodeId(environmentId, runtime.frames.localNodeIdToEnvironmentIdSnapshot()) ?: environmentId

    private fun showSurface(environmentId: String, rawThreadId: String) {
        val surface = NativeClientSurface.Thread(watchedEnvironmentId(environmentId), rawThreadId)
        lastForegroundSurface = surface
        runCatching { bridge.setActiveSurface(surface, clockMs()) }
    }

    override fun leaveThread(environmentId: String, rawThreadId: String, screen: Any) {
        if (runtime.leaveThread(environmentId, rawThreadId, screen)) leaveSurface(environmentId, rawThreadId)
    }

    override fun resubscribeThread(environmentId: String, rawThreadId: String) = runtime.resubscribeThread(environmentId, rawThreadId)

    override fun clearActiveThreadPresence(environmentId: String?, rawThreadId: String?) {
        if (runtime.clearActiveThreadPresence(environmentId, rawThreadId)) leaveSurface(environmentId, rawThreadId)
    }

    private fun leaveSurface(environmentId: String?, rawThreadId: String?) {
        val surface = lastForegroundSurface
        if (surface !is NativeClientSurface.Thread) return
        if (environmentId != null && (surface.environmentId != watchedEnvironmentId(environmentId) || (rawThreadId != null && surface.threadId != rawThreadId))) return
        // After a cancelled back gesture the page below leaves, and the one above never left.
        val left = runtime.threadScreens.newest()?.let { HostScopedThreadId.parse(it) }
        if (left != null) return showSurface(left.environmentId, left.threadId)
        lastForegroundSurface = NativeClientSurface.Workspace
        runCatching { bridge.setActiveSurface(NativeClientSurface.Workspace, clockMs()) }
    }

    internal fun shouldIncludeRemoteForHost(environmentId: String): Boolean =
        LiveGoatCoreClientCardsStore.shouldIncludeRemoteCards(environmentId, runtime.activeEnvironmentId, pairingController.allHosts().map { it.environmentId })

    internal fun shouldSubscribeFullFleetForHost(environmentId: String): Boolean =
        LiveGoatCoreClientCardsStore.shouldSubscribeFullFleet(environmentId, runtime.activeEnvironmentId, pairingController.allHosts().map { it.environmentId })

    /** Plans canonical R-19B remote peer subscriptions via Rust `remote_catalog_plan_peer_subscriptions`. */
    internal fun planRemotePeerSubscriptions(
        transportEnvId: String,
        peers: List<RustRemoteFleetPeerInput>,
        requestedTopics: List<RustRemoteSubscriptionTopic>,
        activeSubscriptions: List<RustActiveRemoteSubscription> = emptyList(),
        capabilities: RustRemoteSubscriptionCapabilities = RustRemoteSubscriptionCapabilities(),
        transportMode: RustRemoteSubscriptionTransportMode = RustRemoteSubscriptionTransportMode.HUB_RELAYED,
    ): RustRemoteSubscriptionPlan? = MobileWireFfi.remoteCatalogPlanPeerSubscriptions(
        transportEnvId, peers, capabilities, requestedTopics, activeSubscriptions, transportMode,
    )

    internal fun ensureRemoteProvidersSubscribed(transportEnvId: String, machineRef: JSONObject) {
        val remoteNodeId = (machineRef.opt("nodeId") as? String)?.trim().orEmpty()
        if (transportEnvId.isBlank() || remoteNodeId.isEmpty() || remoteNodeId == transportEnvId) return
        val attached = runtime.resolveAttachedSocket(transportEnvId) ?: return
        val scopeId = "ws:providers:remote:$transportEnvId:$remoteNodeId"
        val dedupKey = "$transportEnvId::$remoteNodeId"
        if (remoteProvidersSentSocketByKey[dedupKey] == attached.socketId) return
        val existingSubId = runtime.rpcCoordinator.subscriptionIdForScope(transportEnvId, scopeId)
        if (existingSubId != null) {
            remoteProvidersSentSocketByKey[dedupKey] = attached.socketId
            return
        }
        val displayName = MobileWireFfi.sanitizeDisplayName(machineRef.opt("name") as? String) ?: remoteNodeId
        val gateFlags = runtime.rpc.hostGateFlagsFor(transportEnvId)
        val caps = RustRemoteSubscriptionCapabilities(
            // Rust `remote_subs.rs` gates `Providers` on `remote_settings == true`; default to true
            // until explicit `host_status` gate flags arrive for this transport environment.
            remoteSettings = gateFlags?.remoteSettings ?: true,
            remoteMemory = gateFlags?.remoteMemory ?: false,
        )
        val plan = planRemotePeerSubscriptions(
            transportEnvId = transportEnvId,
            peers = listOf(RustRemoteFleetPeerInput(remoteNodeId, displayName, enabled = true, reachability = RustRemotePeerReachability.REACHABLE)),
            requestedTopics = listOf(RustRemoteSubscriptionTopic.PROVIDERS),
            activeSubscriptions = emptyList(),
            capabilities = caps,
        )
        val wireParams = if (plan != null) {
            val planned = plan.subscribe.firstOrNull { it.topic == RustRemoteSubscriptionTopic.PROVIDERS } ?: return
            val plannedMachine = runCatching { JSONObject(planned.wireJson).optJSONObject("machine") }.getOrNull()
                ?: JSONObject().put("nodeId", planned.nodeId).put("name", planned.displayName)
            JSONObject().put("machine", plannedMachine)
        } else {
            if (!MobileWireFfi.isValidWireMachineId(remoteNodeId)) return
            JSONObject().put("machine", JSONObject().put("nodeId", remoteNodeId).put("name", displayName))
        }
        if (remoteProvidersSentSocketByKey.put(dedupKey, attached.socketId) == attached.socketId) return
        if (!runtime.subscribeOnHost(scopeId, transportEnvId, TOPIC_SUBSCRIBE_PROVIDERS, wireParams)) {
            remoteProvidersSentSocketByKey.remove(dedupKey, attached.socketId)
        }
    }

    private fun ensureRemoteProvidersForEnvironment(environmentId: String?) {
        val target = environmentId?.trim().orEmpty().ifEmpty { return }
        val (transportEnv, machineRef) = runtime.resolveTransportAndMachine(target)
        if (transportEnv != null && machineRef != null) ensureRemoteProvidersSubscribed(transportEnv, machineRef)
    }

    private fun maybeSendSetPushPolicy(environmentId: String) {
        val attached = runtime.resolveAttachedSocket(environmentId) ?: return
        if (!runtime.frames.hostSupportsCapability(environmentId, LiveGoatCoreClientCardsStore.CAPABILITY_PUSH_V1)) return
        if (pushPolicySentSocketByEnv.put(environmentId, attached.socketId) == attached.socketId) return
        val frame = LiveGoatCoreClientCardsStore.buildSetPushFrameIfSupported(setOf(LiveGoatCoreClientCardsStore.CAPABILITY_PUSH_V1)) ?: return
        if (!runtime.sendFireAndForgetFrame(environmentId, frame)) pushPolicySentSocketByEnv.remove(environmentId, attached.socketId)
    }

    override fun willResignActive() { if (!bridgeLifecycleOwnedByDriver) runCatching { bridge.willResignActive(clockMs()) } }

    override fun didEnterBackground() {
        visible = false; runtime.markBackgrounded(); runtime.reportVisibility(false); runtime.setForeground(false)
        backgroundClose.onBackground()
        if (quiescedInBackground.compareAndSet(false, true)) {
            bridgeResumed.set(false)
            runCatching {
                bridge.setActiveSurface(NativeClientSurface.Background, clockMs())
                if (!bridgeLifecycleOwnedByDriver) bridge.quiesceAndClose(deadlineMs = 20L, nowMs = clockMs())
            }
        }
    }

    private fun ensureBridgeResumed() {
        if (!bridgeLifecycleOwnedByDriver && bridgeResumed.compareAndSet(false, true) && runCatching { bridge.resumeWrites(clockMs()) }.isFailure) {
            bridgeResumed.set(false)
        }
    }

    override fun willEnterForeground() {
        visible = true; quiescedInBackground.set(false); runtime.reportVisibility(true); ensureBridgeResumed()
    }

    override fun didBecomeActive() {
        backgroundClose.onForeground()
        visible = true; quiescedInBackground.set(false); runtime.reportVisibility(true); runtime.setForeground(true)
        ensureBridgeResumed(); runCatching { bridge.setActiveSurface(lastForegroundSurface, clockMs()) }
        runtime.retryOfflineHostsImmediately(reason = "foreground"); runtime.probeConnectedSocketsOnForeground(); runtime.scheduleDrain()
    }

    /**
     * Runs [answer] for a notification that the person answers from the shade, where the app does not run and its connection may be
     * closed. Connects first, for [timeoutMs] at most: the answer itself then says what is wrong. The connection stays until it is done.
     */
    internal suspend fun <T> withConnectionForAnswer(environmentId: String, timeoutMs: Long, answer: suspend () -> T): T {
        // A machine behind a hub is answered over the hub, which is known also while it is not connected.
        val carrier = runtime.resolveRouteTarget(environmentId)?.transportEnvironmentId ?: environmentId
        return backgroundClose.holding(carrier) { answerConnection.whileConnected(carrier, timeoutMs, answer) }
    }
    private val answerConnection = LiveAnswerConnection(runtime, ::dialInBackground)

    /** Leaves the hub role and a computer that the person disconnected alone, unlike [LiveGoatCoreClientHostConnector.reconnectHostById]. */
    private fun dialInBackground(environmentId: String) {
        val host = pairingController.getHost(environmentId) ?: return
        if (runtime.hasPendingSocket(environmentId) || runtime.reconnect.isUserDisconnected(environmentId)) return
        hostConnector.tryDial(host, explicitDemand = true)
    }

    /** Wi-Fi to 5G and back: connected sockets prove themselves and dial replacements; `isPathChange=false` is initial boot. */
    fun onNetworkAvailable(isPathChange: Boolean = true) {
        runtime.reconnect.setNetworkOffline(false)
        if (isPathChange) runCatching { bridge.noteNetworkChanged() } // Before any dial asks for direct addresses again.
        runtime.fastRecovery.onNetworkChanged()
        if (visible && isPathChange) runtime.linkHealth.onNetworkPathChange()
        runtime.retryOfflineHostsImmediately(reason = "network", supersedePending = false)
        if (visible) runtime.fastRecovery.probeAll()
    }
    fun onNetworkLost() = NetworkConnectivityPolicy.handleTotalNetworkLoss(runtime)
    internal fun hasHealthyForegroundConnections(): Boolean = NetworkConnectivityPolicy.hasHealthyForegroundConnections(runtime)

    override fun onUiHidden() {
        runtime.evictIdleThreadFlowsIfNeeded()
        if (!bridgeMemoryOwnedByDriver) runCatching { bridge.trimMemory(keepActiveSurface = true) }
    }

    override fun onTrimMemory(androidLevel: Int, severity: MemoryPressureLevel) {
        val cap = if (severity == MemoryPressureLevel.CRITICAL) 2 else LiveGoatCoreClientRuntime.MAX_CACHED_THREAD_FLOWS
        runtime.evictIdleThreadFlowsIfNeeded(maxEntries = cap)
        botAvatarCache.clearMemory(); RichMarkdownBlockCache.clear(); ThreadMarkdownBlockCache.clear()
        ThreadMessageParseCache.clear(); ThreadDeliverySourceResolver.clearCache()
        if (!bridgeMemoryOwnedByDriver) runCatching { bridge.trimMemory(keepActiveSurface = severity != MemoryPressureLevel.CRITICAL) }
    }

    companion object {
        private const val CARDS_CURSORS_PREFS_NAME: String = "goat2_cards_cursors_v1"
        const val TOPIC_SUBSCRIBE_CARDS: String = "subscribe_cards"
        const val TOPIC_SUBSCRIBE_PROJECTS: String = "subscribe_projects"
        const val TOPIC_SUBSCRIBE_PROVIDERS: String = "subscribe_providers"
        const val TOPIC_SUBSCRIBE_USAGE: String = "subscribe_usage"
        const val TOPIC_SUBSCRIBE_INBOX: String = "subscribe_inbox"
        const val TOPIC_SUBSCRIBE_FLEET: String = "subscribe_fleet"
        const val TOPIC_SUBSCRIBE_FLEET_SUMMARY: String = "subscribe_fleet_summary"
        const val TOPIC_SUBSCRIBE_SETTINGS: String = "subscribe_settings"
        const val TOPIC_SUBSCRIBE_HOST_STATUS: String = "subscribe_host_status"
        const val TOPIC_SUBSCRIBE_THREAD: String = "subscribe_thread"
        const val METHOD_READ_PAGE: String = "read_page"
        const val METHOD_START_THREAD: String = "start_thread"
        const val METHOD_CHANGE_THREAD: String = "change_thread"
        const val METHOD_QUERY_USAGE: String = "query_usage"
        const val METHOD_STOP_THREAD: String = "stop_thread"
        const val METHOD_PIN_THREAD: String = "pin_thread"
        const val METHOD_UNPIN_THREAD: String = "unpin_thread"
        const val METHOD_ARCHIVE_THREAD: String = "archive_thread"
        const val METHOD_SEND_INPUT: String = "send_input"
        const val METHOD_CANCEL_QUEUED: String = "cancel_queued"
        const val METHOD_RESOLVE_REQUEST: String = "resolve_request"
        const val METHOD_SNOOZE_THREAD: String = "snooze_thread"
        const val METHOD_UNSNOOZE_THREAD: String = "unsnooze_thread"
        const val METHOD_MARK_READ: String = "mark_read"
    }
}
