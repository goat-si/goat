package si.goat.mobile.core.storage

import android.util.Log
import org.json.JSONArray
import org.json.JSONObject
import si.goat.mobile.app.CutoverMigrationState
import si.goat.mobile.core.auth.ConnectionRouteKind
import si.goat.mobile.core.storage.CutoverPairedMachineStore.Companion.strictNonBlankString
import si.goat.mobile.core.storage.CutoverPairedMachineStore.Companion.strictStringArray

/**
 * Outcome of one-time post-cutover hydration from migrated RN records into
 * [CutoverPairedMachineStore].
 */
data class CutoverHydrationResult(
    val machines: List<CutoverPairedMachineRecord>,
    val activeMachineId: String?,
    val skippedIncompleteCount: Int,
    val source: String,
    val didPersist: Boolean,
)

/**
 * Hydrates [CutoverPairedMachineStore] once from migrated RN records (`goat.catalog.metadata.v2`,
 * `goat.connection-catalog.v1`, `goat.pen.machines`, `goat.pen.machine.<node>`,
 * `goat.pen.pairing.<node>`, and `goat.pen.key.<publicKey>` / `goat.mobile.cloud.noiseKey.v1`).
 *
 * Mirrors iOS `#6745` + `#6766` 1:1:
 * 1. Hard cutover gate: refuses every non-completed [CutoverMigrationState] (`Pending`, `Running`,
 *    `Incomplete`, `Failed`) with zero [SecureSecretStore] reads/writes and zero SQLite opens.
 * 2. Idempotent & removal-safe: if `goat.native.paired-hosts.v1` already exists (from a prior
 *    hydration, native pairing, or explicit native removal leaving `"[]"`), performs zero writes.
 * 3. Authoritative catalog precedence: when `goat.catalog.metadata.v2` exists, its Pen targets and
 *    `hub.environmentId` are authoritative (respecting deliberate removals, matching RN
 *    `catalog-store.ts:531-532`), cross-checked against `goat.pen.machines`,
 *    `goat.pen.machine.<node>`, and `goat.pen.pairing.<node>`. Corrupt `v2` fails closed with zero
 *    fallback to stale `v1` or `goat.pen.machines`.
 * 4. Fail-closed per machine: any machine missing required identity, routes, private Noise key at
 *    `phoneKeyRef`, or a completed (`current`/`previous`, never `pending`-only) pairing record for
 *    QR-paired keys, or marked `refusedAt`, is omitted and counted in `skippedIncompleteCount`.
 */
object CutoverMachineHydrator {
    private const val LOG_TAG = "GoatCutoverHydrator"

    const val PEN_MACHINES_INDEX: String = "goat.pen.machines"
    const val PEN_MACHINE_PREFIX: String = "goat.pen.machine."
    const val PEN_PAIRINGS_INDEX: String = "goat.pen.pairings"
    const val PEN_PAIRING_PREFIX: String = "goat.pen.pairing."
    const val PEN_KEY_PREFIX: String = "goat.pen.key."
    const val CLOUD_NOISE_KEY_V1: String = "goat.mobile.cloud.noiseKey.v1"
    const val LEGACY_CONNECTION_CATALOG_V1: String = SQLiteCatalogMetadataProvider.LEGACY_CONNECTION_CATALOG_KEY

    private data class PenCandidate(
        val environmentId: String,
        val nodeId: String,
        val displayName: String,
        val remoteNoisePubB64: String,
        val deviceId: String,
        val relays: List<String>,
        val direct: List<String>,
        val phoneKeyRef: String,
    )

    private data class ExtractedCandidates(
        val source: String,
        val hubEnvironmentId: String?,
        val candidates: List<PenCandidate>,
        val preSkipped: Int,
    )

    private data class ParsedCatalogResult(
        val hubEnvironmentId: String?,
        val candidates: List<PenCandidate>,
        val preSkipped: Int,
    )

    fun penMachineKey(nodeId: String): String = "$PEN_MACHINE_PREFIX$nodeId"

    fun penPairingKey(nodeId: String): String = "$PEN_PAIRING_PREFIX$nodeId"

