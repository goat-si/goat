package si.goat.mobile.core.rpc

import android.app.Application
import android.content.Context
import android.content.Intent
import android.net.Uri
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import si.goat.mobile.app.GoatNativeApplication
import si.goat.mobile.core.auth.CloudAuthHttpTransport
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.LiveCloudAuthAndQrController
import si.goat.mobile.core.auth.UrlConnectionCloudAuthHttpTransport
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.ffi.PenTransfers
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.push.LiveFcmPushController
import si.goat.mobile.core.push.SealedPushProvisioner
import si.goat.mobile.core.push.LivePushGateway
import si.goat.mobile.core.push.PenRelayPushGateway
import si.goat.mobile.core.storage.HostStorageFailure
import si.goat.mobile.core.storage.SecureSecretStore
import si.goat.mobile.core.transport.LiveGoatCoreClientPairing
import si.goat.mobile.core.transport.LiveGoatCoreClientReconnect
import si.goat.mobile.core.transport.MissingMigratedPhoneKeyException
import si.goat.mobile.core.transport.PenChannel
import si.goat.mobile.core.transport.PersistedPairedHost
import si.goat.mobile.core.transport.markPhoneKeyMissing
import si.goat.mobile.core.transport.projectConnectedActiveHost
import si.goat.mobile.features.bots.BotRosterPersistence
import si.goat.mobile.features.bots.LiveBotAvatarCache
import si.goat.mobile.features.devtools.LiveThreadsTerminalsStore
import si.goat.mobile.features.media.studio.UnifiedMediaCache
import si.goat.mobile.features.pairing.pairing.LivePairingHost
import si.goat.mobile.features.pairing.pairing.PairingHost
import java.lang.ref.WeakReference
import java.util.WeakHashMap
import java.util.concurrent.ConcurrentHashMap

/**
 * Owns paired-host startup dialing (including Build 7 P0 20-host wave staggering), active-host
 * switching, reconnect, disconnect, removal, migrated phone-key problem tracking, and controller
 * wiring factories for [LiveGoatCoreClient].
 */
