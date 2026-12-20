package si.goat.mobile.core.transport

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.BuildConfig
import si.goat.mobile.features.pairing.pairing.PenPairingOutcome
import si.goat.mobile.features.pairing.pairing.PenPairingView
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.SecureSecretStore
import java.util.concurrent.atomic.AtomicLong
import kotlin.coroutines.coroutineContext
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.storage.HostStorageFailure
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.ffi.PenPairingDialRequest
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.storage.hostStorage
import si.goat.mobile.core.storage.saveHostValue

/**
 * Durable record for a Pen-paired GOAT 2 host machine persisted inside [SecureSecretStore]
 * (hardware-backed `EncryptedSharedPreferences`, excluded from Android Auto Backup).
 *
 * [phoneKeyRef] is set only for machines restored from the RN app by the cutover hydrator: it names
 * the migrated Noise key the host knows this phone by. Natively paired machines leave it null and
 * dial with the shared identity ([LiveGoatCoreClientPairing.KEY_PHONE_NOISE_KEY]).
 */
internal data class PersistedPairedHost(
    val environmentId: String,
    val label: String,
    val nodeId: String,
    val remoteNoisePubB64: String,
    val deviceId: String,
    val relays: List<String>,
    val direct: List<String>,
    val routeKind: ConnectionRouteKind,
    val phoneKeyRef: String? = null,
)

/**
 * Path 1 (Pairing & Pen Transport) controller for [LiveGoatCoreClient]:
 * - Decodes real GOAT 2 Pen QR v1/v2 payloads via [PairingLinkParser]
 * - Generates/loads phone Pen identity (`pen_pairing_new_identity` / `identity_from_noise_key`)
 * - Executes Noise IKpsk2 `pair_open` -> `POST /api/pen/pair` -> `GET /api/pen/pair/result`
 * - Persists paired hosts in [SecureSecretStore] and opens managed Pen WebSockets via
 *   `NativeClientHandle.open_managed_socket` (`service = "goat2"`, `ws_path = "/ws"`).
 */
