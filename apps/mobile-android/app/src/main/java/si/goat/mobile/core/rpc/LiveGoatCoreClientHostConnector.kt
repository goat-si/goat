package si.goat.mobile.core.rpc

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
import org.json.JSONObject
import si.goat.mobile.core.auth.CloudAuthHttpTransport
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.auth.LiveCloudAuthAndQrController
import si.goat.mobile.core.auth.UrlConnectionCloudAuthHttpTransport
import si.goat.mobile.core.ffi.LivePenHttp
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.models.CoreConnectionState
import si.goat.mobile.core.models.WorkspaceSnapshot
import si.goat.mobile.core.push.LiveFcmPushController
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
import si.goat.mobile.features.bots.LiveBotAvatarCache
import si.goat.mobile.features.devtools.LiveThreadsTerminalsStore
import si.goat.mobile.features.pairing.pairing.LivePairingHost
import si.goat.mobile.features.pairing.pairing.PairingHost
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
) {
    /** Machines restored from the RN app whose migrated key is unusable, with the message to show. */
    private val phoneKeyProblems = ConcurrentHashMap<String, String>()

    fun clearPhoneKeyProblem(environmentId: String) {
        phoneKeyProblems.remove(environmentId)
    }

    fun startStartupDialing() {
        runtime.scope.launch {
            val pairing = pairingControllerProvider()
            val (loaded, saved) = try {
                pairing.loadPersistedHosts() to pairing.loadSavedActiveHostId()
            } catch (failure: HostStorageFailure) {
                workspaceFlow.update {
                    it.copy(connectionState = CoreConnectionState.Error(failure.message.orEmpty()), isOffline = true)
                }
                return@launch
            }
            if (loaded.isEmpty()) return@launch
            val hosts = loaded.sortedByDescending { it.environmentId == saved }
            if (runtime.activeEnvironmentId == null) {
                runtime.activeEnvironmentId = hosts.first().environmentId
            }
            runtime.rebuildHostList()
            runtime.paintHotShellFromCache()
            // First wave (active host + up to 3 peers) dials immediately; larger fleets stagger in waves
            // so 21+ paired machines never burst Pen socket handshakes simultaneously.
            hosts.filter { it.isEnabled }.forEachIndexed { index, host ->
                val staggerMs = LiveGoatCoreClientReconnect.computeWaveStaggerDelayMs(index)
                if (staggerMs <= 0L) {
                    tryDial(host)
                } else {
                    runtime.scope.launch {
                        delay(staggerMs)
                        if (isVisible() &&
                            pairing.getHost(host.environmentId) != null &&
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
    }

    suspend fun reconnectHostById(envId: String): CoreActionResult {
        val host = pairingControllerProvider().getHost(envId)
            ?: return CoreActionResult.Unavailable("Host metadata not found.")
        runtime.clearUserDisconnected(envId)
        return tryDial(host)
    }

    fun tryDial(host: PersistedPairedHost): CoreActionResult = try {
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
        CoreActionResult.Unavailable(message)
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

    suspend fun refreshWorkspace(): CoreActionResult {
        val attached = runtime.resolveAttachedSocket(null)
            ?: return CoreActionResult.Unavailable("No paired host is connected.")
        runtime.onHostConnected(attached)
        runtime.paintHotShellFromCache()
        return CoreActionResult.Accepted
    }

    suspend fun switchActiveHost(hostId: String): CoreActionResult {
        val pairing = pairingControllerProvider()
        val host = pairing.getHost(hostId) ?: return CoreActionResult.Rejected("Unknown host '$hostId'.")
        try {
            pairing.saveActiveHostId(host.environmentId)
        } catch (failure: HostStorageFailure) {
            return CoreActionResult.Unavailable(failure.message.orEmpty())
        }
        runtime.activeEnvironmentId = host.environmentId
        runtime.rebuildHostList()
        if (runtime.projectConnectedActiveHost(host)) return CoreActionResult.Accepted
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
        return tryDial(host)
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
        pushController.clearEnvironment(hostId)
        onPushStateSynced(pushController.pushRegistrationState.value.registered)
        val pairing = pairingControllerProvider()
        try {
            pairing.removeHost(hostId)
        } catch (failure: HostStorageFailure) {
            return CoreActionResult.Unavailable(failure.message.orEmpty())
        }
        phoneKeyProblems.remove(hostId)
        botAvatarCache.clearEnvironment(hostId)
        runtime.frames.clearEnvironment(hostId)
        terminalsStore.clearEnvironment(hostId)
        if (runtime.activeEnvironmentId == hostId) {
            runtime.activeEnvironmentId = pairing.allHosts().firstOrNull()?.environmentId
        }
        runtime.rebuildHostList()
        return CoreActionResult.Accepted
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
        return if (enabled) {
            reconnectHostById(hostId)
        } else {
            disconnectHost(hostId)
        }
    }

    suspend fun updateHost(hostId: String, label: String, url: String): CoreActionResult {
        val cleanLabel = label.trim()
        if (cleanLabel.isEmpty()) return CoreActionResult.Rejected("Enter a machine label.")
        val cleanUrl = url.trim()
        if (cleanUrl.any { it.isWhitespace() || it.isISOControl() }) {
            return CoreActionResult.Rejected("Enter a valid address or URL without spaces.")
        }
        val pairing = pairingControllerProvider()
        if (pairing.getHost(hostId) == null) {
            return CoreActionResult.Rejected("Unknown host '$hostId'.")
        }
        try {
            pairing.updateHost(hostId, cleanLabel, cleanUrl)
        } catch (failure: HostStorageFailure) {
            return CoreActionResult.Unavailable(failure.message.orEmpty())
        }
        runtime.rebuildHostList()
        return CoreActionResult.Accepted
    }

    fun addHostDirectAddress(hostId: String, address: String): CoreActionResult {
        val clean = address.trim()
        if (clean.isEmpty()) return CoreActionResult.Rejected("Enter an IP address or hostname.")
        if (clean.any { it.isWhitespace() || it.isISOControl() } || clean.contains("://")) {
            return CoreActionResult.Rejected(
                "Enter an IP address or hostname without a scheme (for example 100.64.0.10 or studio.ts.net:47022).",
            )
        }
        val pairing = pairingControllerProvider()
        val existing = pairing.getHost(hostId) ?: return CoreActionResult.Rejected("Unknown host '$hostId'.")
        if (existing.direct.any { it.equals(clean, ignoreCase = true) }) {
            return CoreActionResult.Rejected("That address is already saved.")
        }
        return try {
            pairing.addDirectAddress(hostId, clean)
            runtime.rebuildHostList()
            CoreActionResult.Accepted
        } catch (failure: HostStorageFailure) {
            CoreActionResult.Unavailable(failure.message.orEmpty())
        }
    }

    fun removeHostDirectAddress(hostId: String, address: String): CoreActionResult {
        val pairing = pairingControllerProvider()
        if (pairing.getHost(hostId) == null) return CoreActionResult.Rejected("Unknown host '$hostId'.")
        return try {
            pairing.removeDirectAddress(hostId, address)
            runtime.rebuildHostList()
            CoreActionResult.Accepted
        } catch (failure: HostStorageFailure) {
            CoreActionResult.Unavailable(failure.message.orEmpty())
        }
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
        clockMs = clockMs,
    )

    companion object {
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
            )
        } else {
            LivePenHttp(
                channel = penChannel,
                hostFor = { pairingProvider().getHost(it) },
                identityFor = { pairingProvider().phoneIdentityFor(it) },
                socketFor = { runtime.resolveAttachedSocket(it)?.socketId },
                ioDispatcher = ioDispatcher,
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
            bridge = bridge,
            penChannel = penChannel,
            secretStore = secretStore,
            pairingControllerProvider = pairingProvider,
            penHttp = penHttp,
            workspaceFlow = workspaceFlow,
            onReconnectHost = onReconnectHost,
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
        )

        fun createPushController(
            bridge: NativeClientBridge,
            runtime: LiveGoatCoreClientRuntime,
            pairingProvider: () -> LiveGoatCoreClientPairing,
            cloudAuthController: LiveCloudAuthAndQrController,
            pushGatewayOverride: LivePushGateway?,
            ioDispatcher: CoroutineDispatcher,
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
        )
    }
}