internal class LiveGoatCoreClientHostConnector(
    private val bridge: NativeClientBridge,
    private val runtime: LiveGoatCoreClientRuntime,
    private val workspaceFlow: MutableStateFlow<WorkspaceSnapshot>,
    private val pairingControllerProvider: () -> LiveGoatCoreClientPairing,
    private val pushController: LiveFcmPushController,
    private val botAvatarCache: LiveBotAvatarCache,
    private val terminalsStore: LiveThreadsTerminalsStore,
    private val missingKeyText: (String) -> String,
    private val isVisible: () -> Boolean,
    private val onPushStateSynced: (Boolean) -> Unit,
    private val clockMs: () -> Long,
    private val sealedPush: SealedPushProvisioner? = null,
) {
    /** Machines restored from the RN app whose migrated key is unusable, with the message to show. */
    private val phoneKeyProblems = ConcurrentHashMap<String, String>()
    private val savedHostsLock = Any()
    private var savedHostsRead = false
    private val cleanup = LiveGoatCoreClientMachineCleanup(
        runtime, application = ::application,
    )

    private fun application(): Application? =
        synchronized(connectorByRuntimeLock) { applicationByWorkspace[workspaceFlow] }?.applicationContext as? Application

    init {
        synchronized(connectorByRuntimeLock) {
            connectorByRuntime[runtime] = WeakReference(this)
            connectorByWorkspace[workspaceFlow] = WeakReference(this)
        }
        runtime.readSavedHosts = { runtime.scope.launch { readAndDialSavedHosts() } }
    }

    /** Runs for every new pairing. The account marks a computer as its own again after this, so a QR pairing stays unmarked. */
    fun clearPhoneKeyProblem(environmentId: String) {
        phoneKeyProblems.remove(environmentId)
        forgetAccountComputer(environmentId)
    }

    private fun forgetAccountComputer(environmentId: String) {
        synchronized(connectorByRuntimeLock) { cloudAuthByWorkspace[workspaceFlow]?.get() }?.forgetAccountComputer(environmentId)
    }

    fun startStartupDialing() {
        runtime.scope.launch {
            var pauseMs = SAVED_HOSTS_FIRST_RETRY_MS
            repeat(SAVED_HOSTS_RETRIES) {
                if (readAndDialSavedHosts()) return@launch
                delay(pauseMs)
                pauseMs *= 2
            }
            readAndDialSavedHosts()
        }
    }

    /**
     * Reads the saved computers and dials them, once. False while the encrypted storage cannot be read: opening the
     * app and pulling to refresh try again.
     */
    private fun readAndDialSavedHosts(): Boolean {
        val pairing = pairingControllerProvider()
        val (loaded, saved) = synchronized(savedHostsLock) {
            if (savedHostsRead) return true
            try {
                (pairing.loadPersistedHosts() to pairing.loadSavedActiveHostId()).also { savedHostsRead = true }
            } catch (failure: HostStorageFailure) {
                workspaceFlow.update {
                    it.copy(connectionState = CoreConnectionState.Error(failure.message.orEmpty()), isOffline = true)
                }
                return false
            }
        }
        if (loaded.isEmpty()) {
            workspaceFlow.update {
                if (it.connectionState is CoreConnectionState.Error) it.copy(connectionState = CoreConnectionState.Disconnected) else it
            }
            // Says that there is no computer, so nothing waits for one.
            runtime.rebuildHostList()
            return true
        }
        val hosts = loaded.sortedByDescending { it.environmentId == saved }
        if (runtime.activeEnvironmentId == null) {
            runtime.activeEnvironmentId = hosts.firstOrNull { it.isEnabled }?.environmentId
        }
        runtime.rebuildHostList()
        runtime.paintHotShellFromCache()
        // First wave (active host + up to 3 peers) dials immediately; larger fleets stagger in waves
        // so 21+ paired machines never burst Pen socket handshakes simultaneously.
        val waiting = hosts.filter { it.isEnabled && !runtime.isDirectlyConnected(it.environmentId) && !runtime.hasPendingSocket(it.environmentId) }
        waiting.forEachIndexed { index, host ->
            val staggerMs = LiveGoatCoreClientReconnect.computeWaveStaggerDelayMs(index)
            if (staggerMs <= 0L) {
                tryDial(host)
            } else {
                runtime.scope.launch {
                    delay(staggerMs)
                    if (isVisible() &&
                        pairing.getHost(host.environmentId)?.isEnabled == true &&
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
        return true
    }

    suspend fun reconnectHostById(envId: String): CoreActionResult {
        val host = pairingControllerProvider().getHost(envId)
            ?: return CoreActionResult.Unavailable("Host metadata not found.")
        if (!host.isEnabled) {
            return CoreActionResult.Rejected("Enable this machine before reconnecting.")
        }
        runtime.clearUserDisconnected(envId)
        return tryDial(host, explicitDemand = true)
    }

    fun tryDial(host: PersistedPairedHost, explicitDemand: Boolean = false): CoreActionResult {
        if (explicitDemand) {
            LiveGoatCoreClientRuntimeSocketLifecycle.markExplicitDemand(runtime, host.environmentId)
        }
        return try {
            dialHost(host)?.let { CoreActionResult.Unavailable(it) } ?: CoreActionResult.Accepted
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (_: Exception) {
            val message = "Could not connect to ${host.label}."
            if (runtime.activeEnvironmentId == host.environmentId) {
                workspaceFlow.update {
                    it.copy(
                        connectionState = CoreConnectionState.Error(message),
                        activeEnvironmentName = host.label,
                        isOffline = true,
                    )
                }
            }
            // A dial that failed before a socket opened (the keystore was busy) is tried again like any other.
            runtime.reconnect.scheduleBackoffIfEligible(host.environmentId, reason = "dial_failed")
            CoreActionResult.Unavailable(message)
        } finally {
            if (explicitDemand) {
                LiveGoatCoreClientRuntimeSocketLifecycle.consumeExplicitDemand(runtime, host.environmentId)
            }
        }
    }

    fun dialHost(host: PersistedPairedHost): String? = try {
        pairingControllerProvider().openManagedSocketForHost(host)
        phoneKeyProblems.remove(host.environmentId)
        null
    } catch (_: MissingMigratedPhoneKeyException) {
        val message = missingKeyText(host.label)
        phoneKeyProblems[host.environmentId] = message
        runtime.markPhoneKeyMissing(host, message)
        message
    }

    /** Pull to refresh: checks the links, replaces dead ones and subscribes to the lists again. */
    suspend fun refreshWorkspace(): CoreActionResult {
        withContext(runtime.ioDispatcher) { readAndDialSavedHosts() }
        return runtime.linkCheck.forceReconnectAndRefresh("refresh").also { runtime.paintHotShellFromCache() }
    }

    suspend fun switchActiveHost(hostId: String): CoreActionResult {
        val pairing = pairingControllerProvider()
        val host = pairing.getHost(hostId) ?: return CoreActionResult.Rejected("Unknown host '$hostId'.")
        if (!host.isEnabled) {
            return CoreActionResult.Rejected("Enable this machine before setting it as main computer.")
        }
        try {
            pairing.saveActiveHostId(host.environmentId)
        } catch (failure: HostStorageFailure) {
            return CoreActionResult.Unavailable(failure.message.orEmpty())
        }
        val previousHome = runtime.reconnect.currentHomeHostId()
        runtime.activeEnvironmentId = host.environmentId
        runtime.rebuildHostList()
        if (runtime.projectConnectedActiveHost(host)) {
            runtime.reconnect.setHomeHostId(host.environmentId)
            LiveGoatCoreClientRuntimeSocketLifecycle.handoffHubRemoteCards(runtime, host.environmentId)
            return CoreActionResult.Accepted
        }
        if (runtime.reconnect.isRevoked(host.environmentId)) {
            val problem = phoneKeyProblems[host.environmentId] ?: "Host revoked this device. Pair again."
            workspaceFlow.update {
                it.copy(
                    connectionState = CoreConnectionState.AuthExpired(host.label, problem),
                    activeEnvironmentName = host.label,
                    isOffline = true,
                )
            }
            return CoreActionResult.Unavailable(problem)
        }
        // Keep an already-connected previous Hub alive in homeSlot with includeRemote=true while the
        // newly promoted Hub dials in directSlot; promote homeHostId & hand off remote cards on connect.
        if (previousHome == null || previousHome == host.environmentId || !runtime.isConnected(previousHome)) {
            runtime.reconnect.setHomeHostId(host.environmentId)
        }
        LiveGoatCoreClientRuntimeSocketLifecycle.scheduleHubRemoteCardsHandoff(runtime, host.environmentId)
        return tryDial(host, explicitDemand = true)
    }

    suspend fun disconnectHost(hostId: String): CoreActionResult {
        val attached = runtime.disconnect(hostId)
        if (attached != null) {
            bridge.closePenSocket(attached.socketId, 1000, "user_disconnect")
            bridge.onSocketClosed(hostId, attached.socketId, attached.attachmentEpoch, 1000, "user_disconnect", clockMs())
        }
        runtime.rebuildHostList()
        return CoreActionResult.Accepted
    }

    suspend fun removeHost(hostId: String): CoreActionResult {
        disconnectHost(hostId)
        val nodeIds = runtime.frames.localNodeIdToEnvironmentIdSnapshot() // Without the computer its node id has no meaning any more.
        pushController.clearEnvironment(hostId)
        sealedPush?.forget(hostId)
        onPushStateSynced(pushController.pushRegistrationState.value.registered)
        val pairing = pairingControllerProvider()
        try {
            pairing.removeHost(hostId)
        } catch (failure: HostStorageFailure) {
            return CoreActionResult.Unavailable(failure.message.orEmpty())
        }
        phoneKeyProblems.remove(hostId)
        forgetAccountComputer(hostId)
        clearLocalCopies(hostId, nodeIds)
        clearStartupList()
        if (runtime.activeEnvironmentId == hostId) {
            runtime.activeEnvironmentId = pairing.allHosts().firstOrNull()?.environmentId
        }
        runtime.rebuildHostList()
        return CoreActionResult.Accepted
    }

    /** Everything this phone keeps of a computer besides the pairing itself. */
    private suspend fun clearLocalCopies(hostId: String, nodeIds: Map<String, String>) {
        botAvatarCache.clearEnvironment(hostId)
        runtime.frames.clearEnvironment(hostId)
        terminalsStore.clearEnvironment(hostId)
        withContext(runtime.ioDispatcher) {
            cleanup.clear(hostId, nodeIds)
            BotRosterPersistence.shared.clear(hostId)
            UnifiedMediaCache.purgeEnvironment(hostId)
        }
    }

    /**
     * The computer removed this phone, so its copies go as if the person had removed the computer, unsent messages and
     * drafts too (PL-02). RN connection/revocation-wipe.ts keeps those two. The pairing row stays and says why.
     */
    private suspend fun clearRevokedHost(hostId: String) {
        if (!runtime.reconnect.isRevoked(hostId)) return // Paired again in the meantime.
        val nodeIds = runtime.frames.localNodeIdToEnvironmentIdSnapshot()
        pushController.clearEnvironment(hostId)
        sealedPush?.forget(hostId)
        onPushStateSynced(pushController.pushRegistrationState.value.registered)
        clearLocalCopies(hostId, nodeIds)
        clearStartupList()
        runtime.rebuildHostList()
    }

    /** The list shown at the next launch is saved for all computers together. The computers that are left fill it again. */
    private fun clearStartupList() {
        (application() as? GoatNativeApplication)?.hotShellCoordinator?.clearAsync(runtime.scope, runtime.ioDispatcher)
    }

    suspend fun setHostEnabled(hostId: String, enabled: Boolean): CoreActionResult {
        val pairing = pairingControllerProvider()
        if (pairing.getHost(hostId) == null) {
            return CoreActionResult.Rejected("Unknown host '$hostId'.")
        }
        try {
            pairing.setHostEnabled(hostId, enabled)
        } catch (failure: HostStorageFailure) {
            return CoreActionResult.Unavailable(failure.message.orEmpty())
        }
        if (enabled) {
            if (runtime.activeEnvironmentId == null || pairing.getHost(runtime.activeEnvironmentId!!)?.isEnabled == false) {
                runtime.activeEnvironmentId = hostId
                runtime.reconnect.setHomeHostId(hostId)
                runCatching { pairing.saveActiveHostId(hostId) }
            }
            runtime.rebuildHostList()
            return reconnectHostById(hostId)
        }
        val disconnectRes = disconnectHost(hostId)
        LiveGoatCoreClientRuntimeSocketLifecycle.clearRemoteCardsOwner(runtime, hostId)
        val standby = pairing.allHosts().firstOrNull { it.environmentId != hostId && it.isEnabled }
        if (runtime.activeEnvironmentId == hostId || runtime.reconnect.currentHomeHostId() == hostId) {
            runtime.activeEnvironmentId = standby?.environmentId
            runtime.reconnect.setHomeHostId(standby?.environmentId)
            if (standby != null) {
                runCatching { pairing.saveActiveHostId(standby.environmentId) }
                if (runtime.projectConnectedActiveHost(standby)) {
                    LiveGoatCoreClientRuntimeSocketLifecycle.handoffHubRemoteCards(runtime, standby.environmentId)
                } else {
                    LiveGoatCoreClientRuntimeSocketLifecycle.scheduleHubRemoteCardsHandoff(runtime, standby.environmentId)
                    tryDial(standby, explicitDemand = true)
                }
            } else {
                workspaceFlow.update {
                    it.copy(
                        connectionState = CoreConnectionState.Disconnected,
                        isOffline = true,
                    )
                }
            }
        } else {
            runtime.reconnect.setHomeHostId(runtime.reconnect.currentHomeHostId())
        }
        runtime.rebuildHostList()
        return disconnectRes
    }

    suspend fun updateHost(hostId: String, label: String, url: String): CoreActionResult {
        val cleanLabel = label.trim()
        if (cleanLabel.isEmpty()) return CoreActionResult.Rejected("Enter a machine label.")
        val pairing = pairingControllerProvider()
        val urlCheck = LiveGoatCoreClientPairing.validateHostUrl(url, pairing.compiledRelaysForParsing())
        if (urlCheck is LiveGoatCoreClientPairing.HostUrlValidation.Invalid) {
            return CoreActionResult.Rejected(urlCheck.reason)
        }
        val prior = pairing.getHost(hostId) ?: return CoreActionResult.Rejected("Unknown host '$hostId'.")
        val updated = try {
            pairing.updateHost(hostId, cleanLabel, url)
        } catch (failure: HostStorageFailure) {
            return CoreActionResult.Unavailable(failure.message.orEmpty())
        } catch (invalid: IllegalArgumentException) {
            return CoreActionResult.Rejected(invalid.message ?: "Invalid host address.")
        }
        runtime.rebuildHostList()
        if (updated != null && (updated.direct != prior.direct || updated.relays != prior.relays)) {
            redialHostIfActive(updated, "connection_details_updated")
        }
        return CoreActionResult.Accepted
    }

    fun addHostDirectAddress(hostId: String, address: String): CoreActionResult {
        val clean = address.trim()
        LiveGoatCoreClientPairing.validateDirectAddress(clean)?.let { reason ->
            return CoreActionResult.Rejected(reason)
        }
        val pairing = pairingControllerProvider()
        val existing = pairing.getHost(hostId) ?: return CoreActionResult.Rejected("Unknown host '$hostId'.")
        if (existing.direct.any { it.equals(clean, ignoreCase = true) }) {
            return CoreActionResult.Rejected("That address is already saved.")
        }
        return try {
            val updated = pairing.addDirectAddress(hostId, clean)
            runtime.rebuildHostList()
            if (updated != null) redialHostIfActive(updated, "direct_address_added")
            CoreActionResult.Accepted
        } catch (failure: HostStorageFailure) {
            CoreActionResult.Unavailable(failure.message.orEmpty())
        }
    }

    fun removeHostDirectAddress(hostId: String, address: String): CoreActionResult {
        val pairing = pairingControllerProvider()
        if (pairing.getHost(hostId) == null) return CoreActionResult.Rejected("Unknown host '$hostId'.")
        return try {
            val updated = pairing.removeDirectAddress(hostId, address)
            runtime.rebuildHostList()
            if (updated != null) redialHostIfActive(updated, "direct_address_removed")
            CoreActionResult.Accepted
        } catch (failure: HostStorageFailure) {
            CoreActionResult.Unavailable(failure.message.orEmpty())
        }
    }

    /**
     * Tears down a live/pending socket and redials immediately with updated direct/relay endpoints.
     * Also immediately dials an enabled-but-disconnected host (unless explicitly user-disconnected or
     * revoked) so editing a broken URL or adding a working direct address recovers the link right away.
     */
    private fun redialHostIfActive(host: PersistedPairedHost, reason: String) {
        if (!host.isEnabled) return
        val activeOrPending = runtime.isConnected(host.environmentId) || runtime.hasPendingSocket(host.environmentId)
        if (activeOrPending) {
            LiveGoatCoreClientRuntimeSocketLifecycle.teardownForRedial(runtime, host.environmentId, reason)
            runtime.clearUserDisconnected(host.environmentId)
            tryDial(host, explicitDemand = true)
            return
        }
        if (runtime.reconnect.isUserDisconnected(host.environmentId) || runtime.reconnect.isRevoked(host.environmentId)) {
            return
        }
        tryDial(host, explicitDemand = true)
    }

    fun dependentPeerLabelsForHub(hubEnvironmentId: String): List<String> {
        val otherPairedIds = pairingControllerProvider().allHosts()
            .filter { it.environmentId != hubEnvironmentId }
            .flatMapTo(HashSet()) { listOf(it.environmentId, it.nodeId) }
        val allFleet = runtime.frames.fleetState.allMachines().filterNot { it.isLocalHub }
        val reachableElsewhere = allFleet
            .filter { it.hubEnvironmentId != hubEnvironmentId }
            .flatMapTo(HashSet()) { rec -> listOfNotNull(rec.nodeId, rec.penNodeId.takeIf { it.isNotBlank() }) }
        val seen = LinkedHashSet<String>()
        val labels = mutableListOf<String>()
        for (peer in allFleet) {
            if (peer.hubEnvironmentId != hubEnvironmentId) continue
            val peerIds = listOfNotNull(peer.nodeId, peer.penNodeId.takeIf { it.isNotBlank() })
            if (peerIds.any { it in otherPairedIds || it in reachableElsewhere }) continue
            if (seen.add(peer.nodeId)) {
                labels.add(peer.name.ifBlank { peer.nodeId })
            }
        }
        return labels
    }

    fun buildPairingHost(
        workspace: StateFlow<WorkspaceSnapshot>,
        cloudAuth: LiveCloudAuthAndQrController,
    ): PairingHost = LivePairingHost(
        scope = runtime.scope,
        workspaceFlow = workspace,
        pairingController = pairingControllerProvider(),
        cloudAuth = cloudAuth,
        isConnected = { envId -> runtime.isConnected(envId) },
        isAuthExpired = { workspaceFlow.value.connectionState is CoreConnectionState.AuthExpired },
        onSelectHost = ::switchActiveHost,
        onReconnectHost = ::reconnectHostById,
        onForgetHost = ::removeHost,
        onSetEnvironmentEnabled = ::setHostEnabled,
        onUpdateEnvironment = ::updateHost,
        fleetDependentsProvider = ::dependentPeerLabelsForHub,
        supervisorStateFor = runtime::connectionStateFor,
        clockMs = clockMs,
    )

    companion object {
        private const val SAVED_HOSTS_FIRST_RETRY_MS: Long = 1_000L
        private const val SAVED_HOSTS_RETRIES: Int = 5
        private val connectorByRuntimeLock = Any()
        private val connectorByRuntime = WeakHashMap<LiveGoatCoreClientRuntime, WeakReference<LiveGoatCoreClientHostConnector>>()

        private val connectorByWorkspace = WeakHashMap<MutableStateFlow<WorkspaceSnapshot>, WeakReference<LiveGoatCoreClientHostConnector>>()
        private val cloudAuthByWorkspace = WeakHashMap<MutableStateFlow<WorkspaceSnapshot>, WeakReference<LiveCloudAuthAndQrController>>()

        /** The app of each client, by its workspace: drafts of new tasks are kept per app. */
        private val applicationByWorkspace = WeakHashMap<MutableStateFlow<WorkspaceSnapshot>, Context>()

        suspend fun setHostEnabledForRuntime(
            runtime: LiveGoatCoreClientRuntime,
            hostId: String,
            enabled: Boolean,
        ): CoreActionResult {
            val connector = synchronized(connectorByRuntimeLock) { connectorByRuntime[runtime]?.get() }
                ?: return CoreActionResult.Unavailable("Host lifecycle connector is not attached.")
            return connector.setHostEnabled(hostId, enabled)
        }

        suspend fun clearRevokedHostForRuntime(runtime: LiveGoatCoreClientRuntime, hostId: String) {
            synchronized(connectorByRuntimeLock) { connectorByRuntime[runtime]?.get() }?.clearRevokedHost(hostId)
        }

        fun createPenHttp(
            penChannel: PenChannel,
            runtime: LiveGoatCoreClientRuntime,
            pairingProvider: () -> LiveGoatCoreClientPairing,
            ioDispatcher: CoroutineDispatcher,
            executeOverride: (suspend (JSONObject, ByteArray?) -> JSONObject)?,
        ): LivePenHttp = if (executeOverride != null) {
            LivePenHttp(
                channel = penChannel,
                hostFor = { pairingProvider().getHost(it) },
                identityFor = { pairingProvider().phoneIdentityFor(it) },
                socketFor = { runtime.resolveAttachedSocket(it)?.socketId },
                ioDispatcher = ioDispatcher,
                execute = executeOverride,
                transfers = PenTransfers(runtime.fastRecovery::transferring),
            )
        } else {
            LivePenHttp(
                channel = penChannel,
                hostFor = { pairingProvider().getHost(it) },
                identityFor = { pairingProvider().phoneIdentityFor(it) },
                socketFor = { runtime.resolveAttachedSocket(it)?.socketId },
                ioDispatcher = ioDispatcher,
                transfers = PenTransfers(runtime.fastRecovery::transferring),
            )
        }

        fun createCloudAuthController(
            bridge: NativeClientBridge,
            penChannel: PenChannel,
            secretStore: SecureSecretStore?,
            pairingProvider: () -> LiveGoatCoreClientPairing,
            penHttp: LivePenHttp,
            workspaceFlow: MutableStateFlow<WorkspaceSnapshot>,
            onReconnectHost: suspend (String) -> CoreActionResult,
            applicationContext: Context?,
            loginBaseUrl: String,
            allowLoopbackHttp: Boolean,
            httpTransportOverride: CloudAuthHttpTransport?,
            browserLauncherOverride: ((String) -> Boolean)?,
            ioDispatcher: CoroutineDispatcher,
            clockMs: () -> Long,
        ): LiveCloudAuthAndQrController = LiveCloudAuthAndQrController(
            bridge = bridge.also { if (applicationContext != null) synchronized(connectorByRuntimeLock) { applicationByWorkspace[workspaceFlow] = applicationContext } },
            penChannel = penChannel,
            secretStore = secretStore,
            pairingControllerProvider = pairingProvider,
            penHttp = penHttp,
            workspaceFlow = workspaceFlow,
            onReconnectHost = onReconnectHost,
            onRemoveHost = { id ->
                synchronized(connectorByRuntimeLock) { connectorByWorkspace[workspaceFlow]?.get() }?.removeHost(id)
                    ?: CoreActionResult.Unavailable("Host lifecycle connector is not attached.")
            },
            applicationContext = applicationContext,
            loginBaseUrl = loginBaseUrl,
            allowLoopbackHttp = allowLoopbackHttp,
            httpTransport = httpTransportOverride ?: UrlConnectionCloudAuthHttpTransport(allowLoopbackHttp),
            browserLauncher = browserLauncherOverride ?: { url ->
                val ctx = applicationContext
                if (ctx == null) false else runCatching {
                    val intent = Intent(Intent.ACTION_VIEW, Uri.parse(url))
                        .addCategory(Intent.CATEGORY_BROWSABLE)
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                    ctx.startActivity(intent)
                    true
                }.getOrDefault(false)
            },
            ioDispatcher = ioDispatcher,
            clockMs = clockMs,
        ).also { synchronized(connectorByRuntimeLock) { cloudAuthByWorkspace[workspaceFlow] = WeakReference(it) } }

        private fun requestPushSealKey(
            runtime: LiveGoatCoreClientRuntime, sealedPush: SealedPushProvisioner?, envId: String, accountId: String, deviceId: String,
        ) {
            if (sealedPush == null || !runtime.frames.hostSupportsCapability(envId, SealedPushProvisioner.CAPABILITY)) return
            val socketId = runtime.attachedSockets[envId]?.socketId ?: return
            val frame = sealedPush.begin(socketId, envId, accountId, deviceId) ?: return
            runCatching { runtime.bridge.sendRawTextFrame(socketId, frame) }.onFailure { sealedPush.retract(envId) }
        }

        /** Answers a push_seal_key frame with the confirmation it needs. */
        fun onPushSealKey(runtime: LiveGoatCoreClientRuntime, sealedPush: SealedPushProvisioner, envId: String, socketId: String, raw: String) {
            val confirmation = sealedPush.receive(socketId, envId, raw) ?: return
            runCatching { runtime.bridge.sendRawTextFrame(socketId, confirmation) }.onFailure { sealedPush.retract(envId) }
        }

        fun createPushController(
            bridge: NativeClientBridge,
            runtime: LiveGoatCoreClientRuntime,
            pairingProvider: () -> LiveGoatCoreClientPairing,
            cloudAuthController: LiveCloudAuthAndQrController,
            pushGatewayOverride: LivePushGateway?,
            ioDispatcher: CoroutineDispatcher,
            sealedPush: SealedPushProvisioner?,
            onPushRegisteredChanged: (Boolean) -> Unit,
        ): LiveFcmPushController = LiveFcmPushController(
            gateway = pushGatewayOverride ?: PenRelayPushGateway(bridge, ioDispatcher),
            connectedEnvironments = { runtime.connectedEnvironmentIds() },
            pushTargetForEnvironment = { envId -> runtime.frames.pushTargetFor(envId) },
            noiseKeyForEnvironment = { envId ->
                val pairing = pairingProvider()
                val host = pairing.getHost(envId)
                runCatching {
                    if (host != null) pairing.phoneIdentityFor(host).noiseKeyB64
                    else pairing.getOrCreatePhoneIdentity().noiseKeyB64
                }.getOrNull()
            },
            deviceIdForEnvironment = { envId ->
                val pairing = pairingProvider()
                runtime.frames.phoneIdFor(envId)?.takeIf { it.isNotBlank() }
                    ?: pairing.getHost(envId)?.deviceId?.takeIf { it.isNotBlank() }
                    ?: runCatching { pairing.getOrCreatePhoneIdentity().nodeId }.getOrDefault("android-phone")
            },
            entitlementProvider = { cloudAuthController.currentEntitlement() },
            onStateChanged = { nextState ->
                onPushRegisteredChanged(nextState.registered)
                runtime.reportPresenceForAll()
            },
            onRegistered = { envId, accountId, deviceId -> requestPushSealKey(runtime, sealedPush, envId, accountId, deviceId) },
        )
    }
}
