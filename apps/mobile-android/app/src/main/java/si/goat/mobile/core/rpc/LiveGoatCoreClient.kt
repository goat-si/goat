package si.goat.mobile.core.rpc

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import si.goat.mobile.features.pairing.pairing.LivePairingHost
import si.goat.mobile.features.pairing.pairing.PairingHost
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.features.artifacts.ArtifactParityHost
import si.goat.mobile.features.bots.chat.GoatBotFullService
import si.goat.mobile.features.prs.data.PullRequestCoreCalls
import si.goat.mobile.features.settings.SettingsSuiteService
import si.goat.mobile.app.GoatLifecycleParticipant
import si.goat.mobile.app.GoatMemoryTrimParticipant
import si.goat.mobile.app.MemoryPressureLevel
import java.io.InputStream
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.storage.AppPreferencesStore
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.core.media.ArtifactDeleted
import si.goat.mobile.core.media.ArtifactDetail
import si.goat.mobile.core.media.ArtifactKeyValueStore
import si.goat.mobile.core.media.ArtifactListRead
import si.goat.mobile.core.media.ArtifactText
import si.goat.mobile.core.media.ArtifactWrite
import si.goat.mobile.features.bots.BotCreationProfile
import si.goat.mobile.features.threads.ChatApprovalBinding
import si.goat.mobile.core.auth.ClientCacheSummary
import si.goat.mobile.core.push.ClientPresenceClient
import si.goat.mobile.core.auth.CloudAuthHttpTransport
import si.goat.mobile.features.threads.ComposerAttachHostCalls
import si.goat.mobile.features.threads.ComposerAttachment
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.devtools.DiffScope
import si.goat.mobile.core.media.EnvironmentLinkPhase
import si.goat.mobile.core.ffi.FfiBoundaryMetricsSnapshot
import si.goat.mobile.core.transport.FleetHubClient
import si.goat.mobile.features.git.GitHostCalls
import si.goat.mobile.features.bots.GoatBotLibraryClient
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.features.library.GoatLibraryClient
import si.goat.mobile.features.library.GoatMemoryClient
import si.goat.mobile.core.push.GoatPushMessageHandler
import si.goat.mobile.features.library.GoatRemoteMachinesSource
import si.goat.mobile.core.media.GoatRichContentHost
import si.goat.mobile.core.media.HeldThreadRef
import si.goat.mobile.core.media.HostCallResult
import si.goat.mobile.core.media.HostMediaPayload
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.storage.HostStorageFailure
import si.goat.mobile.features.inbox.InboxQueueClient
import si.goat.mobile.core.media.LiveAttachmentUpload
import si.goat.mobile.features.bots.LiveBotAvatarCache
import si.goat.mobile.features.bots.LiveBotRoster
import si.goat.mobile.core.auth.LiveCloudAndNewTaskCalls
import si.goat.mobile.core.auth.LiveCloudAuthAndQrController
import si.goat.mobile.core.push.LiveFcmPushController
import si.goat.mobile.features.git.LiveGitHostCalls
import si.goat.mobile.features.bots.LiveGoatBotFullService
import si.goat.mobile.features.devtools.LiveGoatCoreClientDevSurfaces
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect
import si.goat.mobile.core.media.LiveGoatRichContentHost
import si.goat.mobile.features.threads.LiveInboxAndThreadsActions
import si.goat.mobile.features.library.LiveLibraryAndMemoryClients
import si.goat.mobile.core.media.LiveMediaHostCalls
import si.goat.mobile.features.notes.LiveNotesHostCalls
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.features.prs.LivePullRequestCoreCalls
import si.goat.mobile.core.push.LivePushGateway
import si.goat.mobile.core.media.LiveRichContentHost
import si.goat.mobile.features.settings.LiveSettingsSuiteService
import si.goat.mobile.features.devtools.LiveTerminalStreamClient
import si.goat.mobile.core.transport.LiveThreadsAndFleetClients
import si.goat.mobile.features.devtools.LiveThreadsTerminalsStore
import si.goat.mobile.features.liveview.LiveViewHostRpc
import si.goat.mobile.core.media.MediaHostCalls
import si.goat.mobile.core.transport.MissingMigratedPhoneKeyException
import si.goat.mobile.core.auth.MobileOAuthContract
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.NativeClientSurface
import si.goat.mobile.core.models.NewTaskCatalog
import si.goat.mobile.core.models.NewTaskFleetStartRequest
import si.goat.mobile.core.models.NewTaskProjectRef
import si.goat.mobile.core.models.NewTaskStartRequest
import si.goat.mobile.features.notes.NotesHostCalls
import si.goat.mobile.core.auth.NotificationPrivacyMode
import si.goat.mobile.core.auth.OAuthCallbackClient
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.push.PenRelayPushGateway
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.core.push.PhoneAlertPoster
import si.goat.mobile.features.devtools.PrActionKind
import si.goat.mobile.features.devtools.PrFilter
import si.goat.mobile.features.threads.ProviderApprovalDecision
import si.goat.mobile.core.push.PushRegistrationClient
import si.goat.mobile.core.push.PushRegistrationState
import si.goat.mobile.features.devtools.TerminalDimensions
import si.goat.mobile.features.devtools.TerminalSessionItem
import si.goat.mobile.features.threads.ThreadControlOperationsClient
import si.goat.mobile.features.threads.ThreadDetailSnapshot
import si.goat.mobile.features.threads.ThreadExtendedActionsClient
import si.goat.mobile.features.threads.ThreadsListActionsClient
import si.goat.mobile.features.threads.ThreadsListClient
import si.goat.mobile.features.threads.ThreadsTerminalClient
import si.goat.mobile.core.media.TurnArtifactTarget
import si.goat.mobile.core.auth.UrlConnectionCloudAuthHttpTransport
import si.goat.mobile.features.usage.UsageScopedTarget
import si.goat.mobile.features.usage.UsageSnapshotData
import si.goat.mobile.features.usage.UsageWindowRequest
import si.goat.mobile.core.auth.Wave12GCloudCoreCalls
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.media.attachmentUploader
import si.goat.mobile.core.transport.markPhoneKeyMissing
import si.goat.mobile.core.transport.projectConnectedActiveHost
import si.goat.mobile.features.bots.string

/**
 * Real-hub `M1-INT` Megazord implementation of [GoatCoreClient] on Android.
 *
 * Implements all 5 priority E2E real-hub paths end-to-end against `NativeClientHandle`:
 * 1. Pairing (`PenPairingService` + `open_managed_socket` over Pen Noise IKpsk2)
 * 2. Thread list (hot-shell `shell-store.sqlite` paint + live `subscribe_cards`/`subscribe_inbox`)
 * 3. Thread feed (`set_active_surface` + `subscribe_thread` + `read_page` + `VisibleThreadDelta`)
 * 4. Message send (Rust send-first `ComposerOutboxHandle` + canonical `send_input` / reconnect flush)
 * 5. Inbox approvals & questions (canonical `resolve_request`, `snooze_thread`, `unsnooze_thread`, `mark_read`)
 */