    fun penNoisePrivateKey(publicKey: String): String = "$PEN_KEY_PREFIX$publicKey"

    /** Exact Pen node ID validator matching RN `penSecureItems.ts:13` (`^[a-z2-7]{25}[aeimquy4]$`). */
    fun isValidPenNodeId(nodeId: String): Boolean {
        if (nodeId.length != 26) return false
        for (i in 0 until 25) {
            val c = nodeId[i]
            val isLower = c in 'a'..'z'
            val isBase32Digit = c in '2'..'7'
            if (!isLower && !isBase32Digit) return false
        }
        return nodeId[25] in "aeimquy4"
    }

    /** Strict allowlist for migrated Noise private key references (`goat.pen.key.<pub>` or cloud key). */
    fun isValidPhoneKeyRef(ref: String): Boolean {
        if (ref == CLOUD_NOISE_KEY_V1) return true
        if (!ref.startsWith(PEN_KEY_PREFIX)) return false
        if (ref.length <= PEN_KEY_PREFIX.length) return false
        return ref.none { it.isWhitespace() }
    }

    fun inferRouteKind(direct: List<String>): ConnectionRouteKind {
        if (direct.isEmpty()) return ConnectionRouteKind.PEN_RELAY
        if (direct.any(::isTailnetAddress)) return ConnectionRouteKind.TAILSCALE
        return ConnectionRouteKind.DIRECT_LAN
    }

    fun hydrateIfNeeded(
        cutoverState: CutoverMigrationState,
        store: CutoverPairedMachineStore,
        localCatalogMetadataProvider: LocalCatalogMetadataProvider?,
        onLog: (String) -> Unit = ::defaultLog,
    ): CutoverHydrationResult {
        if (!cutoverState.allowsClientStartup) {
            onLog("Cutover machine hydration refused: cutover gate not completed")
            return CutoverHydrationResult(
                machines = emptyList(),
                activeMachineId = null,
                skippedIncompleteCount = 0,
                source = "cutover_not_completed",
                didPersist = false,
            )
        }

        if (store.pairedMachinesKeyState() == PairedMachinesKeyState.PRESENT) {
            val existing = store.loadPairedMachines()
            val savedActive = store.loadActiveMachineId()
            val active = savedActive?.takeIf { id -> existing.any { it.environmentId == id } }
                ?: existing.firstOrNull()?.environmentId
            onLog("Cutover machine hydration skipped: native store already initialized (existingMachines=${existing.size})")
            return CutoverHydrationResult(
                machines = existing,
                activeMachineId = active,
                skippedIncompleteCount = 0,
                source = "already_initialized",
                didPersist = false,
            )
        }

        val extracted = extractCandidates(
            store = store,
            localCatalogMetadataProvider = localCatalogMetadataProvider,
            onLog = onLog,
        )
        if (extracted.candidates.isEmpty() && extracted.preSkipped == 0) {
            onLog("Cutover machine hydration: no migrated RN machines found (source=${extracted.source})")
            return CutoverHydrationResult(
                machines = emptyList(),
                activeMachineId = null,
                skippedIncompleteCount = 0,
                source = extracted.source,
                didPersist = false,
            )
        }

        val hydrated = ArrayList<CutoverPairedMachineRecord>(extracted.candidates.size)
        var skippedIncomplete = extracted.preSkipped
        val seenEnvIds = HashSet<String>()
        val seenNodeIds = HashSet<String>()

        for (candidate in extracted.candidates) {
            val record = validateAndBuildRecord(candidate, store)
            if (record == null) {
                skippedIncomplete += 1
                continue
            }
            if (!seenEnvIds.add(record.environmentId) || !seenNodeIds.add(record.nodeId)) {
                continue
            }
            hydrated.add(record)
        }

        val resolvedActiveId = extracted.hubEnvironmentId
            ?.takeIf { hubId -> hydrated.any { it.environmentId == hubId } }
            ?: hydrated.firstOrNull()?.environmentId

        if (hydrated.isEmpty()) {
            onLog(
                "Cutover machine hydration completed: source=${extracted.source} hydrated=0 skippedIncomplete=$skippedIncomplete activeRestored=false persisted=false",
            )
            return CutoverHydrationResult(
                machines = emptyList(),
                activeMachineId = null,
                skippedIncompleteCount = skippedIncomplete,
                source = extracted.source,
                didPersist = false,
            )
        }

        return when (store.savePairedMachinesIfAbsent(hydrated)) {
            PersistIfAbsentResult.PERSISTED -> {
                if (resolvedActiveId != null) {
                    store.saveActiveMachineIdIfAbsent(resolvedActiveId)
                }
                onLog(
                    "Cutover machine hydration completed: source=${extracted.source} hydrated=${hydrated.size} skippedIncomplete=$skippedIncomplete activeRestored=${resolvedActiveId != null} persisted=true",
                )
                CutoverHydrationResult(
                    machines = hydrated,
                    activeMachineId = resolvedActiveId,
                    skippedIncompleteCount = skippedIncomplete,
                    source = extracted.source,
                    didPersist = true,
                )
            }

            PersistIfAbsentResult.ALREADY_INITIALIZED -> {
                val existing = store.loadPairedMachines()
                val savedActive = store.loadActiveMachineId()
                val active = savedActive?.takeIf { id -> existing.any { it.environmentId == id } }
                    ?: existing.firstOrNull()?.environmentId
                onLog("Cutover machine hydration skipped: native store populated concurrently (existingMachines=${existing.size})")
                CutoverHydrationResult(
                    machines = existing,
                    activeMachineId = active,
                    skippedIncompleteCount = skippedIncomplete,
                    source = "already_initialized",
                    didPersist = false,
                )
            }

            PersistIfAbsentResult.WRITE_FAILED -> {
                onLog(
                    "Cutover machine hydration failed to persist: source=${extracted.source} hydrated=${hydrated.size} skippedIncomplete=$skippedIncomplete persisted=false",
                )
                CutoverHydrationResult(
                    machines = hydrated,
                    activeMachineId = resolvedActiveId,
                    skippedIncompleteCount = skippedIncomplete,
                    source = extracted.source,
                    didPersist = false,
                )
            }
        }
    }

