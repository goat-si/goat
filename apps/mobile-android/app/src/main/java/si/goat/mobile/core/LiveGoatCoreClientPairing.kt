package si.goat.mobile.core

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.BuildConfig
import si.goat.mobile.cutover.SecureSecretStore
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.coroutines.coroutineContext

/**
 * Durable record for a Pen-paired GOAT 2 host machine persisted inside [SecureSecretStore]
 * (hardware-backed `EncryptedSharedPreferences`, excluded from Android Auto Backup).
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
    private val pairingInFlight = AtomicBoolean(false)

    @Volatile
    private var cachedIdentity: PenPhoneIdentityRecord? = null

    fun loadPersistedHosts(): List<PersistedPairedHost> {
        val raw = secretStore?.getString(KEY_PAIRED_HOSTS) ?: return emptyList()
        val parsed = runCatching {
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
                            relays = relays.ifEmpty { penChannel.compiledDefaultRelays() },
                            direct = direct,
                            routeKind = route,
                        ),
                    )
                }
            }
        }.getOrDefault(emptyList())
        synchronized(lock) {
            hostsByEnvId.clear()
            parsed.forEach { hostsByEnvId[it.environmentId] = it }
        }
        return parsed
    }

    fun getHost(environmentId: String): PersistedPairedHost? =
        synchronized(lock) { hostsByEnvId[environmentId] }

    fun allHosts(): List<PersistedPairedHost> =
        synchronized(lock) { hostsByEnvId.values.toList() }

    fun removeHost(environmentId: String): Boolean {
        val removed = synchronized(lock) { hostsByEnvId.remove(environmentId) != null }
        if (removed) persistHostsLocked()
        return removed
    }

    fun getOrCreatePhoneIdentity(): PenPhoneIdentityRecord {
        cachedIdentity?.let { return it }
        val existingKey = secretStore?.getString(KEY_PHONE_NOISE_KEY)?.trim().orEmpty()
        if (existingKey.isNotEmpty()) {
            val loaded = bridge.identityFromNoiseKey(existingKey)
            synchronized(lock) {
                cachedIdentity?.let { return it }
                cachedIdentity = loaded
            }
            return loaded
        }
        val created = bridge.newPenIdentity()
        synchronized(lock) {
            cachedIdentity?.let { return it }
            cachedIdentity = created
        }
        if (created.noiseKeyB64.isNotEmpty()) {
            val persisted = secretStore?.putString(KEY_PHONE_NOISE_KEY, created.noiseKeyB64) ?: false
            if (!persisted) {
                GoatCoreLog.w("Phone Pen identity generated in memory only (secretStore unavailable or write failed); cached for session")
            }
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

    private suspend fun pairWithPenQr(qr: DecodedPenPairQr): CoreActionResult =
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
                onPairingState(PairingState.Paired(existingHost.label, existingHost.routeKind))
                return@withContext CoreActionResult.Accepted
            }
            if (!pairingInFlight.compareAndSet(false, true)) {
                GoatCoreLog.w("Pairing attempt ignored while another Pen pairing is already in flight")
                return@withContext CoreActionResult.Rejected("Pairing is already in progress.")
            }
            try {
                executePenQrPairing(qr)
            } finally {
                pairingInFlight.set(false)
            }
        }

    private suspend fun executePenQrPairing(qr: DecodedPenPairQr): CoreActionResult {
        onPairingState(PairingState.Submitting("Dialling host via Pen..."))
        val identity = try {
            getOrCreatePhoneIdentity()
        } catch (error: Throwable) {
            GoatCoreLog.e("Unable to load phone Pen identity", error)
            val msg = "Unable to load phone Pen identity (${error::class.simpleName})."
            onPairingState(PairingState.Failed(msg))
            return CoreActionResult.Unavailable(msg)
        }

        val relays = qr.relays.ifEmpty {
            runCatching { bridge.compiledRelays() }.getOrDefault(penChannel.compiledDefaultRelays())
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
            GoatCoreLog.w("Pen pairOpen failed nodeId=${qr.nodeId}", error)
            val msg = sanitizePairingError(error, "Could not reach Mac host over Pen.")
            onPairingState(PairingState.Failed(msg))
            return CoreActionResult.Unavailable(msg)
        }

        return try {
            GoatCoreLog.i("Pen pairing opened nodeId=${qr.nodeId} awaiting host confirmation")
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

            var polls = 0
            while ((response.status == 202 || response.status == 204) &&
                polls < MAX_PAIR_POLLS &&
                coroutineContext.isActive
            ) {
                polls += 1
                if (response.status == 204) {
                    delay(250L)
                }
                response = bridge.pairRequest(
                    pairingId = opened.pairingId,
                    method = "GET",
                    path = "/api/pen/pair/result",
                    body = "",
                    timeoutMs = PAIR_POLL_TIMEOUT_MS,
                )
            }

            when (response.status) {
                200 -> {
                    val bodyJson = runCatching { JSONObject(response.body) }.getOrNull()
                    val deviceId = bodyJson?.optString("deviceId", "").orEmpty().trim()
                    val environmentId = bodyJson?.optString("environmentId", "").orEmpty().trim()
                    val label = bodyJson?.optString("label", "").orEmpty().trim()
                    if (deviceId.isEmpty() || environmentId.isEmpty() || label.isEmpty()) {
                        val msg = "Host returned an incomplete pairing response."
                        onPairingState(PairingState.Failed(msg))
                        return CoreActionResult.Rejected(msg)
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
                    synchronized(lock) {
                        hostsByEnvId[environmentId] = host
                        pairedInviteByNode[qr.nodeId] = qr.inviteSecretB64
                    }
                    persistHostsLocked()
                    GoatCoreLog.i("Pen pairing accepted env=$environmentId label=$label deviceId=$deviceId route=$routeKind")
                    onPairingState(PairingState.Paired(label, routeKind))
                    onHostPaired(host)
                    onOpenManagedSocket(host, identity)
                    CoreActionResult.Accepted
                }

                409 -> {
                    val reason = runCatching {
                        JSONObject(response.body).optString("reason", "Pairing was declined on the host.")
                    }.getOrDefault("Pairing was declined on the host.")
                    GoatCoreLog.w("Pen pairing refused (409) nodeId=${qr.nodeId} reason=$reason")
                    onPairingState(PairingState.Failed(reason))
                    CoreActionResult.Rejected(reason)
                }

                else -> {
                    GoatCoreLog.w("Pen pairing timed out nodeId=${qr.nodeId} status=${response.status}")
                    val msg = "Pairing timed out waiting for confirmation on your Mac (HTTP ${response.status})."
                    onPairingState(PairingState.Failed(msg))
                    CoreActionResult.Unavailable(msg)
                }
            }
        } catch (error: Throwable) {
            GoatCoreLog.w("Pen pairing handshake failed nodeId=${qr.nodeId}", error)
            val msg = sanitizePairingError(error, "Pairing handshake failed.")
            onPairingState(PairingState.Failed(msg))
            CoreActionResult.Unavailable(msg)
        } finally {
            bridge.pairClose(opened.pairingId)
        }
    }

    fun openManagedSocketForHost(host: PersistedPairedHost) {
        val identity = getOrCreatePhoneIdentity()
        onOpenManagedSocket(host, identity)
    }

    private fun persistHostsLocked() {
        val snapshot = synchronized(lock) { hostsByEnvId.values.toList() }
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
                },
            )
        }
        secretStore?.putString(KEY_PAIRED_HOSTS, arr.toString())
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