class LiveGoatCoreClient private constructor(
    override val penChannel: PenChannel,
    private val bridge: NativeClientBridge,
    private val secretStore: SecureSecretStore?,
    ioDispatcher: CoroutineDispatcher,
    private val preferencesStore: AppPreferencesStore?,
    private val missingKeyText: (String) -> String,
    private val clockMs: () -> Long,
    applicationContext: android.content.Context?,
    private val alertContext: android.content.Context?,
    penHttpExecute: (suspend (JSONObject, ByteArray?) -> JSONObject)? = null,
    openAttachmentStream: ((android.net.Uri) -> InputStream?)? = null,
    private val surfaces: LiveGoatCoreClientSurfaces,
    private val cloudHttpTransportOverride: CloudAuthHttpTransport? = null,
    private val browserLauncherOverride: ((String) -> Boolean)? = null,
    private val pushGatewayOverride: LivePushGateway? = null,
    private val penHttpExecutorOverride: (suspend (JSONObject, ByteArray?) -> JSONObject)? = null,
    private val cloudLoginBaseUrl: String = MobileOAuthContract.DEFAULT_LOGIN_URL,
    private val cloudAllowLoopbackHttp: Boolean = false,
) : GoatCoreClient,
    GoatLifecycleParticipant,
    GoatMemoryTrimParticipant,
    GoatBotRosterClient,
    LiveTerminalStreamClient,
    PushRegistrationClient,
    ClientPresenceClient,
    OAuthCallbackClient,
    LiveViewHostRpc,
    ThreadExtendedActionsClient,
    GitHostCalls by surfaces,
    NotesHostCalls by surfaces,
    MediaHostCalls by surfaces,
    PullRequestCoreCalls by surfaces,
    GoatRichContentHost by surfaces,
    ArtifactParityHost by surfaces,
    Wave12GCloudCoreCalls by surfaces,
    ComposerAttachHostCalls by surfaces,
    InboxQueueClient by surfaces,
    ThreadsListActionsClient by surfaces,
    ThreadControlOperationsClient by surfaces,
    ThreadsTerminalClient by surfaces,
    ThreadsListClient by surfaces,
    FleetHubClient by surfaces,
    GoatLibraryClient by surfaces,
    GoatMemoryClient by surfaces,
    GoatBotLibraryClient by surfaces,
    GoatRemoteMachinesSource by surfaces {

    constructor(
        penChannel: PenChannel,
        bridge: NativeClientBridge,
        secretStore: SecureSecretStore? = null,
        ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
        preferencesStore: AppPreferencesStore? = null,
        missingKeyText: (String) -> String = { "Pair $it again." },
        clockMs: () -> Long = { System.currentTimeMillis() },
        applicationContext: android.content.Context? = null,
        alertContext: android.content.Context? = null,
        penHttpExecute: (suspend (JSONObject, ByteArray?) -> JSONObject)? = null,
        openAttachmentStream: ((android.net.Uri) -> InputStream?)? = null,
    ) : this(
        penChannel = penChannel,
        bridge = bridge,
        secretStore = secretStore,
        ioDispatcher = ioDispatcher,
        preferencesStore = preferencesStore,
        missingKeyText = missingKeyText,
        clockMs = clockMs,
        applicationContext = applicationContext,
        alertContext = alertContext,
        penHttpExecute = penHttpExecute,
        openAttachmentStream = openAttachmentStream,
        surfaces = LiveGoatCoreClientSurfaces(),
    )

    internal constructor(
        penChannel: PenChannel,
        bridge: NativeClientBridge,
        secretStore: SecureSecretStore? = null,
        ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
        preferencesStore: AppPreferencesStore? = null,
        clockMs: () -> Long = { System.currentTimeMillis() },
        applicationContext: android.content.Context? = null,
        alertContext: android.content.Context? = null,
        cloudHttpTransport: CloudAuthHttpTransport? = null,
        browserLauncher: ((String) -> Boolean)? = null,
        pushGateway: LivePushGateway? = null,
        penHttpExecutor: (suspend (JSONObject, ByteArray?) -> JSONObject)? = null,
        cloudLoginBaseUrl: String = MobileOAuthContract.DEFAULT_LOGIN_URL,
        cloudAllowLoopbackHttp: Boolean = false,
    ) : this(
        penChannel = penChannel,
        bridge = bridge,
        secretStore = secretStore,
        ioDispatcher = ioDispatcher,
        preferencesStore = preferencesStore,
        missingKeyText = { "Pair $it again." },
        clockMs = clockMs,
        applicationContext = applicationContext,
        alertContext = alertContext,
        surfaces = LiveGoatCoreClientSurfaces(),
        cloudHttpTransportOverride = cloudHttpTransport,
        browserLauncherOverride = browserLauncher,
        pushGatewayOverride = pushGateway,
        penHttpExecutorOverride = penHttpExecutor,
        cloudLoginBaseUrl = cloudLoginBaseUrl,
        cloudAllowLoopbackHttp = cloudAllowLoopbackHttp,
    )

    private val threadFlows = ConcurrentHashMap<String, MutableStateFlow<ThreadDetailSnapshot?>>()
    @Volatile private var visible = true
    @Volatile private var pushRegisteredFlag = false
    private val alertPoster = (alertContext ?: applicationContext)?.let { context ->
        PhoneAlertPoster(
            context = context.applicationContext,
            foreground = { visible },
            pushRegistered = { pushRegisteredFlag },
        ) { env, id ->
            _workspace.value.threads.firstOrNull { row ->
                row.environmentId == env && (row.id == id || row.id == HostScopedThreadId.format(env, id))
            }?.title
        }
    }

    private val streamingDeltaFlows = ConcurrentHashMap<String, MutableStateFlow<String>>()

    /** Machines restored from the RN app whose migrated key is unusable, with the message to show. */
    private val phoneKeyProblems = ConcurrentHashMap<String, String>()

    @Volatile
    private var lastForegroundSurface: NativeClientSurface = NativeClientSurface.Workspace

    private val _workspace = MutableStateFlow(
        WorkspaceSnapshot(
            connectionState = CoreConnectionState.Disconnected,
            activeEnvironmentName = null,
            accountInitial = "G",
            needsYouCount = 0,
            bots = emptyList(),
            threads = emptyList(),
            inboxItems = emptyList(),
            librarySections = emptyList(),
            hosts = emptyList(),
            cacheSummary = ClientCacheSummary(),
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

    internal val runtime = LiveGoatCoreClientRuntime(
        penChannel = penChannel,
        onAlertFrame = alertPoster?.let { poster -> { env, raw -> poster.onFrame(env, raw, _preferences.value.notificationPrivacy) } },
        bridge = bridge,
        workspaceFlow = _workspace,
        pairingFlow = _pairingState,
        threadFlows = threadFlows,
        streamingDeltaFlows = streamingDeltaFlows,
        hostLookup = { pairingController.getHost(it) },
        allHostsProvider = { pairingController.allHosts() },
        reconnectHostCallback = { host -> dialHost(host) },
        ioDispatcher = ioDispatcher,
        clockMs = clockMs,
    )

    private val penHttp = run {
        val exec = penHttpExecute ?: penHttpExecutorOverride
        if (exec != null) {
            LivePenHttp(
                channel = penChannel,
                hostFor = { pairingController.getHost(it) },
                identityFor = { pairingController.phoneIdentityFor(it) },
                socketFor = { runtime.resolveAttachedSocket(it)?.socketId },
                ioDispatcher = ioDispatcher,
                execute = exec,
            )
        } else {
            LivePenHttp(
                channel = penChannel,
                hostFor = { pairingController.getHost(it) },
                identityFor = { pairingController.phoneIdentityFor(it) },
                socketFor = { runtime.resolveAttachedSocket(it)?.socketId },
                ioDispatcher = ioDispatcher,
            )
        }
    }
    private val botAvatarCache = LiveBotAvatarCache()
    private val optimisticAttachmentLock = Any()
    private val optimisticAttachmentCache = LinkedHashMap<String, HostMediaPayload>(16, 0.75f, true)
    private var optimisticAttachmentTotalBytes: Long = 0L
    private val attachmentThreadByEnvKey = ConcurrentHashMap<String, String>()

    private fun recordLocalAttachmentThread(envId: String, threadId: String, attachmentId: String) {
        val env = envId.trim()
        val tid = HostScopedThreadId.parse(threadId, env).threadId.trim()
        val aid = attachmentId.trim()
        if (env.isNotEmpty() && tid.isNotEmpty() && aid.isNotEmpty()) {
            attachmentThreadByEnvKey["$env::$aid"] = tid
        }
    }

    private fun cacheLocalOptimisticAttachment(
        envId: String,
        threadId: String,
        attachmentId: String,
        name: String,
        mimeType: String,
        bytes: ByteArray,
    ) {
        recordLocalAttachmentThread(envId, threadId, attachmentId)
        if (bytes.isEmpty() || bytes.size.toLong() > 16L * 1024L * 1024L) return
        val key = "${envId.trim()}::${attachmentId.trim()}"
        val payload = HostMediaPayload(
            name = name.ifBlank { attachmentId },
            mimeType = mimeType.ifBlank { "application/octet-stream" },
            bytes = bytes.copyOf(),
            sourceUrl = "local://optimistic/$attachmentId",
        )
        synchronized(optimisticAttachmentLock) {
            optimisticAttachmentCache.remove(key)?.let { prev -> optimisticAttachmentTotalBytes -= prev.bytes.size.toLong() }
            optimisticAttachmentCache[key] = payload
            optimisticAttachmentTotalBytes += payload.bytes.size.toLong()
            val iter = optimisticAttachmentCache.entries.iterator()
            while (iter.hasNext() && (optimisticAttachmentCache.size > 24 || optimisticAttachmentTotalBytes > 32L * 1024L * 1024L)) {
                val eldest = iter.next()
                if (eldest.key == key) break
                optimisticAttachmentTotalBytes -= eldest.value.bytes.size.toLong()
                iter.remove()
            }
        }
    }

    private fun aliasOptimisticAttachmentForLogicalEnv(
        logicalEnvId: String,
        transportEnvId: String,
        rawThreadId: String,
        attachmentId: String,
    ) {
        recordLocalAttachmentThread(logicalEnvId, rawThreadId, attachmentId)
        if (logicalEnvId == transportEnvId) return
        val srcKey = "${transportEnvId.trim()}::${attachmentId.trim()}"
        val dstKey = "${logicalEnvId.trim()}::${attachmentId.trim()}"
        synchronized(optimisticAttachmentLock) {
            val payload = optimisticAttachmentCache[srcKey] ?: return
            optimisticAttachmentCache[dstKey] = payload
        }
    }

    private fun lookupLocalOptimisticAttachment(envId: String, attachmentId: String): HostMediaPayload? {
        val cleanId = attachmentId.trim()
        val directKey = "${envId.trim()}::$cleanId"
        val transportEnv = runtime.resolveRouteTarget(envId)?.transportEnvironmentId
        synchronized(optimisticAttachmentLock) {
            optimisticAttachmentCache[directKey]?.let { return it }
            if (!transportEnv.isNullOrBlank() && transportEnv != envId) {
                optimisticAttachmentCache["${transportEnv.trim()}::$cleanId"]?.let { return it }
            }
        }
        return null
    }

    private val attachmentUploaderFactory: ((String) -> LiveAttachmentUpload)? =
        (openAttachmentStream ?: applicationContext?.let { ctx -> ctx.contentResolver::openInputStream })
            ?.let { streamOpener ->
                runtime.attachmentUploader(streamOpener, penHttp) { envId, tid, attId, name, mime, bytes ->
                    cacheLocalOptimisticAttachment(envId, tid, attId, name, mime, bytes)
                    surfaces.richContent.cacheOptimisticAttachment(envId, tid, attId, name, mime, bytes)
                }
            }

    internal val cloudAuthController = LiveCloudAuthAndQrController(
        bridge = bridge,
        penChannel = penChannel,
        secretStore = secretStore,
        pairingControllerProvider = { pairingController },
        penHttp = penHttp,
        workspaceFlow = _workspace,
        onReconnectHost = ::reconnectHostById,
        applicationContext = applicationContext,
        loginBaseUrl = cloudLoginBaseUrl,
        allowLoopbackHttp = cloudAllowLoopbackHttp,
        httpTransport = cloudHttpTransportOverride ?: UrlConnectionCloudAuthHttpTransport(cloudAllowLoopbackHttp),
        browserLauncher = browserLauncherOverride ?: { url ->
            val ctx = applicationContext
            if (ctx == null) false else runCatching {
                val intent = android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse(url))
                    .addCategory(android.content.Intent.CATEGORY_BROWSABLE)
                    .addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK)
                ctx.startActivity(intent)
                true
            }.getOrDefault(false)
        },
        ioDispatcher = ioDispatcher,
        clockMs = clockMs,
    )

    private val pushController: LiveFcmPushController = LiveFcmPushController(
        gateway = pushGatewayOverride ?: PenRelayPushGateway(bridge, ioDispatcher),
        connectedEnvironments = { runtime.connectedEnvironmentIds() },
        pushTargetForEnvironment = { envId -> runtime.frames.pushTargetFor(envId) },
        noiseKeyForEnvironment = { envId ->
            val host = pairingController.getHost(envId)
            runCatching {
                if (host != null) pairingController.phoneIdentityFor(host).noiseKeyB64
                else pairingController.getOrCreatePhoneIdentity().noiseKeyB64
            }.getOrNull()
        },
        deviceIdForEnvironment = { envId ->
            runtime.frames.phoneIdFor(envId)?.takeIf { it.isNotBlank() }
                ?: pairingController.getHost(envId)?.deviceId?.takeIf { it.isNotBlank() }
                ?: runCatching { pairingController.getOrCreatePhoneIdentity().nodeId }.getOrDefault("android-phone")
        },
        entitlementProvider = { cloudAuthController.currentEntitlement() },
        onStateChanged = { nextState ->
            pushRegisteredFlag = nextState.registered
            runtime.reportPresenceForAll()
        },
    )
    private val roster = LiveBotRoster(runtime, workspace, { pairingController.getHost(it) != null },
        ::reconnectHostById, penHttp, botAvatarCache)

    private val richContent = LiveGoatRichContentHost(
        runtime = runtime,
        workspaceFlow = workspace,
        threadFlows = threadFlows,
        penHttp = penHttp,
        secretStore = secretStore,
    )

    override val botRoster get() = roster.botRoster
    override fun selectBotRosterMachine(id: String?) = roster.selectBotRosterMachine(id)
    override fun botCreationAvailability(id: String) = roster.botCreationAvailability(id)
    override fun botCreationCapabilities(environmentId: String) = roster.botCreationCapabilities(environmentId)
    override fun botCreationModels(environmentId: String) = roster.botCreationModels(environmentId)
    override suspend fun retryBotRoster() = roster.retryBotRoster()
    override suspend fun createBot(environmentId: String, name: String, purpose: String, avatar: String, requestId: String) =
        roster.createBot(environmentId, name, purpose, avatar, requestId)
    override suspend fun createBotWithProfile(environmentId: String, profile: BotCreationProfile, requestId: String) =
        roster.createBotWithProfile(environmentId, profile, requestId)
    override suspend fun botAvatarImage(environmentId: String, url: String) = roster.botAvatarImage(environmentId, url)
    override suspend fun generateBotAvatar(environmentId: String, prompt: String) = roster.generateBotAvatar(environmentId, prompt)
    override suspend fun uploadBotAvatar(environmentId: String, bytes: ByteArray, mimeType: String) =
        roster.uploadBotAvatar(environmentId, bytes, mimeType)

    private val actions = LiveGoatCoreClientActions(
        runtime = runtime,
        bridge = bridge,
        workspaceFlow = _workspace,
        threadFlows = threadFlows,
        allHostsProvider = { pairingController.allHosts() },
        clockMs = clockMs,
        uploader = attachmentUploaderFactory,
        onAttachmentBoundToLogicalEnv = ::aliasOptimisticAttachmentForLogicalEnv,
        answerAttachmentError = {
            applicationContext?.getString(si.goat.mobile.R.string.a8_composer_answer_files_unsupported)
                ?: "Files can't be attached to an answer yet. Answer without the file, then send the file as a normal message in this thread."
        },
    )

    private val terminalsStore = LiveThreadsTerminalsStore(runtime)

    private val devSurfaces = LiveGoatCoreClientDevSurfaces(
        performRpc = { envId, method, params, cid -> runtime.performCanonicalRpc(envId, method, params, cid) },
        subscribeTopic = { scopeId, envId, topic, params -> runtime.subscribeOnHost(scopeId, envId, topic, params) },
        sendFireAndForget = { envId, frame -> runtime.sendFireAndForgetFrame(envId, frame) },
        terminalsStore = terminalsStore,
        terminalState = runtime.frames.terminalState,
        runtime = runtime,
        subscribeTopicWithId = { scopeId, envId, topic, params -> runtime.subscribeOnHostWithId(scopeId, envId, topic, params) },
        unsubscribeTopic = { envId, subId -> runtime.unsubscribeOnHost(envId, subId) },
    )

    private val liveSettingsSuite = LiveSettingsSuiteService(
        runtime = runtime,
        reconnectHost = ::reconnectHostById,
        removeHost = ::removeHost,
        switchActiveHost = ::switchActiveHost,
    )
    private val botServices = ConcurrentHashMap<Pair<String?, String?>, GoatBotFullService>()

    override val settingsSuite: SettingsSuiteService get() = liveSettingsSuite

    override fun goatBotFull(botId: String?, rosterEnvironmentId: String?): GoatBotFullService =
        botServices.computeIfAbsent(botId to rosterEnvironmentId) { (bId, envId) ->
            LiveGoatBotFullService(
                botId = bId,
                rosterEnvironmentId = envId,
                runtime = runtime,
                settingsService = liveSettingsSuite,
                penHttp = penHttp,
                avatarCache = botAvatarCache,
                uploader = attachmentUploaderFactory,
            )
        }

    init {
        pairingController = LiveGoatCoreClientPairing(
            bridge = bridge,
            penChannel = penChannel,
            secretStore = secretStore,
            onPairingState = { _pairingState.value = it },
            onHostPaired = { host ->
                // A native (re-)pairing replaces any unusable migrated key for this machine.
                phoneKeyProblems.remove(host.environmentId)
                runtime.clearUserDisconnected(host.environmentId)
                try {
                    pairingController.saveActiveHostId(host.environmentId)
                    runtime.activeEnvironmentId = host.environmentId
                } finally {
                    // The pairing was stored even when saving the separate active preference failed.
                    runtime.rebuildHostList()
                }
            },
            onOpenManagedSocket = { host, identity -> runtime.openManagedSocket(host, identity) },
            ioDispatcher = ioDispatcher,
            clockMs = clockMs,
        )
        surfaces.git = LiveGitHostCalls(runtime)
        surfaces.notes = LiveNotesHostCalls(runtime)
        surfaces.media = LiveMediaHostCalls(penHttp)
        surfaces.pullRequests = LivePullRequestCoreCalls(runtime)
        surfaces.richContent = LiveRichContentHost(runtime, penHttp)
        surfaces.terminals = terminalsStore
        runtime.frames.onTerminalFrame = terminalsStore::handleInboundTerminalFrame
        runtime.frames.onRecordAttachmentThread = { envId, tid, attId ->
            recordLocalAttachmentThread(envId, tid, attId)
            surfaces.richContent.recordAttachmentThread(envId, tid, attId)
        }
        runtime.frames.onAttentionFrame = alertPoster?.let { poster ->
            { env, raw -> poster.onAttention(env, raw, _preferences.value.notificationPrivacy) }
        }
        runtime.frames.onPushTargetAvailable = applicationContext?.let { ctx ->
            { env -> GoatPushMessageHandler.syncTokenForClient(ctx, this, environmentId = env) }
        }
        surfaces.cloudAndNewTask = LiveCloudAndNewTaskCalls(
            runtime = runtime,
            actions = actions,
            cloudAuth = cloudAuthController,
            reconnectHost = ::reconnectHostById,
            loadUsageSummary = ::loadUsageSummary,
        )
        surfaces.inboxAndThreads = LiveInboxAndThreadsActions(runtime, actions)
        surfaces.threadsAndFleet = LiveThreadsAndFleetClients(
            runtime = runtime,
            actions = actions,
            cloudAndNewTask = surfaces.cloudAndNewTask,
            switchActiveHost = ::switchActiveHost,
            loadMoreThreadsAction = ::loadMoreThreads,
        )
        surfaces.libraryAndMemory = LiveLibraryAndMemoryClients(runtime, surfaces.richContent)
        runCatching { bridge.subscribeWake { _, _ -> runtime.scheduleDrain() } }
        runtime.paintHotShellFromCache()
        runtime.scope.launch {
            val (loaded, saved) = try {
                pairingController.loadPersistedHosts() to pairingController.loadSavedActiveHostId()
            } catch (failure: HostStorageFailure) {
                _workspace.update { it.copy(connectionState = CoreConnectionState.Error(failure.message.orEmpty()), isOffline = true) }
                return@launch
            }
            if (loaded.isEmpty()) return@launch
            val hosts = loaded.sortedByDescending { it.environmentId == saved }
            if (runtime.activeEnvironmentId == null) {
                runtime.activeEnvironmentId = hosts.first().environmentId
            }
            runtime.rebuildHostList()
            // Re-hydrate Frame-0 hot-shell cards with real paired host labels if live cards have not arrived yet.
            runtime.paintHotShellFromCache()
            // Dial every paired machine, each with the identity it knows (iOS dials all offline machines).
            // First wave (active host + up to 3 peers) dials immediately; larger fleets stagger in waves
            // so 21+ paired machines never burst Pen socket handshakes simultaneously.
            hosts.forEachIndexed { index, host ->
                val staggerMs = LiveGoatCoreClientReconnect.computeWaveStaggerDelayMs(index)
                if (staggerMs <= 0L) {
                    tryDial(host)
                } else {
                    runtime.scope.launch {
                        delay(staggerMs)
                        if (visible &&
                            pairingController.getHost(host.environmentId) != null &&
                            !runtime.isConnected(host.environmentId) &&
                            !runtime.hasPendingSocket(host.environmentId) &&
                            !runtime.reconnect.isUserDisconnected(host.environmentId) &&
                            !runtime.reconnect.isRevoked(host.environmentId)
                        ) {
                            tryDial(host)
                        }
                    }
                }
            }
        }
        runtime.scheduleDrain()
    }

    override val pairingHost: PairingHost by lazy {
        LivePairingHost(
            scope = runtime.scope,
            workspaceFlow = workspace,
            pairingController = pairingController,
            cloudAuth = cloudAuthController,
            isConnected = { envId -> runtime.isConnected(envId) },
            isAuthExpired = { _workspace.value.connectionState is CoreConnectionState.AuthExpired },
            onSelectHost = { envId -> switchActiveHost(envId) },
            onReconnectHost = { envId -> reconnectHostById(envId) },
            onForgetHost = { envId -> removeHost(envId) },
            clockMs = clockMs,
        )
    }

    private suspend fun reconnectHostById(envId: String): CoreActionResult {
        val host = pairingController.getHost(envId) ?: return CoreActionResult.Unavailable("Host metadata not found.")
        runtime.clearUserDisconnected(envId)
        return tryDial(host)
    }

    private fun tryDial(host: PersistedPairedHost): CoreActionResult = try {
        dialHost(host)?.let { CoreActionResult.Unavailable(it) } ?: CoreActionResult.Accepted
    } catch (cancelled: kotlinx.coroutines.CancellationException) {
        throw cancelled
    } catch (_: Exception) {
        val message = "Could not connect to ${host.label}."
        if (runtime.activeEnvironmentId == host.environmentId) {
            _workspace.update { it.copy(connectionState = CoreConnectionState.Error(message), activeEnvironmentName = host.label, isOffline = true) }
        }
        CoreActionResult.Unavailable(message)
    }

    /**
     * Dials [host] with the identity it knows. A restored machine whose migrated key is unusable is
     * marked as needing pairing again (no automatic retries) and its message is returned; any other
     * failure propagates to the caller.
     */
    private fun dialHost(host: PersistedPairedHost): String? = try {
        pairingController.openManagedSocketForHost(host)
        phoneKeyProblems.remove(host.environmentId)
        null
    } catch (error: MissingMigratedPhoneKeyException) {
        val message = missingKeyText(host.label)
        phoneKeyProblems[host.environmentId] = message
        runtime.markPhoneKeyMissing(host, message)
        message
    }

    fun ffiMetricsSnapshot(): FfiBoundaryMetricsSnapshot =
        runCatching { bridge.ffiMetrics() }.getOrDefault(FfiBoundaryMetricsSnapshot())

    internal fun scheduleDrain() = runtime.scheduleDrain()

    internal fun hasPendingReconnectTimer(environmentId: String): Boolean =
        runtime.reconnect.hasPendingTimer(environmentId)

    // ---- Path 3: Thread Feed observation ----

    override fun threadKey(environmentId: String, threadId: String): String =
        HostScopedThreadId.format(environmentId, HostScopedThreadId.parse(threadId).threadId)

    override fun observeThread(threadId: String): StateFlow<ThreadDetailSnapshot?> {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val flow = threadFlows.getOrPut(scoped.compositeId) {
            MutableStateFlow(runtime.defaultThreadSnapshot(scoped.compositeId))
        }
        runtime.touchThreadFlow(scoped.compositeId)
        if (scoped.environmentId.isNotEmpty() && scoped.threadId.isNotEmpty()) {
            val surface = NativeClientSurface.Thread(scoped.environmentId, scoped.threadId)
            lastForegroundSurface = surface
            runCatching { bridge.setActiveSurface(surface, clockMs()) }
            runtime.ensureThreadSubscribed(scoped)
            runtime.setActiveThreadPresence(scoped.environmentId, scoped.threadId)
        }
        runtime.evictIdleThreadFlowsIfNeeded()
        return flow.asStateFlow()
    }

    override fun observeStreamingDelta(threadId: String): StateFlow<String> {
        val scoped = runtime.resolveScopedThreadId(threadId)
        return streamingDeltaFlows.getOrPut(scoped.compositeId) { MutableStateFlow("") }.asStateFlow()
    }

    // ---- Path 1 & 2: Workspace & Pairing ----

    override suspend fun refreshWorkspace(): CoreActionResult {
        val attached = runtime.resolveAttachedSocket(null)
            ?: return CoreActionResult.Unavailable("No paired host is connected.")
        runtime.onHostConnected(attached)
        runtime.paintHotShellFromCache()
        return CoreActionResult.Accepted
    }

    override suspend fun submitPairingLink(rawLink: String): CoreActionResult =
        pairingController.submitPairingLink(rawLink)

    override suspend fun switchActiveHost(hostId: String): CoreActionResult {
        val host = pairingController.getHost(hostId)
            ?: return CoreActionResult.Rejected("Unknown host '$hostId'.")
        try {
            pairingController.saveActiveHostId(host.environmentId)
        } catch (failure: HostStorageFailure) {
            return CoreActionResult.Unavailable(failure.message.orEmpty())
        }
        runtime.activeEnvironmentId = host.environmentId
        runtime.rebuildHostList()
        if (runtime.projectConnectedActiveHost(host)) return CoreActionResult.Accepted
        if (runtime.reconnect.isRevoked(host.environmentId)) {
            val problem = phoneKeyProblems[host.environmentId] ?: "Host revoked this device. Pair again."
            _workspace.update {
                it.copy(connectionState = CoreConnectionState.AuthExpired(host.label, problem),
                    activeEnvironmentName = host.label, isOffline = true)
            }
            return CoreActionResult.Unavailable(problem)
        }
        return tryDial(host)
    }

    override suspend fun reconnectActiveHost(): CoreActionResult {
        val envId = runtime.activeEnvironmentId ?: return CoreActionResult.Unavailable("No host selected.")
        return reconnectHostById(envId)
    }

    override suspend fun disconnectHost(hostId: String): CoreActionResult {
        val attached = runtime.disconnect(hostId)
        if (attached != null) {
            bridge.closePenSocket(attached.socketId, 1000, "user_disconnect")
            bridge.onSocketClosed(hostId, attached.socketId, attached.attachmentEpoch, 1000, "user_disconnect", clockMs())
        }
        runtime.rebuildHostList()
        return CoreActionResult.Accepted
    }

    override suspend fun removeHost(hostId: String): CoreActionResult {
        disconnectHost(hostId)
        pushController.clearEnvironment(hostId)
        pushRegisteredFlag = pushController.pushRegistrationState.value.registered
        try {
            pairingController.removeHost(hostId)
        } catch (failure: HostStorageFailure) {
            return CoreActionResult.Unavailable(failure.message.orEmpty())
        }
        phoneKeyProblems.remove(hostId)
        botAvatarCache.clearEnvironment(hostId)
        runtime.frames.clearEnvironment(hostId)
        terminalsStore.clearEnvironment(hostId)
        if (runtime.activeEnvironmentId == hostId) {
            runtime.activeEnvironmentId = pairingController.allHosts().firstOrNull()?.environmentId
        }
        runtime.rebuildHostList()
        return CoreActionResult.Accepted
    }

    override suspend fun createThread(title: String?, botId: String?): Pair<CoreActionResult, String?> {
        val params = JSONObject().apply {
            put("kind", if (!botId.isNullOrBlank()) "bot" else "user")
            if (!title.isNullOrBlank()) put("title", title.trim())
            if (!botId.isNullOrBlank()) put("botId", botId)
        }
        return startThreadRpc(params)
    }

    override suspend fun toggleThreadPin(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val pinned = _workspace.value.threads.firstOrNull { it.id == scoped.compositeId }?.isPinned == true
        val method = if (pinned) METHOD_UNPIN_THREAD else METHOD_PIN_THREAD
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, method, JSONObject().apply { put("threadId", scoped.threadId) })
    }

    override suspend fun setThreadArchived(threadId: String, archived: Boolean): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        val params = JSONObject().apply {
            put("threadId", scoped.threadId)
            put("archived", archived)
        }
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, METHOD_ARCHIVE_THREAD, params)
    }

    override suspend fun loadMoreThreads(): CoreActionResult {
        val attached = runtime.resolveAttachedSocket(null)
            ?: return CoreActionResult.Unavailable("No paired host is connected.")
        val requested = runtime.loadNextCardPage(environmentId = null, projectKey = null)
        if (!requested) {
            runtime.paintHotShellFromCache()
        }
        return if (attached.socketId.isNotBlank()) CoreActionResult.Accepted else CoreActionResult.Unavailable("Host is not connected.")
    }

    // ---- Path 5: Inbox Approvals & Questions ----

    override suspend fun respondToInboxItem(itemId: String, approve: Boolean): CoreActionResult =
        actions.respondToInboxItem(itemId, approve)

    override suspend fun answerInboxQuestion(itemId: String, answer: String): CoreActionResult =
        actions.answerInboxQuestion(itemId, answer)

    override suspend fun snoozeInboxItem(itemId: String, durationLabel: String): CoreActionResult {
        val scoped = _workspace.value.inboxItems.firstOrNull { it.id == itemId }?.threadId?.let(runtime::resolveScopedThreadId)
        val rawThreadId = scoped?.threadId?.takeIf { it.isNotEmpty() } ?: itemId
        val snoozedUntil = LiveGoatCoreClientProjections.parseRfc3339Ms(durationLabel)?.let {
            LiveGoatCoreClientProjections.formatRfc3339Utc(it)
        } ?: LiveGoatCoreClientProjections.formatRfc3339Utc(
            clockMs() + LiveGoatCoreClientProjections.parseSnoozeDurationMs(durationLabel),
        )
        val params = JSONObject().apply {
            put("threadId", rawThreadId)
            put("snoozedUntil", snoozedUntil)
        }
        return actions.rpcToAction(scoped?.environmentId?.ifBlank { null }, METHOD_SNOOZE_THREAD, params)
    }

    override suspend fun unsnoozeInboxItem(itemId: String): CoreActionResult {
        val scoped = _workspace.value.inboxItems.firstOrNull { it.id == itemId }?.threadId?.let(runtime::resolveScopedThreadId)
        return actions.rpcToAction(scoped?.environmentId?.ifBlank { null }, METHOD_UNSNOOZE_THREAD, JSONObject().apply {
            put("threadId", scoped?.threadId?.takeIf { it.isNotEmpty() } ?: itemId)
        })
    }

    override suspend fun markInboxItemRead(itemId: String): CoreActionResult {
        val scoped = _workspace.value.inboxItems.firstOrNull { it.id == itemId }?.threadId?.let(runtime::resolveScopedThreadId)
        val rawThreadId = scoped?.threadId?.takeIf { it.isNotEmpty() } ?: itemId
        val seqKey = scoped?.compositeId ?: HostScopedThreadId.format(runtime.activeEnvironmentId, rawThreadId)
        return actions.rpcToAction(scoped?.environmentId?.ifBlank { null }, METHOD_MARK_READ, JSONObject().apply {
            put("threadId", rawThreadId)
            put("seq", runtime.latestSeqForThread(seqKey))
        })
    }

    override suspend fun markAllInboxRead(): CoreActionResult {
        _workspace.value.inboxItems.filter { !it.isRead }.forEach { markInboxItemRead(it.id) }
        return CoreActionResult.Accepted
    }

    // ---- Path 4: Send-First Rust Outbox Message Send ----

    override suspend fun sendMessage(threadId: String, text: String): CoreActionResult =
        sendMessageWithOptions(threadId, text, ComposerSelection(), emptyList())

    override suspend fun sendMessageWithOptions(
        threadId: String,
        text: String,
        selection: ComposerSelection,
        attachments: List<ComposerAttachment>,
    ): CoreActionResult = actions.sendMessageWithOptions(threadId, text, selection, attachments)

    override suspend fun stopThreadRun(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        return actions.rpcToAction(scoped.environmentId.ifBlank { null }, METHOD_STOP_THREAD, JSONObject().apply { put("threadId", scoped.threadId) })
    }

    override suspend fun updateComposerSelection(threadId: String, selection: ComposerSelection): CoreActionResult =
        actions.updateComposerSelection(threadId, selection)

    override suspend fun respondToApproval(threadId: String, requestId: String, decision: ProviderApprovalDecision): CoreActionResult =
        actions.respondToApproval(threadId, requestId, decision)

    override suspend fun submitUserInput(threadId: String, requestId: String, answers: Map<String, List<String>>): CoreActionResult =
        actions.submitUserInput(threadId, requestId, answers)

    override suspend fun submitUserInputWithAttachments(threadId: String, requestId: String, answers: Map<String, List<String>>, attachmentsByQuestionId: Map<String, List<ComposerAttachment>>): CoreActionResult =
        actions.submitUserInput(threadId, requestId, answers, attachmentsByQuestionId)

    override suspend fun dismissUserInput(threadId: String, requestId: String): CoreActionResult =
        actions.dismissUserInput(threadId, requestId)

    override suspend fun respondToInlineApproval(threadId: String, approvalId: String, approve: Boolean): CoreActionResult =
        actions.respondToInlineApproval(threadId, approvalId, approve)

    override suspend fun answerInlineAsk(
        threadId: String,
        askId: String,
        answer: String,
        attachments: List<ComposerAttachment>,
    ): CoreActionResult = actions.answerInlineAsk(threadId, askId, answer, attachments)

    override suspend fun dismissInlineAsk(threadId: String, askId: String): CoreActionResult =
        actions.dismissInlineAsk(threadId, askId)

    override suspend fun retryOutboxItem(threadId: String, outboxId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        bridge.retryOutboxEntry(outboxId, clockMs())
        runtime.refreshOutboxSnapshots()
        val route = runtime.resolveRouteTarget(scoped.environmentId.ifBlank { null })
        val transportEnv = route?.transportEnvironmentId ?: scoped.environmentId.ifBlank { null }
        val attached = runtime.resolveAttachedSocket(transportEnv)
            ?: return CoreActionResult.QueuedOffline(outboxId, "Queued for retry once host reconnects.")
        return runtime.dispatchReadyOutbox(attached, targetClientRequestId = null, targetEntryId = outboxId)
    }

    override suspend fun cancelOutboxItem(threadId: String, outboxId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        bridge.cancelOutboxEntry(outboxId, clockMs())
        runtime.refreshOutboxSnapshots()
        val envId = scoped.environmentId.ifBlank { runtime.activeEnvironmentId.orEmpty() }
        if (runtime.isConnected(envId)) {
            val params = JSONObject().apply { put("threadId", scoped.threadId); put("inputId", outboxId) }
            runtime.performRoutedRpc(envId, METHOD_CANCEL_QUEUED, params, UUID.randomUUID().toString())
        }
        return CoreActionResult.Accepted
    }

    // ---- S2-04 / S2-09: ThreadExtendedActionsClient ----

    override suspend fun clearThreadSession(threadId: String): CoreActionResult =
        actions.clearThreadSession(threadId)

    override suspend fun createSideChat(threadId: String, prompt: String?): Pair<CoreActionResult, String?> =
        actions.createSideChat(threadId, prompt)

    override suspend fun rewindThreadBranch(
        threadId: String,
        targetRunId: String,
        newText: String?,
    ): CoreActionResult = actions.rewindThreadBranch(threadId, targetRunId, newText)

    override suspend fun switchThreadBranch(threadId: String, targetRunId: String): CoreActionResult =
        actions.switchThreadBranch(threadId, targetRunId)

    override suspend fun preCompactForkThread(threadId: String): Pair<CoreActionResult, String?> =
        actions.preCompactForkThread(threadId)

    override suspend fun sendChatApproval(
        threadId: String,
        text: String,
        binding: ChatApprovalBinding,
    ): CoreActionResult = actions.sendChatApproval(threadId, text, binding)

    override suspend fun stopStalledWork(
        workerThreadId: String,
        runId: String,
        lastActivityAt: String,
    ): CoreActionResult = actions.stopStalledWork(workerThreadId, runId, lastActivityAt)

    override suspend fun waitOnStalledWork(
        workerThreadId: String,
        runId: String,
        lastActivityAt: String,
    ): CoreActionResult = actions.waitOnStalledWork(workerThreadId, runId, lastActivityAt)

    override suspend fun editQueuedInput(threadId: String, inputId: String, text: String): CoreActionResult =
        actions.editQueuedInput(threadId, inputId, text)

    override suspend fun reorderQueuedInputs(threadId: String, inputIds: List<String>): CoreActionResult =
        actions.reorderQueuedInputs(threadId, inputIds)

    override suspend fun promoteQueuedToSteer(threadId: String, inputId: String): CoreActionResult =
        actions.promoteQueuedToSteer(threadId, inputId)

    // ---- S1-03 / P1-20: Incoming share handoff merging native ACTION_SEND inbox ----

    override suspend fun loadPendingIncomingShares(
        ingestNative: Boolean,
    ): CoreValueResult<List<si.goat.mobile.features.library.projects.IncomingShareDraft>> {
        val nativeShares = si.goat.mobile.features.library.projects.IncomingShareIntentInbox.pending()
        val base = (surfaces.cloudAndNewTask.loadPendingIncomingShares(ingestNative) as? CoreValueResult.Success)?.value.orEmpty()
        val merged = (nativeShares + base).distinctBy { it.id }
        return CoreValueResult.Success(merged)
    }

    override suspend fun consumeIncomingShare(id: String): CoreActionResult {
        si.goat.mobile.features.library.projects.IncomingShareIntentInbox.consume(id)
        return surfaces.cloudAndNewTask.consumeIncomingShare(id)
    }

    override suspend fun loadOlderThreadHistory(threadId: String): CoreActionResult =
        runtime.loadOlderThreadHistory(threadId)

    override suspend fun clearThreadUnreadBelow(threadId: String): CoreActionResult {
        val scoped = runtime.resolveScopedThreadId(threadId)
        threadFlows[scoped.compositeId]?.update { current ->
            if (current == null || current.unreadBelowCount == 0) current else current.copy(unreadBelowCount = 0)
        }
        return CoreActionResult.Accepted
    }

    // ---- Live GoatRichContentHost (Artifacts, Sent PNGs, Inline Markdown Media, Cross-Machine Refs) ----

    override fun observeEnvironmentLink(environmentId: String): StateFlow<EnvironmentLinkPhase> =
        richContent.observeEnvironmentLink(environmentId)

    override suspend fun openArtifactCache(environmentId: String): HostCallResult<ArtifactKeyValueStore> =
        richContent.openArtifactCache(environmentId)

    override suspend fun listArtifacts(environmentId: String): HostCallResult<ArtifactListRead> =
        richContent.listArtifacts(environmentId)

    override suspend fun getArtifact(environmentId: String, artifactId: String): HostCallResult<ArtifactDetail> =
        richContent.getArtifact(environmentId, artifactId)

    override suspend fun readArtifactText(environmentId: String, artifactId: String, version: Int): HostCallResult<ArtifactText> =
        richContent.readArtifactText(environmentId, artifactId, version)

    override suspend fun setArtifactPinned(environmentId: String, artifactId: String, version: Int, pinned: Boolean): HostCallResult<ArtifactDetail> =
        richContent.setArtifactPinned(environmentId, artifactId, version, pinned)

    override suspend fun renameArtifact(environmentId: String, artifactId: String, title: String): HostCallResult<ArtifactDetail> =
        richContent.renameArtifact(environmentId, artifactId, title)

    override suspend fun setArtifactStarred(environmentId: String, artifactId: String, starred: Boolean): HostCallResult<ArtifactDetail> =
        richContent.setArtifactStarred(environmentId, artifactId, starred)

    override suspend fun deleteArtifact(environmentId: String, artifactId: String, expectedVersion: Int): HostCallResult<ArtifactDeleted> =
        richContent.deleteArtifact(environmentId, artifactId, expectedVersion)

    override suspend fun restoreArtifactVersion(environmentId: String, artifactId: String, version: Int, expectedVersion: Int): HostCallResult<ArtifactWrite> =
        richContent.restoreArtifactVersion(environmentId, artifactId, version, expectedVersion)

    override suspend fun loadTurnArtifacts(environmentId: String, threadId: String): HostCallResult<Map<String, List<TurnArtifactTarget>>> =
        richContent.loadTurnArtifacts(environmentId, threadId)

    override suspend fun loadThreadImage(environmentId: String, threadId: String?, source: String): HostCallResult<HostMediaPayload> =
        richContent.loadThreadImage(environmentId, threadId, source)

    override suspend fun loadThreadAttachment(environmentId: String, threadId: String?, attachmentId: String): HostCallResult<HostMediaPayload> {
        lookupLocalOptimisticAttachment(environmentId, attachmentId)?.let { return HostCallResult.Success(it) }
        val resolvedThread = threadId?.takeIf { it.isNotBlank() }
            ?: attachmentThreadByEnvKey["${environmentId.trim()}::${attachmentId.trim()}"]
            ?: runtime.resolveRouteTarget(environmentId)?.transportEnvironmentId?.let {
                attachmentThreadByEnvKey["${it.trim()}::${attachmentId.trim()}"]
            }
        return richContent.loadThreadAttachment(environmentId, resolvedThread, attachmentId)
    }

    override fun heldThreadRefs(): List<HeldThreadRef> =
        richContent.heldThreadRefs()

    override fun observeAwaitingUser(environmentId: String, threadId: String): StateFlow<Boolean> =
        richContent.observeAwaitingUser(environmentId, threadId)

    // ---- Preferences & Cache ----

    override suspend fun updateAppTheme(mode: AppThemeMode): CoreActionResult = updatePreferences { it.copy(themeMode = mode) }
    override suspend fun setThemeId(themeId: String): CoreActionResult = updatePreferences { it.withThemeId(themeId) }
    override suspend fun setThemeIdForAppearance(darkTheme: Boolean, themeId: String): CoreActionResult =
        updatePreferences { it.withThemeIdForAppearance(darkTheme, themeId) }
    override suspend fun setDynamicColorEnabled(enabled: Boolean): CoreActionResult =
        updatePreferences { it.withDynamicColorEnabled(enabled) }
    override suspend fun setNotificationPrivacy(mode: NotificationPrivacyMode): CoreActionResult =
        updatePreferences { it.copy(notificationPrivacy = mode) }

    private fun updatePreferences(transform: (AppPreferences) -> AppPreferences): CoreActionResult {
        synchronized(preferencesLock) {
            val next = transform(_preferences.value)
            _preferences.value = next
            preferencesStore?.save(next)
        }
        return CoreActionResult.Accepted
    }

    override suspend fun clearVolatileCache(): CoreActionResult {
        bridge.clearVolatileCache()
        _workspace.update {
            it.copy(cacheSummary = it.cacheSummary.copy(volatileBytes = 0L, durableMetadataPreserved = true, lastClearedLabel = "Just now"))
        }
        return CoreActionResult.Accepted
    }

    // ---- M4-A Developer Surfaces ----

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

    // ---- LiveTerminalStreamClient & PushRegistrationClient ----

    override fun observeTerminalSession(sessionId: String): StateFlow<TerminalSessionItem?> =
        runtime.frames.terminalState.observeSession(sessionId)

    override suspend fun resizeTerminalSession(
        sessionId: String,
        cols: Int,
        rows: Int,
        threadId: String?,
    ): CoreValueResult<TerminalDimensions> =
        devSurfaces.resizeTerminalSession(sessionId, cols, rows, threadId)

    override val pushRegistrationState: StateFlow<PushRegistrationState>
        get() = pushController.pushRegistrationState

    override suspend fun registerFcmPushToken(token: String, environmentId: String?): CoreActionResult =
        pushController.registerFcmPushToken(token, environmentId)

    override suspend fun unregisterFcmPushToken(environmentId: String?): CoreActionResult =
        pushController.unregisterFcmPushToken(environmentId)

    override fun setActiveThreadPresence(environmentId: String, rawThreadId: String) {
        runtime.setActiveThreadPresence(environmentId, rawThreadId)
    }

    override fun clearActiveThreadPresence(environmentId: String?, rawThreadId: String?) {
        runtime.clearActiveThreadPresence(environmentId, rawThreadId)
        val surface = lastForegroundSurface
        val matchesSurface = surface is NativeClientSurface.Thread && (
            environmentId == null ||
                (surface.environmentId == environmentId && (rawThreadId == null || surface.threadId == rawThreadId))
            )
        if (matchesSurface) {
            lastForegroundSurface = NativeClientSurface.Workspace
            runCatching { bridge.setActiveSurface(NativeClientSurface.Workspace, clockMs()) }
        }
    }

    override suspend fun handleOAuthCallback(callbackUrl: String) = cloudAuthController.completeOAuthCallback(callbackUrl)
    override suspend fun loadPullRequests(filter: PrFilter) = devSurfaces.loadPullRequests(filter)
    override suspend fun loadPullRequestDetail(prId: String) = devSurfaces.loadPullRequestDetail(prId)
    override suspend fun setPullRequestWatched(prId: String, watched: Boolean) = devSurfaces.setPullRequestWatched(prId, watched)
    override suspend fun performPullRequestAction(prId: String, action: PrActionKind) = devSurfaces.performPullRequestAction(prId, action)

    // ---- Usage & Home-Screen Subscription Widget (`N11-205`) ----

    override suspend fun loadUsageSummary(
        window: UsageWindowRequest,
        environmentIds: Set<String>?,
        refresh: Boolean,
    ): CoreValueResult<UsageSnapshotData> = actions.loadUsageSummary(window, environmentIds, refresh)

    override suspend fun refreshUsageLimits(environmentIds: Set<String>?): CoreValueResult<UsageSnapshotData> =
        actions.loadUsageSummary(
            window = UsageWindowRequest(sinceDay = "1970-01-01", untilDay = "2099-12-31", timeZone = "UTC"),
            environmentIds = environmentIds,
            refresh = true,
        )

    // ---- NewTask, Palette, Extended Usage, Thread Fork/History & LiveView RPC ----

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
    override suspend fun enableCursorKeychainUsage(environmentId: String) = surfaces.cloudAndNewTask.enableCursorKeychainUsage(environmentId)
    override suspend fun loadFleetUsageSnapshot() = surfaces.cloudAndNewTask.loadFleetUsageSnapshot()

    override suspend fun forkThreadFromMessage(threadId: String, messageId: String) = surfaces.cloudAndNewTask.forkThreadFromMessage(threadId, messageId)

    override val liveViewDispatcher: CoroutineDispatcher get() = runtime.ioDispatcher

    override suspend fun performLiveViewRpc(environmentId: String?, method: String, params: JSONObject, clientRequestId: String?) =
        runtime.performCanonicalRpc(environmentId, method, params, clientRequestId)

    override fun subscribeLiveViewTopic(scopeId: String, environmentId: String?, topic: String, params: JSONObject?): Boolean =
        runtime.subscribeOnHost(scopeId, environmentId, topic, params)

    override fun subscribeLiveViewTopicWithId(scopeId: String, environmentId: String?, topic: String, params: JSONObject?): String? =
        runtime.subscribeOnHostWithId(scopeId, environmentId, topic, params)

    override fun unsubscribeLiveViewTopic(environmentId: String?, subId: String) {
        runtime.unsubscribeOnHost(environmentId, subId)
    }

    override fun registerPreviewFrameListener(subId: String, listener: (JSONObject) -> Unit): AutoCloseable =
        runtime.frames.registerPreviewFrameListener(subId, listener = listener)

    override fun registerLiveViewControlListener(threadId: String, listener: (JSONObject) -> Unit): AutoCloseable =
        runtime.frames.registerLiveViewControlListener(threadId, listener)

    override fun registerBoardUpdateListener(listener: (JSONObject) -> Unit): AutoCloseable =
        runtime.frames.registerBoardUpdateListener(listener)

    override fun registerBrowserTabOwnerListener(listener: (String, JSONObject) -> Unit): AutoCloseable =
        runtime.frames.registerBrowserTabOwnerListener(listener)

    override fun registerComputerUseStateListener(listener: (String, JSONObject) -> Unit): AutoCloseable =
        runtime.frames.registerComputerUseStateListener(listener)

    override suspend fun performDeviceHttpGet(environmentId: String?, path: String): CoreValueResult<String> {
        val envId = runtime.resolveAttachedSocket(environmentId)?.environmentId
            ?: return CoreValueResult.Failure("Host is not connected.", isUnavailable = true)
        return try {
            val (status, body) = penHttp.get(envId, path)
            when (status) {
                in 200..299 -> CoreValueResult.Success(body)
                404, 405, 501 -> CoreValueResult.Failure(
                    "This paired host does not expose device previews over the phone tunnel yet (HTTP $status).",
                    isUnavailable = true,
                )
                else -> CoreValueResult.Failure("Device request failed (HTTP $status).")
            }
        } catch (t: Throwable) {
            CoreValueResult.Failure(t.message ?: "Device request failed.", isUnavailable = true)
        }
    }

    override suspend fun performDeviceHttpPost(environmentId: String?, path: String, bodyJson: String): CoreValueResult<String> {
        val envId = runtime.resolveAttachedSocket(environmentId)?.environmentId
            ?: return CoreValueResult.Failure("Host is not connected.", isUnavailable = true)
        return try {
            val (status, body) = penHttp.post(envId, path, "application/json", bodyJson.toByteArray(Charsets.UTF_8))
            when (status) {
                in 200..299 -> CoreValueResult.Success(body)
                404, 405, 501 -> CoreValueResult.Failure(
                    "This paired host does not expose device previews over the phone tunnel yet (HTTP $status).",
                    isUnavailable = true,
                )
                else -> CoreValueResult.Failure("Device request failed (HTTP $status).")
            }
        } catch (t: Throwable) {
            CoreValueResult.Failure(t.message ?: "Device request failed.", isUnavailable = true)
        }
    }

    override suspend fun fetchDeviceHttpBytes(environmentId: String?, path: String): CoreValueResult<Pair<ByteArray, String>> {
        val envId = runtime.resolveAttachedSocket(environmentId)?.environmentId
            ?: return CoreValueResult.Failure("Host is not connected.", isUnavailable = true)
        return try {
            CoreValueResult.Success(penHttp.fetchBytes(envId, path))
        } catch (t: Throwable) {
            CoreValueResult.Failure(t.message ?: "Device preview screenshot failed.", isUnavailable = true)
        }
    }

    // ---- Dual-SQLite 0xdead10cc Lifecycle & Memory Trim ----

    override fun willResignActive() { runCatching { bridge.willResignActive(clockMs()) } }

    override fun didEnterBackground() {
        visible = false
        runtime.markBackgrounded()
        runtime.reportVisibility(false)
        runtime.reconnect.setForeground(false)
        runCatching {
            bridge.setActiveSurface(NativeClientSurface.Background, clockMs())
            bridge.quiesceAndClose(deadlineMs = 20L, nowMs = clockMs())
        }
    }

    override fun willEnterForeground() {
        visible = true
        runtime.reportVisibility(true)
        runCatching { bridge.resumeWrites(clockMs()) }
    }

    override fun didBecomeActive() {
        visible = true
        runtime.reportVisibility(true)
        runtime.reconnect.setForeground(true)
        runCatching { bridge.resumeWrites(clockMs()); bridge.setActiveSurface(lastForegroundSurface, clockMs()) }
        runtime.retryOfflineHostsImmediately(reason = "foreground")
        runtime.probeConnectedSocketsOnForeground()
        runtime.scheduleDrain()
    }

    fun onNetworkAvailable() {
        runtime.retryOfflineHostsImmediately(reason = "network")
    }

    override fun onUiHidden() {
        runtime.evictIdleThreadFlowsIfNeeded()
        runCatching { bridge.trimMemory(keepActiveSurface = true) }
    }

    override fun onTrimMemory(androidLevel: Int, severity: MemoryPressureLevel) {
        val targetCap = if (severity == MemoryPressureLevel.CRITICAL) 2 else LiveGoatCoreClientRuntime.MAX_CACHED_THREAD_FLOWS
        runtime.evictIdleThreadFlowsIfNeeded(maxEntries = targetCap)
        botAvatarCache.clearMemory()
        runCatching { bridge.trimMemory(keepActiveSurface = severity != MemoryPressureLevel.CRITICAL) }
    }

    private suspend fun startThreadRpc(params: JSONObject): Pair<CoreActionResult, String?> =
        when (val res = runtime.performCanonicalRpc(null, METHOD_START_THREAD, params, UUID.randomUUID().toString())) {
            is CoreValueResult.Failure -> CoreActionResult.Unavailable(res.message) to null
            is CoreValueResult.Success -> {
                val createdId = runCatching { JSONObject(res.value).optString("threadId", "") }.getOrDefault("")
                val scopedId = createdId.takeIf { it.isNotEmpty() }?.let { HostScopedThreadId.format(runtime.activeEnvironmentId, it) }
                CoreActionResult.Accepted to scopedId
            }
        }

    companion object {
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