    private fun extractCandidates(
        store: CutoverPairedMachineStore,
        localCatalogMetadataProvider: LocalCatalogMetadataProvider?,
        onLog: (String) -> Unit,
    ): ExtractedCandidates {
        // 1. Authoritative local catalog metadata envelope (`goat.catalog.metadata.v2`).
        // Fail closed on read/schema error so corrupt local catalog never falls back to stale blobs.
        if (localCatalogMetadataProvider != null) {
            val envelopeRaw = try {
                localCatalogMetadataProvider.readCatalogMetadataEnvelopeJson()
            } catch (_: Throwable) {
                onLog("Cutover machine hydration aborted: local catalog metadata read failed")
                return ExtractedCandidates("catalog_v2_error", null, emptyList(), 0)
            }
            if (envelopeRaw != null) {
                val validated = try {
                    SQLiteCatalogMetadataProvider.parseAndValidateV2Envelope(envelopeRaw)
                } catch (_: CatalogMetadataReadException) {
                    onLog("Cutover machine hydration aborted: local catalog metadata envelope invalid")
                    return ExtractedCandidates("catalog_v2_invalid", null, emptyList(), 0)
                }
                val envObj = parseJsonObject(validated.rawJson)
                val docRaw = envObj?.let { strictNonBlankString(it, "metadataDocumentRaw") }
                val docObj = docRaw?.let(::parseJsonObject)
                if (docObj == null) {
                    onLog("Cutover machine hydration aborted: local catalog metadata document invalid")
                    return ExtractedCandidates("catalog_v2_invalid", null, emptyList(), 0)
                }
                val parsed = parseCatalogV1Document(docObj, store)
                return ExtractedCandidates(
                    source = "catalog_v2",
                    hubEnvironmentId = parsed.hubEnvironmentId,
                    candidates = parsed.candidates,
                    preSkipped = parsed.preSkipped,
                )
            }
        }

        // 2. Fallback to migrated monolithic `goat.connection-catalog.v1` when v2 envelope is absent.
        val catalogV1Raw = store.readMigratedString(LEGACY_CONNECTION_CATALOG_V1)
        if (catalogV1Raw != null) {
            val docObj = parseJsonObject(catalogV1Raw)
            if (docObj != null && docObj.optInt("schemaVersion", -1) == 1) {
                val parsed = parseCatalogV1Document(docObj, store)
                if (parsed.candidates.isNotEmpty() || parsed.preSkipped > 0) {
                    return ExtractedCandidates(
                        source = "catalog_v1",
                        hubEnvironmentId = parsed.hubEnvironmentId,
                        candidates = parsed.candidates,
                        preSkipped = parsed.preSkipped,
                    )
                }
                val fromIndex = parsePenMachinesIndex(store)
                val source = if (fromIndex.candidates.isEmpty() && fromIndex.preSkipped == 0) {
                    "catalog_v1"
                } else {
                    "pen_machines_index"
                }
                return ExtractedCandidates(
                    source = source,
                    hubEnvironmentId = parsed.hubEnvironmentId,
                    candidates = fromIndex.candidates,
                    preSkipped = fromIndex.preSkipped,
                )
            }
        }

        // 3. Fallback to migrated `goat.pen.machines` index.
        val fromIndex = parsePenMachinesIndex(store)
        return ExtractedCandidates(
            source = if (fromIndex.candidates.isEmpty() && fromIndex.preSkipped == 0) "none" else "pen_machines_index",
            hubEnvironmentId = null,
            candidates = fromIndex.candidates,
            preSkipped = fromIndex.preSkipped,
        )
    }