internal class LiveGoatCoreClientPairing(
    private val bridge: NativeClientBridge,
    private val penChannel: PenChannel,
    private val secretStore: SecureSecretStore?,
    private val onPairingState: (PairingState) -> Unit,
    private val onHostPaired: (PersistedPairedHost) -> Unit,
    private val onOpenManagedSocket: (PersistedPairedHost, PenPhoneIdentityRecord) -> Unit,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val clockMs: () -> Long = { System.currentTimeMillis() },
) {
    private val lock = Any()
    private val hostsByEnvId = LinkedHashMap<String, PersistedPairedHost>()
    private val pairedInviteByNode = LinkedHashMap<String, String>()
    private val activePairingGeneration = AtomicLong(0L)
    private var activePairingIdLocked: String? = null
    private var activePairingIdGenerationLocked: Long = 0L

    @Volatile
    var lastPairedEnvironmentId: String? = null
        private set

    @Volatile
    private var cachedIdentity: PenPhoneIdentityRecord? = null

    private val migratedIdentities = MigratedPhoneIdentities(bridge, secretStore)

    fun loadPersistedHosts(): List<PersistedPairedHost> {
        val raw = hostStorage { secretStore?.getString(KEY_PAIRED_HOSTS) } ?: return emptyList()
        val parsed = hostStorage {
            val arr = JSONArray(raw)
            buildList {
                for (i in 0 until arr.length()) {
                    val o = arr.optJSONObject(i) ?: continue
                    val envId = o.optString("environmentId", "").trim()
                    val nodeId = o.optString("nodeId", "").trim()
                    val remotePub = o.optString("remoteNoisePubB64", "").trim()
                    if (envId.isEmpty() || nodeId.isEmpty() || remotePub.isEmpty()) continue
                    val direct = LiveGoatCoreClientProjections.parseStringList(o.optJSONArray("direct"))
                    val relays = LiveGoatCoreClientProjections.parseStringList(o.optJSONArray("relays"))
                    val route = when {
                        direct.any { it.startsWith("100.") } -> ConnectionRouteKind.TAILSCALE
                        direct.isNotEmpty() -> ConnectionRouteKind.DIRECT_LAN
                        else -> ConnectionRouteKind.PEN_RELAY
                    }
                    add(
                        PersistedPairedHost(
                            environmentId = envId,
                            label = o.optString("label", envId),
                            nodeId = nodeId,
                            remoteNoisePubB64 = remotePub,
                            deviceId = o.optString("deviceId", ""),
                            relays = if (relays.isEmpty() && direct.isNotEmpty()) {
                                emptyList()
                            } else {
                                relays.ifEmpty { penChannel.compiledDefaultRelays() }
                            },
                            direct = direct,
                            routeKind = route,
                            // Absent means natively paired. Present but blank, null or not a string stays
                            // unusable ("") so the machine fails closed and never takes the shared key.
                            phoneKeyRef = if (o.has("phoneKeyRef")) {
                                (o.opt("phoneKeyRef") as? String)?.trim().orEmpty()
                            } else {
                                null
                            },
                        ),
                    )
                }
            }
        }
        synchronized(lock) {
            hostsByEnvId.clear()
            parsed.forEach { hostsByEnvId[it.environmentId] = it }
        }
        return parsed
    }

    fun getHost(environmentId: String): PersistedPairedHost? =
        synchronized(lock) { hostsByEnvId[environmentId] }

    /** The machine the person last chose (the RN hub after cutover), saved as `goat.native.active-host-id.v1`. */
    fun loadSavedActiveHostId(): String? =
        hostStorage { secretStore?.getString(CutoverPairedMachineStore.KEY_ACTIVE_HOST_ID) }?.trim()?.takeIf { it.isNotEmpty() }

    fun saveActiveHostId(environmentId: String) {
        secretStore?.saveHostValue(CutoverPairedMachineStore.KEY_ACTIVE_HOST_ID, environmentId)
    }

    fun allHosts(): List<PersistedPairedHost> =
        synchronized(lock) { hostsByEnvId.values.toList() }

    fun removeHost(environmentId: String): Boolean {
        return synchronized(lock) {
            if (!hostsByEnvId.containsKey(environmentId)) return false
            persistHostsLocked(hostsByEnvId.filterKeys { it != environmentId }.values)
            hostsByEnvId.remove(environmentId)
            true
        }
    }

    fun getOrCreatePhoneIdentity(): PenPhoneIdentityRecord {
        cachedIdentity?.let { return it }
        val existingKey = hostStorage { secretStore?.getString(KEY_PHONE_NOISE_KEY) }?.trim().orEmpty()
        if (existingKey.isNotEmpty()) {
            val loaded = hostStorage { bridge.identityFromNoiseKey(existingKey) }
            synchronized(lock) {
                cachedIdentity?.let { return it }
                cachedIdentity = loaded
            }
            return loaded
        }
        val created = bridge.newPenIdentity()
        synchronized(lock) {
            cachedIdentity?.let { return it }
            if (created.noiseKeyB64.isBlank()) throw HostStorageFailure()
            secretStore?.saveHostValue(KEY_PHONE_NOISE_KEY, created.noiseKeyB64)
            cachedIdentity = created
        }
        return created
    }

    suspend fun submitPairingLink(rawLink: String): CoreActionResult {
        val compiledRelays = runCatching { bridge.compiledRelays() }
            .getOrDefault(penChannel.compiledDefaultRelays())

        return when (val parsed = PairingLinkParser.parse(rawLink, compiledRelays, clockMs() / 1000L)) {
            is PairingParseResult.Invalid -> {
                onPairingState(PairingState.Failed(parsed.reason))
                CoreActionResult.Rejected(parsed.reason)
            }

            is PairingParseResult.Valid -> when (val payload = parsed.payload) {
                is ParsedPairingPayload.PenQr -> pairWithPenQr(payload.qr)

                is ParsedPairingPayload.ManualCode -> {
                    val msg = "GOAT 2 pairs via QR code or goat2://pair link (the 6-digit code confirms an active pairing)."
                    onPairingState(PairingState.Failed(msg))
                    CoreActionResult.Rejected(msg)
                }

                is ParsedPairingPayload.PenTokenLink -> {
                    val msg = "Pairing link is missing a binary Pen QR payload. Scan the QR shown on your MacBook Pro."
                    onPairingState(PairingState.Failed(msg))
                    CoreActionResult.Rejected(msg)
                }

                is ParsedPairingPayload.DirectHostUrl -> {
                    val msg = "Direct HTTP/HTTPS pairing requires a GOAT 2 Pen QR payload from your MacBook Pro."
                    onPairingState(PairingState.Failed(msg))
                    CoreActionResult.Rejected(msg)
                }
            }
        }
    }

    fun cancelActivePenPairing() {
        val idToClose = synchronized(lock) {
            activePairingGeneration.incrementAndGet()
            val prev = activePairingIdLocked
            activePairingIdLocked = null
            activePairingIdGenerationLocked = 0L
            prev
        }
        idToClose?.let { id -> runCatching { bridge.pairClose(id) } }
    }

    private fun isAttemptCurrent(generation: Long): Boolean =
        activePairingGeneration.get() == generation

    private fun startNewPairingGeneration(): Pair<Long, String?> = synchronized(lock) {
        val nextGen = activePairingGeneration.incrementAndGet()
        val prevId = activePairingIdLocked
        activePairingIdLocked = null
        activePairingIdGenerationLocked = 0L
        nextGen to prevId
    }

    private fun registerOpenedPairingId(generation: Long, pairingId: String): Boolean = synchronized(lock) {
        if (!isAttemptCurrent(generation)) return false
        activePairingIdLocked = pairingId
        activePairingIdGenerationLocked = generation
        return true
    }

    private fun clearOpenedPairingId(generation: Long, pairingId: String) {
        synchronized(lock) {
            if (activePairingIdLocked == pairingId && activePairingIdGenerationLocked == generation) {
                activePairingIdLocked = null
                activePairingIdGenerationLocked = 0L
            }
        }
    }

    fun inspectPenInviteAddress(rawPayload: String): String? {
        val compiledRelays = runCatching { bridge.compiledRelays() }
            .getOrDefault(penChannel.compiledDefaultRelays())
        val parsed = PairingLinkParser.parse(rawPayload, compiledRelays, clockMs() / 1000L)
        val qr = ((parsed as? PairingParseResult.Valid)?.payload as? ParsedPairingPayload.PenQr)?.qr ?: return null
        return qr.direct.firstOrNull()?.takeIf { it.isNotBlank() } ?: qr.nodeId.takeIf { it.isNotBlank() }
    }

    fun inspectPenInviteNodeId(rawPayload: String): String? {
        val compiledRelays = runCatching { bridge.compiledRelays() }
            .getOrDefault(penChannel.compiledDefaultRelays())
        val parsed = PairingLinkParser.parse(rawPayload, compiledRelays, clockMs() / 1000L)
        val qr = ((parsed as? PairingParseResult.Valid)?.payload as? ParsedPairingPayload.PenQr)?.qr ?: return null
        return qr.nodeId.takeIf { it.isNotBlank() }
    }

    suspend fun runPenPairingForHost(
        rawPayload: String,
        onView: (PenPairingView) -> Unit,
    ): PenPairingOutcome {
        val compiledRelays = runCatching { bridge.compiledRelays() }
            .getOrDefault(penChannel.compiledDefaultRelays())
        return when (val parsed = PairingLinkParser.parse(rawPayload, compiledRelays, clockMs() / 1000L)) {
            is PairingParseResult.Invalid -> PenPairingOutcome.Failed(parsed.reason)
            is PairingParseResult.Valid -> when (val payload = parsed.payload) {
                is ParsedPairingPayload.PenQr -> pairWithPenQrOutcome(payload.qr, onView)
                else -> PenPairingOutcome.Failed("Pairing link is missing a valid Pen QR payload.")
            }
        }
    }

    private suspend fun pairWithPenQr(qr: DecodedPenPairQr): CoreActionResult {
        val outcome = pairWithPenQrOutcome(qr, onView = null)
        return when (outcome) {
            is PenPairingOutcome.Finished -> when (val view = outcome.view) {
                is PenPairingView.Paired -> CoreActionResult.Accepted
                is PenPairingView.Refused -> CoreActionResult.Rejected(view.reason)
                is PenPairingView.NotPaired -> CoreActionResult.Rejected(view.reason)
                PenPairingView.NotConfirmed -> CoreActionResult.Unavailable("Pairing timed out waiting for confirmation on your Mac.")
                null -> CoreActionResult.Rejected("Pairing cancelled.")
                else -> CoreActionResult.Accepted
            }
            is PenPairingOutcome.Failed -> CoreActionResult.Unavailable(outcome.message)
        }
    }

    private suspend fun pairWithPenQrOutcome(
        qr: DecodedPenPairQr,
        onView: ((PenPairingView) -> Unit)?,
    ): PenPairingOutcome =
        withContext(ioDispatcher) {
            val existingHost = synchronized(lock) {
                if (pairedInviteByNode[qr.nodeId] == qr.inviteSecretB64) {
                    hostsByEnvId.values.firstOrNull { it.nodeId == qr.nodeId }
                } else {
                    null
                }
            }
            if (existingHost != null) {
                GoatCoreLog.i("Ignoring duplicate submit of already-paired Pen QR nodeId=${qr.nodeId} env=${existingHost.environmentId}")
                lastPairedEnvironmentId = existingHost.environmentId
                onPairingState(PairingState.Paired(existingHost.label, existingHost.routeKind))
                val pairedView = PenPairingView.Paired(deviceId = existingHost.deviceId, machineNodeId = existingHost.nodeId)
                onView?.invoke(pairedView)
                return@withContext PenPairingOutcome.Finished(pairedView)
            }
            val (generation, supersededPairingId) = startNewPairingGeneration()
            if (supersededPairingId != null) {
                GoatCoreLog.i("Closing superseded Pen pairing handle before starting new attempt")
                runCatching { bridge.pairClose(supersededPairingId) }
            }
            executePenQrPairing(qr, generation, onView)
        }

    private suspend fun executePenQrPairing(
        qr: DecodedPenPairQr,
        generation: Long,
        onView: ((PenPairingView) -> Unit)?,
    ): PenPairingOutcome {
        if (!isAttemptCurrent(generation)) return PenPairingOutcome.Finished(null)
        val replacing = synchronized(lock) { hostsByEnvId.values.any { it.nodeId == qr.nodeId } }
        onView?.invoke(PenPairingView.Dialling(replacing = replacing))
        onPairingState(PairingState.Submitting("Dialling host via Pen..."))
        val identity = try {
            getOrCreatePhoneIdentity()
        } catch (error: Throwable) {
            if (error is kotlinx.coroutines.CancellationException) throw error
            if (!isAttemptCurrent(generation)) return PenPairingOutcome.Finished(null)
            GoatCoreLog.e("Unable to load phone Pen identity")
            val msg = "Unable to load phone Pen identity (${error::class.simpleName})."
            onPairingState(PairingState.Failed(msg))
            return PenPairingOutcome.Failed(msg)
        }

        val relays = if (qr.relays.isEmpty() && qr.direct.isNotEmpty()) {
            emptyList()
        } else {
            qr.relays.ifEmpty {
                runCatching { bridge.compiledRelays() }.getOrDefault(penChannel.compiledDefaultRelays())
            }
        }
        GoatCoreLog.i("Pen pairing dial started nodeId=${qr.nodeId} phoneNodeId=${identity.nodeId} relays=${relays.size} direct=${qr.direct.size}")
        val dial = PenPairingDialRequest(
            nodeId = qr.nodeId,
            remoteNoisePubB64 = qr.serverNoisePubB64,
            localNoiseKeyB64 = identity.noiseKeyB64,
            relays = relays,
            direct = qr.direct,
            service = PEN_SERVICE_NAME,
            timeoutMs = PAIR_DIAL_TIMEOUT_MS,
        )

        val opened = try {
            bridge.pairOpen(dial, qr.inviteSecretB64)
        } catch (error: Throwable) {
            if (error is kotlinx.coroutines.CancellationException) throw error
            if (!isAttemptCurrent(generation)) return PenPairingOutcome.Finished(null)
            GoatCoreLog.w("Pen pairOpen failed nodeId=${qr.nodeId}", error)
            val msg = sanitizePairingError(error, "Could not reach Mac host over Pen.")
            onPairingState(PairingState.Failed(msg))
            return PenPairingOutcome.Failed(msg)
        }
        if (!registerOpenedPairingId(generation, opened.pairingId)) {
            runCatching { bridge.pairClose(opened.pairingId) }
            return PenPairingOutcome.Finished(null)
        }

        return try {
            if (!isAttemptCurrent(generation)) return PenPairingOutcome.Finished(null)
            GoatCoreLog.i("Pen pairing opened nodeId=${qr.nodeId} awaiting host confirmation")
            onView?.invoke(PenPairingView.Requesting)
            onPairingState(PairingState.Submitting("Confirm code ${opened.code} on your Mac"))
            val requestBody = JSONObject().apply {
                put("name", sanitizeDeviceName(android.os.Build.MODEL))
                put("platform", "android")
                put("appVersion", BuildConfig.VERSION_NAME)
            }.toString()

            var response = bridge.pairRequest(
                pairingId = opened.pairingId,
                method = "POST",
                path = "/api/pen/pair",
                body = requestBody,
                timeoutMs = PAIR_REQUEST_TIMEOUT_MS,
            )
            if (!isAttemptCurrent(generation)) return PenPairingOutcome.Finished(null)
            if (response.status == 202 || response.status == 204) {
                onView?.invoke(PenPairingView.Code(opened.code))
            }

            var polls = 0
            while ((response.status == 202 || response.status == 204) &&
                polls < MAX_PAIR_POLLS &&
                isAttemptCurrent(generation) &&
                coroutineContext.isActive
            ) {
                polls += 1
                if (response.status == 204) {
                    delay(250L)
                }
                if (!isAttemptCurrent(generation)) return PenPairingOutcome.Finished(null)
                response = bridge.pairRequest(
                    pairingId = opened.pairingId,
                    method = "GET",
                    path = "/api/pen/pair/result",
                    body = "",
                    timeoutMs = PAIR_POLL_TIMEOUT_MS,
                )
            }
            if (!isAttemptCurrent(generation)) return PenPairingOutcome.Finished(null)

            when (response.status) {
                200 -> {
                    val bodyJson = runCatching { JSONObject(response.body) }.getOrNull()
                    val deviceId = bodyJson?.optString("deviceId", "").orEmpty().trim()
                    val environmentId = bodyJson?.optString("environmentId", "").orEmpty().trim()
                    val label = bodyJson?.optString("label", "").orEmpty().trim()
                    if (deviceId.isEmpty() || environmentId.isEmpty() || label.isEmpty()) {
                        if (!isAttemptCurrent(generation)) return PenPairingOutcome.Finished(null)
                        val msg = "Host returned an incomplete pairing response."
                        onPairingState(PairingState.Failed(msg))
                        return PenPairingOutcome.Failed(msg)
                    }

                    val routeKind = when {
                        qr.direct.any { it.startsWith("100.") } -> ConnectionRouteKind.TAILSCALE
                        qr.direct.isNotEmpty() -> ConnectionRouteKind.DIRECT_LAN
                        else -> ConnectionRouteKind.PEN_RELAY
                    }
                    val host = PersistedPairedHost(
                        environmentId = environmentId,
                        label = label,
                        nodeId = qr.nodeId,
                        remoteNoisePubB64 = qr.serverNoisePubB64,
                        deviceId = deviceId,
                        relays = relays,
                        direct = qr.direct,
                        routeKind = routeKind,
                    )
                    // Atomic security gate: never persist or connect a superseded/cancelled pairing.
                    val committed = synchronized(lock) {
                        if (!isAttemptCurrent(generation)) {
                            false
                        } else {
                            persistHostsLocked((hostsByEnvId + (environmentId to host)).values)
                            hostsByEnvId[environmentId] = host
                            pairedInviteByNode[qr.nodeId] = qr.inviteSecretB64
                            lastPairedEnvironmentId = environmentId
                            true
                        }
                    }
                    if (!committed) return PenPairingOutcome.Finished(null)
                    GoatCoreLog.i("Pen pairing accepted env=$environmentId label=$label deviceId=$deviceId route=$routeKind")
                    onPairingState(PairingState.Paired(label, routeKind))
                    onHostPaired(host)
                    onOpenManagedSocket(host, identity)
                    val pairedView = PenPairingView.Paired(deviceId = deviceId, machineNodeId = qr.nodeId)
                    onView?.invoke(pairedView)
                    PenPairingOutcome.Finished(pairedView)
                }

                409 -> {
                    if (!isAttemptCurrent(generation)) return PenPairingOutcome.Finished(null)
                    val reason = runCatching {
                        JSONObject(response.body).optString("reason", "Pairing was declined on the host.")
                    }.getOrDefault("Pairing was declined on the host.")
                    GoatCoreLog.w("Pen pairing refused (409) nodeId=${qr.nodeId} reason=$reason")
                    onPairingState(PairingState.Failed(reason))
                    val refusedView = PenPairingView.Refused(reason)
                    onView?.invoke(refusedView)
                    PenPairingOutcome.Finished(refusedView)
                }

                else -> {
                    if (!isAttemptCurrent(generation)) return PenPairingOutcome.Finished(null)
                    GoatCoreLog.w("Pen pairing timed out nodeId=${qr.nodeId} status=${response.status}")
                    val msg = "Pairing timed out waiting for confirmation on your Mac (HTTP ${response.status})."
                    onPairingState(PairingState.Failed(msg))
                    onView?.invoke(PenPairingView.NotConfirmed)
                    PenPairingOutcome.Finished(PenPairingView.NotConfirmed)
                }
            }
        } catch (error: Throwable) {
            if (error is kotlinx.coroutines.CancellationException) throw error
            if (!isAttemptCurrent(generation)) return PenPairingOutcome.Finished(null)
            GoatCoreLog.w("Pen pairing handshake failed nodeId=${qr.nodeId}", error)
            val msg = sanitizePairingError(error, "Pairing handshake failed.")
            onPairingState(PairingState.Failed(msg))
            PenPairingOutcome.Failed(msg)
        } finally {
            clearOpenedPairingId(generation, opened.pairingId)
            runCatching { bridge.pairClose(opened.pairingId) }
        }
    }

    fun openManagedSocketForHost(host: PersistedPairedHost) {
        val identity = phoneIdentityFor(host)
        onOpenManagedSocket(host, identity)
    }

    /**
     * The phone identity [host] knows: the migrated key named by [PersistedPairedHost.phoneKeyRef]
     * for a restored machine (failing closed with [MissingMigratedPhoneKeyException], never falling
     * back to another key), else the shared native identity. Mirrors iOS
     * `LiveGoatCoreClientPairing.loadPhoneIdentity(for:)`.
     */
    fun phoneIdentityFor(host: PersistedPairedHost): PenPhoneIdentityRecord {
        val ref = host.phoneKeyRef ?: return getOrCreatePhoneIdentity()
        return migratedIdentities.resolve(ref)
    }

    private fun persistHostsLocked(snapshot: Collection<PersistedPairedHost>) {
        val arr = JSONArray()
        for (host in snapshot) {
            arr.put(
                JSONObject().apply {
                    put("environmentId", host.environmentId)
                    put("label", host.label)
                    put("nodeId", host.nodeId)
                    put("remoteNoisePubB64", host.remoteNoisePubB64)
                    put("deviceId", host.deviceId)
                    put("relays", JSONArray(host.relays))
                    put("direct", JSONArray(host.direct))
                    host.phoneKeyRef?.let { put("phoneKeyRef", it) }
                },
            )
        }
        secretStore?.saveHostValue(KEY_PAIRED_HOSTS, arr.toString())
    }

    private fun sanitizeDeviceName(raw: String?): String {
        val cleaned = raw.orEmpty()
            .filter { ch -> ch.code in 0x20..0x7E || ch.code >= 0xA0 }
            .trim()
            .take(64)
        return cleaned.ifEmpty { "GOAT Android" }
    }

    private fun sanitizePairingError(error: Throwable, fallback: String): String {
        val raw = error.message?.trim().orEmpty()
        if (raw.contains("ERR_PEN_REFUSED", ignoreCase = true) || raw.contains("4401")) {
            return "Pairing link was refused or already used on the host. Generate a fresh pairing QR and try again."
        }
        if (raw.isEmpty() || raw.length > 160 || raw.contains("noiseKey", ignoreCase = true)) {
            return fallback
        }
        return raw
    }

    companion object {
        const val PEN_SERVICE_NAME: String = "goat2"
        const val PEN_WS_PATH: String = "/ws"
        const val KEY_PHONE_NOISE_KEY: String = "goat.pen.identity.v1"
        const val KEY_PAIRED_HOSTS: String = "goat.native.paired-hosts.v1"
        private const val PAIR_DIAL_TIMEOUT_MS: Long = 30_000L
        private const val PAIR_REQUEST_TIMEOUT_MS: Long = 30_000L
        // Must exceed the host's 25s GET /api/pen/pair/result long-poll hold.
        private const val PAIR_POLL_TIMEOUT_MS: Long = 35_000L
        private const val MAX_PAIR_POLLS: Int = 6
    }
}
