package si.goat.mobile.core.transport

import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.withContext
import org.json.JSONObject
import si.goat.mobile.BuildConfig
import si.goat.mobile.features.pairing.pairing.PenPairingOutcome
import si.goat.mobile.features.pairing.pairing.PenPairingView
import si.goat.mobile.features.pairing.pairing.PullRequestRouting
import si.goat.mobile.features.prs.EarlierPullRequestRouting
import si.goat.mobile.core.storage.CutoverPairedMachineStore
import si.goat.mobile.core.storage.SecureSecretStore
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.atomic.AtomicLong
import kotlin.coroutines.coroutineContext
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreLog
import si.goat.mobile.core.storage.HostStorageFailure
import si.goat.mobile.core.ffi.NativeClientBridge
import si.goat.mobile.core.auth.PairingState
import si.goat.mobile.core.ffi.PenPairingDialRequest
import si.goat.mobile.core.ffi.PenPhoneIdentityRecord
import si.goat.mobile.core.storage.hostStorage
import si.goat.mobile.core.storage.saveHostValue
import si.goat.mobile.features.library.projects.ApprovalSigner
import si.goat.mobile.features.secrets.SecretVaultStrings

/** A dial that failed on this phone: the bridge's error code (such as ERR_PEN_REFUSED) when it named one, never its raw message. */
internal data class HostDialFailure(val code: String?, val phoneKeyMissing: Boolean)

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
    /** Holds this phone's approval key. Null leaves the key out of the pairing. */
    private val approvalSigner: () -> ApprovalSigner? = { null },
) {
    private val lock = Any()
    private val confirmed = ConfirmedMachines(secretStore?.let(::MachinePinStore), clockMs)
    private val hostsByEnvId = LinkedHashMap<String, PersistedPairedHost>()
    private var hostsLoaded = false
    private val prRoutingByEnvId = LinkedHashMap<String, PullRequestRouting>()
    private var prRoutingLoaded = false
    /** What Settings kept on its own until Beta .33. Each computer's choice moves over when it is first read. */
    @Volatile internal var earlierRouting: EarlierPullRequestRouting? = null
    private val pairedInviteByNode = LinkedHashMap<String, String>()
    private val activePairingGeneration = AtomicLong(0L)
    private var activePairingIdLocked: String? = null
    private var activePairingIdGenerationLocked: Long = 0L

    @Volatile
    var lastPairedEnvironmentId: String? = null
        private set

    /** Called right before and right after each socket dial, so connection rows keep the last failure while a retry runs. */
    @Volatile
    var onDialObserved: ((environmentId: String) -> Unit)? = null

    private val dialFailures = ConcurrentHashMap<String, HostDialFailure>()

    /** Why the last dial of this machine failed before a socket opened; null once a dial starts normally. */
    fun lastDialFailure(environmentId: String): HostDialFailure? = dialFailures[environmentId]

    @Volatile
    private var cachedIdentity: PenPhoneIdentityRecord? = null

    private val migratedIdentities = MigratedPhoneIdentities(bridge, secretStore)

    fun loadPersistedHosts(): List<PersistedPairedHost> {
        return synchronized(lock) {
            val raw = hostStorage { secretStore?.getString(KEY_PAIRED_HOSTS) }
            val parsed = if (raw == null) emptyList() else try {
                PairingHostPersistence.parsePersistedHosts(raw) { penChannel.compiledDefaultRelays() }
            } catch (_: org.json.JSONException) {
                // Damaged for good: keep a copy and start over, or no computer could ever be paired again.
                secretStore?.saveHostValue("$KEY_PAIRED_HOSTS.unreadable", raw)
                emptyList()
            }
            hostsLoaded = true
            if (raw != null) {
                hostsByEnvId.clear()
                parsed.forEach { hostsByEnvId[it.environmentId] = it }
                loadPrRoutingLocked()
            }
            parsed
        }
    }

    /** Before the list changes: a list that was never read must not be replaced by a shorter one. */
    private fun requireHostsLoadedLocked() {
        if (!hostsLoaded) loadPersistedHosts()
    }

    private fun loadPrRoutingLocked() {
        prRoutingByEnvId.clear()
        val raw = runCatching { secretStore?.getString(KEY_PR_ROUTING) }.getOrElse { return }?.trim().orEmpty()
        prRoutingLoaded = true
        if (raw.isEmpty()) return
        val obj = runCatching { JSONObject(raw) }.getOrNull() ?: return
        val keys = obj.keys()
        while (keys.hasNext()) {
            val envId = keys.next()
            val wire = obj.optString(envId, "").trim()
            val parsed = PullRequestRouting.entries.firstOrNull { it.wire == wire } ?: continue
            prRoutingByEnvId[envId] = parsed
        }
    }

    fun getPullRequestRouting(environmentId: String): PullRequestRouting = synchronized(lock) {
        if (!prRoutingLoaded) loadPrRoutingLocked()
        val saved = prRoutingByEnvId[environmentId]
        val earlier = earlierRouting?.choice(environmentId) ?: return saved ?: PullRequestRouting.OFF
        // Off is saved as no entry, so without one the earlier choice is the only one known. Of two, the narrower one stays.
        val kept = if (saved == null) earlier else minOf(earlier, saved)
        runCatching { setPullRequestRouting(environmentId, kept) }
        kept
    }

    fun setPullRequestRouting(environmentId: String, routing: PullRequestRouting) {
        synchronized(lock) {
            if (!prRoutingLoaded) loadPrRoutingLocked()
            if (!prRoutingLoaded) throw HostStorageFailure()
            val next = LinkedHashMap(prRoutingByEnvId)
            if (routing == PullRequestRouting.OFF) next.remove(environmentId) else next[environmentId] = routing
            val obj = JSONObject()
            next.forEach { (k, v) -> obj.put(k, v.wire) }
            secretStore?.saveHostValue(KEY_PR_ROUTING, obj.toString())
            prRoutingByEnvId.clear()
            prRoutingByEnvId.putAll(next)
            earlierRouting?.forget(environmentId)
        }
    }

    fun setHostEnabled(environmentId: String, enabled: Boolean): PersistedPairedHost? = synchronized(lock) {
        val current = hostsByEnvId[environmentId] ?: return null
        val updated = current.copy(isEnabled = enabled)
        persistHostsLocked((hostsByEnvId + (environmentId to updated)).values)
        hostsByEnvId[environmentId] = updated
        updated
    }

    fun updateHost(environmentId: String, label: String, url: String): PersistedPairedHost? {
        val validated = validateHostUrl(url, compiledRelaysForParsing())
        if (validated is HostUrlValidation.Invalid) {
            throw IllegalArgumentException(validated.reason)
        }
        return synchronized(lock) {
            val current = hostsByEnvId[environmentId] ?: return null
            val cleanLabel = label.trim().ifEmpty { current.label }
            val updated = when (validated) {
                HostUrlValidation.LabelOnly -> current.copy(label = cleanLabel)
                is HostUrlValidation.AllowlistedRelay -> {
                    val nextRelays = listOf(validated.origin) + current.relays.filterNot { it.equals(validated.origin, ignoreCase = true) }
                    current.copy(label = cleanLabel, relays = nextRelays)
                }
                is HostUrlValidation.DirectAddress -> {
                    val nextDirect = listOf(validated.address) + current.direct.filterNot { it.equals(validated.address, ignoreCase = true) }
                    val nextManual = listOf(validated.address) + current.manualDirect.filterNot { it.equals(validated.address, ignoreCase = true) }
                    current.copy(
                        label = cleanLabel,
                        direct = nextDirect,
                        manualDirect = nextManual,
                        routeKind = PairingHostPersistence.computeRouteKind(nextDirect),
                    )
                }
                is HostUrlValidation.Invalid -> error(validated.reason)
            }
            persistHostsLocked((hostsByEnvId + (environmentId to updated)).values)
            hostsByEnvId[environmentId] = updated
            updated
        }
    }

    fun addDirectAddress(environmentId: String, address: String): PersistedPairedHost? = synchronized(lock) {
        val current = hostsByEnvId[environmentId] ?: return null
        val clean = address.trim()
        if (clean.isEmpty()) return current
        val nextDirect = if (current.direct.any { it.equals(clean, ignoreCase = true) }) current.direct else current.direct + clean
        val nextManual = if (current.manualDirect.any { it.equals(clean, ignoreCase = true) }) current.manualDirect else current.manualDirect + clean
        val updated = current.copy(
            direct = nextDirect,
            manualDirect = nextManual,
            routeKind = PairingHostPersistence.computeRouteKind(nextDirect),
        )
        persistHostsLocked((hostsByEnvId + (environmentId to updated)).values)
        hostsByEnvId[environmentId] = updated
        updated
    }

    fun removeDirectAddress(environmentId: String, address: String): PersistedPairedHost? = synchronized(lock) {
        val current = hostsByEnvId[environmentId] ?: return null
        val clean = address.trim()
        val nextDirect = current.direct.filterNot { it.equals(clean, ignoreCase = true) }
        val nextManual = current.manualDirect.filterNot { it.equals(clean, ignoreCase = true) }
        val updated = current.copy(
            direct = nextDirect,
            manualDirect = nextManual,
            routeKind = PairingHostPersistence.computeRouteKind(nextDirect),
        )
        persistHostsLocked((hostsByEnvId + (environmentId to updated)).values)
        hostsByEnvId[environmentId] = updated
        updated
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
            val host = hostsByEnvId[environmentId] ?: return false
            // The pin goes first: a record without a pin is safe, a pin without its record is not.
            if (!confirmed.forget(host)) throw HostStorageFailure()
            persistHostsLocked(hostsByEnvId.filterKeys { it != environmentId }.values)
            hostsByEnvId.remove(environmentId)
            dialFailures.remove(environmentId)
            earlierRouting?.forget(environmentId)
            if (prRoutingByEnvId.remove(environmentId) != null) {
                val obj = JSONObject()
                prRoutingByEnvId.forEach { (k, v) -> obj.put(k, v.wire) }
                runCatching { secretStore?.saveHostValue(KEY_PR_ROUTING, obj.toString()) }
            }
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
                    val msg = "GOAT2 pairs via QR code or goat2://pair link (the 6-digit code confirms an active pairing)."
                    onPairingState(PairingState.Failed(msg))
                    CoreActionResult.Rejected(msg)
                }

                is ParsedPairingPayload.PenTokenLink -> {
                    val msg = "Pairing link is missing a binary Pen QR payload. Scan the QR shown on your computer."
                    onPairingState(PairingState.Failed(msg))
                    CoreActionResult.Rejected(msg)
                }

                is ParsedPairingPayload.DirectHostUrl -> {
                    val msg = "Direct HTTP/HTTPS pairing requires a GOAT2 Pen QR payload from your computer."
                    onPairingState(PairingState.Failed(msg))
                    CoreActionResult.Rejected(msg)
                }
            }
        }
    }

    private fun cancelAndClosePairing(pairingId: String) {
        runCatching {
            bridge.pairRequest(
                pairingId = pairingId,
                method = "POST",
                path = "/api/pen/pair/cancel",
                body = "",
                timeoutMs = PAIR_CANCEL_TIMEOUT_MS,
            )
        }
        runCatching { bridge.pairClose(pairingId) }
    }

    suspend fun cancelActivePenPairing() {
        val idToClose = synchronized(lock) {
            activePairingGeneration.incrementAndGet()
            val prev = activePairingIdLocked
            activePairingIdLocked = null
            activePairingIdGenerationLocked = 0L
            prev
        }
        idToClose?.let { id ->
            withContext(ioDispatcher) {
                cancelAndClosePairing(id)
            }
        }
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

    private fun clearOpenedPairingId(generation: Long, pairingId: String): Boolean =
        synchronized(lock) {
            if (activePairingIdLocked == pairingId && activePairingIdGenerationLocked == generation) {
                activePairingIdLocked = null
                activePairingIdGenerationLocked = 0L
                true
            } else {
                false
            }
        }

    fun compiledRelaysForParsing(): List<String> =
        runCatching { bridge.compiledRelays() }.getOrDefault(penChannel.compiledDefaultRelays())

    fun inspectPenInviteAddress(rawPayload: String): String? {
        val qr = penInvite(rawPayload) ?: return null
        return qr.direct.firstOrNull()?.takeIf { it.isNotBlank() } ?: qr.nodeId.takeIf { it.isNotBlank() }
    }

    fun inspectPenInviteNodeId(rawPayload: String): String? = penInvite(rawPayload)?.nodeId?.takeIf { it.isNotBlank() }

    fun inspectPenInviteNoiseKey(rawPayload: String): String? = penInvite(rawPayload)?.serverNoisePubB64?.takeIf { it.isNotBlank() }

    private fun penInvite(rawPayload: String): DecodedPenPairQr? {
        val parsed = PairingLinkParser.parse(rawPayload, compiledRelaysForParsing(), clockMs() / 1000L)
        return ((parsed as? PairingParseResult.Valid)?.payload as? ParsedPairingPayload.PenQr)?.qr
    }

    /** [confirmNewKeys] is asked with the computer's name before a confirmed computer gets other keys. */
    suspend fun runPenPairingForHost(
        rawPayload: String,
        source: PairingSource = PairingSource.LINK,
        confirmNewKeys: suspend (String) -> Boolean = { false },
        onView: (PenPairingView) -> Unit,
    ): PenPairingOutcome {
        val compiledRelays = runCatching { bridge.compiledRelays() }
            .getOrDefault(penChannel.compiledDefaultRelays())
        return when (val parsed = PairingLinkParser.parse(rawPayload, compiledRelays, clockMs() / 1000L)) {
            is PairingParseResult.Invalid -> PenPairingOutcome.Failed(parsed.reason)
            is PairingParseResult.Valid -> when (val payload = parsed.payload) {
                is ParsedPairingPayload.PenQr -> pairWithPenQrOutcome(payload.qr, source, confirmNewKeys, onView)
                else -> PenPairingOutcome.Failed("Pairing link is missing a valid Pen QR payload.")
            }
        }
    }

    private suspend fun pairWithPenQr(qr: DecodedPenPairQr): CoreActionResult {
        val outcome = pairWithPenQrOutcome(qr, PairingSource.LINK, confirmNewKeys = { false }, onView = null)
        return when (outcome) {
            is PenPairingOutcome.Finished -> when (val view = outcome.view) {
                is PenPairingView.Paired -> CoreActionResult.Accepted
                is PenPairingView.Refused -> CoreActionResult.Rejected(view.reason)
                is PenPairingView.NotPaired -> CoreActionResult.Rejected(view.reason)
                PenPairingView.NotConfirmed -> CoreActionResult.Unavailable("Pairing timed out waiting for confirmation on your computer.")
                null -> CoreActionResult.Rejected("Pairing cancelled.")
                else -> CoreActionResult.Accepted
            }
            is PenPairingOutcome.Failed -> CoreActionResult.Unavailable(outcome.message)
        }
    }

    private suspend fun pairWithPenQrOutcome(
        qr: DecodedPenPairQr,
        source: PairingSource,
        confirmNewKeys: suspend (String) -> Boolean,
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
                confirmed.scanned(existingHost, qr, source)
                GoatCoreLog.i("Ignoring duplicate submit of already-paired Pen QR nodeId=${qr.nodeId} env=${existingHost.environmentId}")
                lastPairedEnvironmentId = existingHost.environmentId
                onPairingState(PairingState.Paired(existingHost.label, existingHost.routeKind))
                val pairedView = PenPairingView.Paired(deviceId = existingHost.deviceId, machineNodeId = existingHost.nodeId)
                onView?.invoke(pairedView)
                return@withContext PenPairingOutcome.Finished(pairedView)
            }
            val (generation, supersededPairingId) = startNewPairingGeneration()
            if (supersededPairingId != null) {
                GoatCoreLog.i("Cancelling and closing superseded Pen pairing handle before starting new attempt")
                cancelAndClosePairing(supersededPairingId)
            }
            executePenQrPairing(qr, generation, source, confirmNewKeys, onView)
        }

    private suspend fun executePenQrPairing(
        qr: DecodedPenPairQr,
        generation: Long,
        source: PairingSource,
        confirmNewKeys: suspend (String) -> Boolean,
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
            val msg = PairingHostPersistence.sanitizePairingError(error, "Could not reach Mac host over Pen.")
            onPairingState(PairingState.Failed(msg))
            return PenPairingOutcome.Failed(msg)
        }
        if (!registerOpenedPairingId(generation, opened.pairingId)) {
            runCatching { bridge.pairClose(opened.pairingId) }
            return PenPairingOutcome.Finished(null)
        }

        var pairSubmitted = false
        var pairCommitted = false
        var hostEnded = false
        return try {
            if (!isAttemptCurrent(generation)) return PenPairingOutcome.Finished(null)
            GoatCoreLog.i("Pen pairing opened nodeId=${qr.nodeId} awaiting host confirmation")
            onView?.invoke(PenPairingView.Requesting)
            onPairingState(PairingState.Submitting("Confirm code ${opened.code} on your computer"))
            val keyProof = approvalSigner()?.let {
                PairingKeyProof.create(it, identity.noisePubB64, opened.sasB64, SecretVaultStrings.of().pairingKeyReason)
            }
            if (!isAttemptCurrent(generation)) return PenPairingOutcome.Finished(null)
            val requestBody = JSONObject().apply {
                put("name", PairingHostPersistence.sanitizeDeviceName(android.os.Build.MODEL))
                put("platform", "android")
                put("appVersion", BuildConfig.VERSION_NAME)
                keyProof?.addTo(this)
            }.toString()

            pairSubmitted = true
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
            val pollDeadlineMs = clockMs() + PAIR_POLL_TOTAL_TIMEOUT_MS
            while ((response.status == 202 || response.status == 204) &&
                polls < MAX_PAIR_POLLS &&
                clockMs() < pollDeadlineMs &&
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

                    val replaced = synchronized(lock) {
                        requireHostsLoadedLocked()
                        confirmed.replacedBy(hostsByEnvId, environmentId, qr.nodeId, qr.serverNoisePubB64)
                    }
                    if (replaced != null && !confirmNewKeys(replaced.label)) {
                        if (!isAttemptCurrent(generation)) return PenPairingOutcome.Finished(null)
                        onPairingState(PairingState.Failed(KEYS_CHANGED_REASON))
                        val kept = PenPairingView.NotPaired(KEYS_CHANGED_REASON)
                        onView?.invoke(kept)
                        return PenPairingOutcome.Finished(kept)
                    }

                    // Atomic security gate: never persist or connect a superseded/cancelled pairing,
                    // and detach `activePairingIdLocked` inside the same lock so a post-commit cancel
                    // can never send `/api/pen/pair/cancel` for an already-committed pairing (#6752).
                    val committedHost = synchronized(lock) {
                        val replacedNow = confirmed.replacedBy(hostsByEnvId, environmentId, qr.nodeId, qr.serverNoisePubB64)
                        if (!isAttemptCurrent(generation) || replacedNow?.nodeId != replaced?.nodeId) {
                            null
                        } else {
                            if (replaced != null && !confirmed.forget(replaced)) throw HostStorageFailure()
                            val prior = hostsByEnvId[environmentId] ?: hostsByEnvId.values.firstOrNull { it.nodeId == qr.nodeId }
                            val mergedDirect = PairingHostPersistence.mergeDirectEndpoints(qr.direct, prior?.direct.orEmpty(), prior?.manualDirect.orEmpty())
                            val host = PersistedPairedHost(
                                environmentId = environmentId,
                                label = label,
                                nodeId = qr.nodeId,
                                remoteNoisePubB64 = qr.serverNoisePubB64,
                                deviceId = deviceId,
                                relays = relays,
                                direct = mergedDirect,
                                routeKind = PairingHostPersistence.computeRouteKind(mergedDirect),
                                isEnabled = prior?.isEnabled ?: true,
                                manualDirect = prior?.manualDirect.orEmpty(),
                            )
                            val nextMap = LinkedHashMap<String, PersistedPairedHost>(hostsByEnvId.size + 1)
                            for ((k, v) in hostsByEnvId) {
                                if (k != environmentId && v.nodeId != qr.nodeId) nextMap[k] = v
                            }
                            nextMap[environmentId] = host
                            persistHostsLocked(nextMap.values)
                            if (activePairingIdLocked == opened.pairingId &&
                                activePairingIdGenerationLocked == generation
                            ) {
                                activePairingIdLocked = null
                                activePairingIdGenerationLocked = 0L
                            }
                            hostsByEnvId.clear()
                            hostsByEnvId.putAll(nextMap)
                            pairedInviteByNode[qr.nodeId] = qr.inviteSecretB64
                            lastPairedEnvironmentId = environmentId
                            confirmed.scanned(host, qr, source)
                            host
                        }
                    } ?: return PenPairingOutcome.Finished(null)
                    pairCommitted = true
                    GoatCoreLog.i("Pen pairing accepted env=$environmentId label=$label deviceId=$deviceId route=${committedHost.routeKind}")
                    onPairingState(PairingState.Paired(label, committedHost.routeKind))
                    onHostPaired(committedHost)
                    onOpenManagedSocket(committedHost, identity)
                    val pairedView = PenPairingView.Paired(deviceId = deviceId, machineNodeId = qr.nodeId)
                    onView?.invoke(pairedView)
                    PenPairingOutcome.Finished(pairedView)
                }

                409 -> {
                    hostEnded = true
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
                    val msg = "Pairing timed out waiting for confirmation on your computer (HTTP ${response.status})."
                    onPairingState(PairingState.Failed(msg))
                    onView?.invoke(PenPairingView.NotConfirmed)
                    PenPairingOutcome.Finished(PenPairingView.NotConfirmed)
                }
            }
        } catch (error: Throwable) {
            if (error is kotlinx.coroutines.CancellationException) throw error
            if (!isAttemptCurrent(generation)) return PenPairingOutcome.Finished(null)
            GoatCoreLog.w("Pen pairing handshake failed nodeId=${qr.nodeId}", error)
            val msg = PairingHostPersistence.sanitizePairingError(error, "Pairing handshake failed.")
            onPairingState(PairingState.Failed(msg))
            PenPairingOutcome.Failed(msg)
        } finally {
            if (pairCommitted) {
                // Handle was detached atomically on commit; close the stream without cancelling.
                runCatching { bridge.pairClose(opened.pairingId) }
            } else {
                val shouldClose = clearOpenedPairingId(generation, opened.pairingId)
                if (shouldClose) {
                    if (pairSubmitted && !hostEnded) {
                        cancelAndClosePairing(opened.pairingId)
                    } else {
                        runCatching { bridge.pairClose(opened.pairingId) }
                    }
                }
            }
        }
    }

    /** Account data may change how a confirmed computer is reached, and never its keys or its name. */
    fun mergeCloudMachineMetadata(
        nodeId: String,
        label: String?,
        remoteNoisePubB64: String?,
        relays: List<String>,
        direct: List<String>,
    ): PersistedPairedHost? = synchronized(lock) {
        val cleanNode = nodeId.trim().ifEmpty { return null }
        val existing = hostsByEnvId.values.firstOrNull { it.nodeId == cleanNode || it.environmentId == cleanNode } ?: return null
        val updated = confirmed.withAccountData(existing, label, remoteNoisePubB64, relays, direct)
        if (updated == existing) return existing
        persistHostsLocked((hostsByEnvId + (existing.environmentId to updated)).values)
        hostsByEnvId[existing.environmentId] = updated
        updated
    }

    fun upsertCloudAdmittedHost(
        environmentId: String,
        nodeId: String,
        label: String,
        remoteNoisePubB64: String,
        deviceId: String,
        relays: List<String>,
        direct: List<String>,
    ): PersistedPairedHost {
        val committed = synchronized(lock) {
            requireHostsLoadedLocked()
            val host = confirmed.admitted(
                hostsByEnvId, environmentId, nodeId, label, remoteNoisePubB64, deviceId, relays, direct, ::compiledRelaysForParsing,
            )
            val effectiveEnv = host.environmentId
            val nextMap = LinkedHashMap<String, PersistedPairedHost>(hostsByEnvId.size + 1)
            for ((k, v) in hostsByEnvId) {
                if (k != effectiveEnv && v.nodeId != host.nodeId) nextMap[k] = v
            }
            nextMap[effectiveEnv] = host
            persistHostsLocked(nextMap.values)
            hostsByEnvId.clear()
            hostsByEnvId.putAll(nextMap)
            pairedInviteByNode.remove(host.nodeId)
            lastPairedEnvironmentId = effectiveEnv
            host
        }
        onHostPaired(committed)
        return committed
    }

    fun openManagedSocketForHost(host: PersistedPairedHost) {
        val envId = host.environmentId
        onDialObserved?.invoke(envId)
        try {
            val identity = phoneIdentityFor(host)
            onOpenManagedSocket(host, identity)
            dialFailures.remove(envId)
        } catch (cancelled: kotlinx.coroutines.CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            dialFailures[envId] = HostDialFailure(
                // The raw message may name addresses or keys: only the bridge's own error code is shown.
                code = failure.message?.let { DIAL_ERROR_CODE.find(it)?.value },
                phoneKeyMissing = failure is MissingMigratedPhoneKeyException,
            )
            throw failure
        } finally {
            onDialObserved?.invoke(envId)
        }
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
        secretStore?.saveHostValue(KEY_PAIRED_HOSTS, PairingHostPersistence.encodePersistedHosts(snapshot))
    }

    internal sealed interface HostUrlValidation {
        data object LabelOnly : HostUrlValidation
        data class AllowlistedRelay(val origin: String) : HostUrlValidation
        data class DirectAddress(val address: String) : HostUrlValidation
        data class Invalid(val reason: String) : HostUrlValidation
    }

    companion object {
        const val PEN_SERVICE_NAME: String = "goat2"
        const val PEN_WS_PATH: String = "/ws"
        const val KEY_PHONE_NOISE_KEY: String = "goat.pen.identity.v1"
        const val KEY_PAIRED_HOSTS: String = "goat.native.paired-hosts.v1"
        const val KEY_PR_ROUTING: String = "goat.native.pr-routing.v1"

        /** Shown as it is and translated by PairingViewCard. */
        const val KEYS_CHANGED_REASON: String = "This computer's keys changed. Scan the code on its screen to confirm it again."
        private val DIAL_ERROR_CODE = Regex("""ERR_[A-Z0-9_]{1,60}""")
        private const val PAIR_DIAL_TIMEOUT_MS: Long = 30_000L
        private const val PAIR_REQUEST_TIMEOUT_MS: Long = 30_000L
        // Must exceed the host's 25s GET /api/pen/pair/result long-poll hold.
        private const val PAIR_POLL_TIMEOUT_MS: Long = 35_000L
        private const val PAIR_CANCEL_TIMEOUT_MS: Long = 5_000L
        private const val PAIR_POLL_TOTAL_TIMEOUT_MS: Long = 120_000L
        private const val MAX_PAIR_POLLS: Int = 120

        internal fun validateDirectAddress(rawAddress: String): String? =
            PairingAddressValidation.validateDirectAddress(rawAddress)

        internal fun validateHostUrl(rawUrl: String, compiledRelays: List<String>): HostUrlValidation =
            PairingAddressValidation.validateHostUrl(rawUrl, compiledRelays)
    }
}