    private fun parseCatalogV1Document(
        docObj: JSONObject,
        store: CutoverPairedMachineStore,
    ): ParsedCatalogResult {
        val hubObj = docObj.opt("hub") as? JSONObject
        val hubId = hubObj?.let { strictNonBlankString(it, "environmentId") }

        val indexedNodeIds: Set<String>? = store.readMigratedString(PEN_MACHINES_INDEX)?.let { rawIndex ->
            parseStrictStringArrayJson(rawIndex)?.toSet() ?: emptySet()
        }

        val rawTargets = docObj.opt("targets") as? JSONArray
        val candidates = ArrayList<PenCandidate>()
        var preSkipped = 0

        if (rawTargets != null) {
            for (i in 0 until rawTargets.length()) {
                val target = rawTargets.opt(i) as? JSONObject ?: continue
                if (strictNonBlankString(target, "_tag") != "Goat2PenConnectionTarget") continue

                val envId = strictNonBlankString(target, "environmentId")
                val label = strictNonBlankString(target, "label")
                val nodeId = strictNonBlankString(target, "nodeId")
                val noisePub = strictNonBlankString(target, "noisePub")
                val relays = strictStringArray(target, "relays")
                val phoneKeyRef = strictNonBlankString(target, "phoneKeyRef")
                if (envId == null || label == null || nodeId == null || noisePub == null || relays == null || phoneKeyRef == null) {
                    preSkipped += 1
                    continue
                }
                if (indexedNodeIds != null && !indexedNodeIds.contains(nodeId)) {
                    preSkipped += 1
                    continue
                }
                val targetDirect = strictStringArray(target, "direct").orEmpty()

                val rawMachine = store.readMigratedString(penMachineKey(nodeId))
                val machineObj = rawMachine?.let(::parseJsonObject)
                if (machineObj == null ||
                    strictNonBlankString(machineObj, "nodeId") != nodeId ||
                    strictNonBlankString(machineObj, "noisePub") != noisePub
                ) {
                    preSkipped += 1
                    continue
                }
                if (hasNonNullField(machineObj, "refusedAt")) {
                    preSkipped += 1
                    continue
                }
                val machineEnvId = strictNonBlankString(machineObj, "environmentId")
                if (machineEnvId != null && machineEnvId != envId) {
                    preSkipped += 1
                    continue
                }
                val machineKeyRef = strictNonBlankString(machineObj, "phoneKeyRef")
                if (machineKeyRef == null || machineKeyRef != phoneKeyRef) {
                    preSkipped += 1
                    continue
                }

                val manualDirect = strictStringArray(machineObj, "manualDirect").orEmpty()
                val machineDirect = strictStringArray(machineObj, "direct") ?: targetDirect
                val mergedDirect = cleanRoutes(manualDirect + targetDirect + machineDirect)
                val mergedRelays = relays.ifEmpty { strictStringArray(machineObj, "relays").orEmpty() }
                val deviceId = strictNonBlankString(machineObj, "deviceId").orEmpty()

                candidates.add(
                    PenCandidate(
                        environmentId = envId,
                        nodeId = nodeId,
                        displayName = label,
                        remoteNoisePubB64 = noisePub,
                        deviceId = deviceId,
                        relays = cleanRoutes(mergedRelays),
                        direct = mergedDirect,
                        phoneKeyRef = phoneKeyRef,
                    ),
                )
            }
        }

        return ParsedCatalogResult(hubEnvironmentId = hubId, candidates = candidates, preSkipped = preSkipped)
    }

    private fun parsePenMachinesIndex(store: CutoverPairedMachineStore): ParsedCatalogResult {
        val rawIndex = store.readMigratedString(PEN_MACHINES_INDEX) ?: return ParsedCatalogResult(null, emptyList(), 0)
        val nodeIds = parseStrictStringArrayJson(rawIndex) ?: return ParsedCatalogResult(null, emptyList(), 0)
        val candidates = ArrayList<PenCandidate>(nodeIds.size)
        var preSkipped = 0

        for (nodeId in nodeIds) {
            if (!isValidPenNodeId(nodeId)) {
                preSkipped += 1
                continue
            }
            val obj = store.readMigratedString(penMachineKey(nodeId))?.let(::parseJsonObject)
            if (obj == null || strictNonBlankString(obj, "nodeId") != nodeId) {
                preSkipped += 1
                continue
            }
            if (hasNonNullField(obj, "refusedAt")) {
                preSkipped += 1
                continue
            }
            val envId = strictNonBlankString(obj, "environmentId")
            val label = strictNonBlankString(obj, "label")
            val noisePub = strictNonBlankString(obj, "noisePub")
            val relays = strictStringArray(obj, "relays")
            val phoneKeyRef = strictNonBlankString(obj, "phoneKeyRef")
            if (envId == null || label == null || noisePub == null || relays == null || phoneKeyRef == null) {
                preSkipped += 1
                continue
            }
            val manualDirect = strictStringArray(obj, "manualDirect").orEmpty()
            val direct = strictStringArray(obj, "direct").orEmpty()
            val deviceId = strictNonBlankString(obj, "deviceId").orEmpty()
            candidates.add(
                PenCandidate(
                    environmentId = envId,
                    nodeId = nodeId,
                    displayName = label,
                    remoteNoisePubB64 = noisePub,
                    deviceId = deviceId,
                    relays = cleanRoutes(relays),
                    direct = cleanRoutes(manualDirect + direct),
                    phoneKeyRef = phoneKeyRef,
                ),
            )
        }
        return ParsedCatalogResult(hubEnvironmentId = null, candidates = candidates, preSkipped = preSkipped)
    }

    private fun validateAndBuildRecord(
        candidate: PenCandidate,
        store: CutoverPairedMachineStore,
    ): CutoverPairedMachineRecord? {
        if (!isValidPenNodeId(candidate.nodeId) ||
            candidate.environmentId.isEmpty() ||
            candidate.displayName.isEmpty() ||
            candidate.remoteNoisePubB64.isEmpty() ||
            candidate.remoteNoisePubB64.any { it.isWhitespace() } ||
            !isValidPhoneKeyRef(candidate.phoneKeyRef) ||
            (candidate.relays.isEmpty() && candidate.direct.isEmpty())
        ) {
            return null
        }

        // Verify migrated private Noise key exists at phoneKeyRef.
        val privateKey = store.loadPhoneNoiseKeyB64(candidate.phoneKeyRef)
        if (privateKey.isNullOrEmpty()) return null

        // Verify pairing record consistency for QR-paired keys; reject pending-only records.
        if (candidate.phoneKeyRef.startsWith(PEN_KEY_PREFIX)) {
            if (!isPairingRecordValidForCompletedMachine(candidate.nodeId, candidate.phoneKeyRef, store)) {
                return null
            }
        } else {
            val rawPairing = store.readMigratedString(penPairingKey(candidate.nodeId))
            if (rawPairing != null && !isPairingRecordWellFormed(rawPairing)) {
                return null
            }
        }

        return CutoverPairedMachineRecord(
            environmentId = candidate.environmentId,
            label = candidate.displayName,
            nodeId = candidate.nodeId,
            remoteNoisePubB64 = candidate.remoteNoisePubB64,
            deviceId = candidate.deviceId,
            relays = candidate.relays,
            direct = candidate.direct,
            routeKind = inferRouteKind(candidate.direct),
            phoneKeyRef = candidate.phoneKeyRef,
        )
    }

    private fun isPairingRecordValidForCompletedMachine(
        nodeId: String,
        expectedPhoneKeyRef: String,
        store: CutoverPairedMachineStore,
    ): Boolean {
        val raw = store.readMigratedString(penPairingKey(nodeId)) ?: return false
        val obj = parseJsonObject(raw) ?: return false
        if (!isPairingRecordWellFormed(obj)) return false
        for (slotName in listOf("current", "previous")) {
            val slot = obj.opt(slotName) as? JSONObject ?: continue
            val keyObj = slot.opt("key") as? JSONObject ?: continue
            if (strictNonBlankString(keyObj, "privateKeyRef") == expectedPhoneKeyRef) {
                return true
            }
        }
        return false
    }

    private fun isPairingRecordWellFormed(rawJson: String): Boolean {
        val obj = parseJsonObject(rawJson) ?: return false
        return isPairingRecordWellFormed(obj)
    }

    private fun isPairingRecordWellFormed(obj: JSONObject): Boolean {
        var foundSlot = false
        for (slotName in listOf("pending", "current", "previous")) {
            if (!obj.has(slotName) || obj.isNull(slotName)) continue
            val slot = obj.opt(slotName) as? JSONObject ?: return false
            val keyObj = slot.opt("key") as? JSONObject ?: return false
            val publicKey = strictNonBlankString(keyObj, "publicKey") ?: return false
            val privateKeyRef = strictNonBlankString(keyObj, "privateKeyRef") ?: return false
            if (privateKeyRef != penNoisePrivateKey(publicKey)) return false
            if (hasNonNullField(keyObj, "privateKey")) return false
            foundSlot = true
        }
        return foundSlot
    }

    private fun hasNonNullField(obj: JSONObject, key: String): Boolean =
        obj.has(key) && !obj.isNull(key)

    private fun parseJsonObject(raw: String): JSONObject? = runCatching {
        JSONObject(raw)
    }.getOrNull()

    private fun parseStrictStringArrayJson(raw: String): List<String>? = runCatching {
        val arr = JSONArray(raw)
        val out = ArrayList<String>(arr.length())
        for (i in 0 until arr.length()) {
            val elem = arr.opt(i) as? String ?: return null
            out.add(elem)
        }
        out
    }.getOrNull()

    private fun cleanRoutes(routes: List<String>): List<String> {
        val seen = LinkedHashSet<String>(routes.size)
        for (route in routes) {
            val trimmed = route.trim()
            if (trimmed.isNotEmpty()) seen.add(trimmed)
        }
        return seen.toList()
    }

    private fun isTailnetAddress(address: String): Boolean {
        val lower = address.lowercase()
        if (lower.startsWith("[fd7a:115c:a1e0:") || lower.contains(".ts.net")) return true
        if (lower.startsWith("100.")) {
            val dotIdx = lower.indexOf('.', startIndex = 4)
            val second = if (dotIdx > 4) {
                lower.substring(4, dotIdx).toIntOrNull()
            } else {
                lower.substring(4).toIntOrNull()
            }
            if (second != null && second in 64..127) return true
        }
        return false
    }

    private fun defaultLog(message: String) {
        runCatching { Log.i(LOG_TAG, message) }
    }
}
