import Foundation

/// Outcome of one-time post-cutover hydration from migrated RN records into `NativePairedMachineStore`.
public struct CutoverHydrationResult: Sendable, Equatable {
    public let machines: [PersistedPairedMachineRecord]
    public let activeMachineID: String?
    public let skippedIncompleteCount: Int
    public let source: String
    public let didPersist: Bool

    /// A saved list was found and its contents could not be decoded.
    static let undecodableSource = "machine_list_undecodable"

    /// The saved list could not be read, so empty `machines` says nothing about which computers are saved. Hydrate again
    /// later. After a Keychain failure, do not write the native list before that has worked. A list that cannot be decoded
    /// is replaced by the next pairing.
    public var needsRetry: Bool { source == "keychain_locked" || source == "keychain_error" || source == Self.undecodableSource }

    public init(
        machines: [PersistedPairedMachineRecord],
        activeMachineID: String?,
        skippedIncompleteCount: Int,
        source: String,
        didPersist: Bool
    ) {
        self.machines = machines
        self.activeMachineID = activeMachineID
        self.skippedIncompleteCount = skippedIncompleteCount
        self.source = source
        self.didPersist = didPersist
    }
}

/// Hydrates `NativePairedMachineStore` once from migrated RN records (`goat.catalog.metadata.v2`,
/// `goat.connection-catalog.v1`, `goat.pen.machines`, `goat.pen.machine.<node>`,
/// `goat.pen.pairing.<node>`, and `goat.pen.key.<publicKey>` / `goat.mobile.cloud.noiseKey.v1`).
///
/// Rules:
/// 1. Idempotent & native-safe: if `goat.native.ios.paired-machines.v1` already exists in native
///    Keychain (whether from a prior cutover hydration, native pairing, or explicit native removal),
///    hydration does NOT run and performs zero Keychain writes.
/// 2. Authoritative catalog precedence: when `goat.catalog.metadata.v2` exists, its Pen targets and
///    `hub.environmentId` are authoritative (respecting deliberate removals, matching RN
///    `catalog-store.ts:531-532`), cross-checked against `goat.pen.machine.<node>` and
///    `goat.pen.pairing.<node>`. When local catalog metadata is absent, falls back to
///    `goat.connection-catalog.v1` and then `goat.pen.machines`.
/// 3. Fail-closed per machine: any machine missing required identity, routes, private key at
///    `phoneKeyRef`, or a completed (`current`/`previous`, never `pending`-only) pairing record for
///    QR-paired keys, or marked `refusedAt`, is omitted rather than producing a half-paired entry.
public enum CutoverMachineHydrator {
    private struct PenCandidate {
        let environmentID: String
        let nodeID: String
        let displayName: String
        let remoteNoisePubB64: String
        let relays: [String]
        let direct: [String]
        let phoneKeyRef: String
    }

    /// Per-pass memoization for migrated Keychain reads (both hits and misses) so hydration never
    /// hits `SecItemCopyMatching` twice for the same key across catalog/index/pairing/key-ref lookups.
    private final class MigratedReadCache {
        private let store: NativePairedMachineStore
        private var migratedStrings: [String: String?] = [:]
        private var phoneKeys: [String: String?] = [:]

        init(store: NativePairedMachineStore) {
            self.store = store
        }

        func readMigratedString(forKey key: String) -> String? {
            if let cached = migratedStrings[key] {
                return cached
            }
            let value = store.readMigratedString(forKey: key)
            migratedStrings.updateValue(value, forKey: key)
            return value
        }

        func loadPhoneNoiseKeyB64(forKeyRef keyRef: String) -> String? {
            if let cached = phoneKeys[keyRef] {
                return cached
            }
            let value = store.loadPhoneNoiseKeyB64(forKeyRef: keyRef)
            phoneKeys.updateValue(value, forKey: keyRef)
            return value
        }
    }

    public static func hydrateIfNeeded(
        cutoverState: CutoverMigrationState,
        store: NativePairedMachineStore,
        localCatalogMetadataProvider: (any LocalCatalogMetadataProvider)?
    ) -> CutoverHydrationResult {
        guard cutoverState.allowsClientStartup else {
            GoatCoreLog.warning("Cutover machine hydration refused: cutover gate not completed")
            return CutoverHydrationResult(
                machines: [],
                activeMachineID: nil,
                skippedIncompleteCount: 0,
                source: "cutover_not_completed",
                didPersist: false
            )
        }
        switch store.persistedMachinesKeyLookup() {
        case .found(let data):
            // Decode directly from the single Keychain lookup result without re-querying Keychain.
            guard let existing = decodeSavedMachines(data) else { return undecodableResult(skippedIncompleteCount: 0) }
            let savedActive = store.loadActiveMachineID()
            let active = savedActive.flatMap { id in existing.contains(where: { $0.environmentID == id }) ? id : nil }
                ?? existing.first?.environmentID
            GoatCoreLog.info("Cutover machine hydration skipped: native store already initialized (existingMachines=\(existing.count))")
            return CutoverHydrationResult(
                machines: existing,
                activeMachineID: active,
                skippedIncompleteCount: 0,
                source: "already_initialized",
                didPersist: false
            )
        case .interactionNotAllowed:
            GoatCoreLog.warning("Cutover machine hydration deferred: native Keychain interaction not allowed")
            return CutoverHydrationResult(
                machines: [],
                activeMachineID: nil,
                skippedIncompleteCount: 0,
                source: "keychain_locked",
                didPersist: false
            )
        case .osError(let status):
            GoatCoreLog.warning("Cutover machine hydration skipped: native Keychain lookup failed (OSStatus=\(status))")
            return CutoverHydrationResult(
                machines: [],
                activeMachineID: nil,
                skippedIncompleteCount: 0,
                source: "keychain_error",
                didPersist: false
            )
        case .notFound:
            break
        }

        let readCache = MigratedReadCache(store: store)
        let extracted = extractCandidates(readCache: readCache, localCatalogMetadataProvider: localCatalogMetadataProvider)
        if extracted.candidates.isEmpty && extracted.preSkipped == 0 {
            GoatCoreLog.info("Cutover machine hydration: no migrated RN machines found (source=\(extracted.source))")
            return CutoverHydrationResult(
                machines: [],
                activeMachineID: nil,
                skippedIncompleteCount: 0,
                source: extracted.source,
                didPersist: false
            )
        }

        var hydrated: [PersistedPairedMachineRecord] = []
        var skippedIncomplete = extracted.preSkipped
        var seenEnvIDs: Set<String> = []
        var seenNodeIDs: Set<String> = []

        for candidate in extracted.candidates {
            guard let record = validateAndBuildRecord(candidate, readCache: readCache) else {
                skippedIncomplete += 1
                continue
            }
            guard seenEnvIDs.insert(record.environmentID).inserted,
                  seenNodeIDs.insert(record.nodeID).inserted else {
                continue
            }
            hydrated.append(record)
        }

        let resolvedActiveID: String? = {
            if let hubEnv = extracted.hubEnvironmentID,
               hydrated.contains(where: { $0.environmentID == hubEnv }) {
                return hubEnv
            }
            return hydrated.first?.environmentID
        }()

        guard !hydrated.isEmpty else {
            GoatCoreLog.warning(
                "Cutover machine hydration completed: source=\(extracted.source) hydrated=0 skippedIncomplete=\(skippedIncomplete) activeRestored=false"
            )
            return CutoverHydrationResult(
                machines: [],
                activeMachineID: nil,
                skippedIncompleteCount: skippedIncomplete,
                source: extracted.source,
                didPersist: false
            )
        }

        let didPersist = store.savePairedMachinesIfAbsent(hydrated)
        if didPersist, let activeID = resolvedActiveID {
            _ = store.saveActiveMachineIDIfAbsent(activeID)
        } else if !didPersist {
            // Distinguish concurrent writer (already_initialized) from Keychain write failure (fail-closed).
            switch store.persistedMachinesKeyLookup() {
            case .found(let data):
                guard let existing = decodeSavedMachines(data) else { return undecodableResult(skippedIncompleteCount: skippedIncomplete) }
                let savedActive = store.loadActiveMachineID()
                let active = savedActive.flatMap { id in existing.contains(where: { $0.environmentID == id }) ? id : nil }
                    ?? existing.first?.environmentID
                GoatCoreLog.info("Cutover machine hydration skipped: native store populated concurrently (existingMachines=\(existing.count))")
                return CutoverHydrationResult(
                    machines: existing,
                    activeMachineID: active,
                    skippedIncompleteCount: skippedIncomplete,
                    source: "already_initialized",
                    didPersist: false
                )
            case .interactionNotAllowed:
                GoatCoreLog.warning("Cutover machine hydration failed closed: Keychain locked during persist")
                return CutoverHydrationResult(
                    machines: [],
                    activeMachineID: nil,
                    skippedIncompleteCount: skippedIncomplete,
                    source: "keychain_locked",
                    didPersist: false
                )
            case .osError, .notFound:
                GoatCoreLog.warning("Cutover machine hydration failed closed: Keychain write failed")
                return CutoverHydrationResult(
                    machines: [],
                    activeMachineID: nil,
                    skippedIncompleteCount: skippedIncomplete,
                    source: "keychain_error",
                    didPersist: false
                )
            }
        }

        GoatCoreLog.info(
            "Cutover machine hydration completed: source=\(extracted.source) hydrated=\(hydrated.count) skippedIncomplete=\(skippedIncomplete) activeRestored=\(resolvedActiveID != nil)"
        )
        return CutoverHydrationResult(
            machines: hydrated,
            activeMachineID: resolvedActiveID,
            skippedIncompleteCount: skippedIncomplete,
            source: extracted.source,
            didPersist: true
        )
    }

    private static func decodeSavedMachines(_ data: Data) -> [PersistedPairedMachineRecord]? {
        try? JSONDecoder().decode([PersistedPairedMachineRecord].self, from: data)
    }

    /// Not an empty list: a computer that looks new may be a saved one, and its queued messages must stay.
    private static func undecodableResult(skippedIncompleteCount: Int) -> CutoverHydrationResult {
        GoatCoreLog.warning("Cutover machine hydration deferred: the saved computer list could not be decoded")
        return CutoverHydrationResult(
            machines: [],
            activeMachineID: nil,
            skippedIncompleteCount: skippedIncompleteCount,
            source: CutoverHydrationResult.undecodableSource,
            didPersist: false
        )
    }

    // MARK: - Candidate Discovery

    private struct ExtractedCandidates {
        let source: String
        let hubEnvironmentID: String?
        let candidates: [PenCandidate]
        let preSkipped: Int
    }

    private static func extractCandidates(
        readCache: MigratedReadCache,
        localCatalogMetadataProvider: (any LocalCatalogMetadataProvider)?
    ) -> ExtractedCandidates {
        // 1. Authoritative local catalog metadata envelope (`goat.catalog.metadata.v2`).
        // Fail closed on read/schema error so corrupt local catalog never falls back to stale legacy blobs.
        if let provider = localCatalogMetadataProvider {
            let envelopeRaw: String?
            do {
                envelopeRaw = try provider.readCatalogMetadataEnvelopeJSON()
            } catch {
                GoatCoreLog.warning("Cutover machine hydration aborted: local catalog metadata read failed")
                return ExtractedCandidates(source: "catalog_v2_error", hubEnvironmentID: nil, candidates: [], preSkipped: 0)
            }
            if let envelopeRaw {
                guard case .success = CatalogSchemaValidator.validateV2Envelope(json: envelopeRaw),
                      let envObj = parseJSONObject(envelopeRaw),
                      let docRaw = envObj["metadataDocumentRaw"] as? String,
                      let docObj = parseJSONObject(docRaw) else {
                    GoatCoreLog.warning("Cutover machine hydration aborted: local catalog metadata envelope invalid")
                    return ExtractedCandidates(source: "catalog_v2_invalid", hubEnvironmentID: nil, candidates: [], preSkipped: 0)
                }
                let parsed = parseCatalogV1Document(docObj, readCache: readCache)
                return ExtractedCandidates(
                    source: "catalog_v2",
                    hubEnvironmentID: parsed.hubEnvironmentID,
                    candidates: parsed.candidates,
                    preSkipped: parsed.preSkipped
                )
            }
        }

        // 2. Fallback to migrated monolithic `goat.connection-catalog.v1` when v2 envelope is absent.
        if let catalogRaw = readCache.readMigratedString(forKey: LegacyExpoSecureStoreKeys.legacyConnectionCatalogV1),
           case .success = CatalogSchemaValidator.validateV1CatalogDocument(json: catalogRaw),
           let docObj = parseJSONObject(catalogRaw) {
            let parsed = parseCatalogV1Document(docObj, readCache: readCache)
            if !parsed.candidates.isEmpty || parsed.preSkipped > 0 {
                return ExtractedCandidates(
                    source: "catalog_v1",
                    hubEnvironmentID: parsed.hubEnvironmentID,
                    candidates: parsed.candidates,
                    preSkipped: parsed.preSkipped
                )
            }
            // Match RN `catalog-store.ts:531-533`: when local v2 catalog is absent and v1 has no Pen
            // targets, restore from migrated `goat.pen.machines` while preserving any hub hint.
            let fromIndex = parsePenMachinesIndex(readCache: readCache)
            return ExtractedCandidates(
                source: fromIndex.candidates.isEmpty && fromIndex.preSkipped == 0 ? "catalog_v1" : "pen_machines_index",
                hubEnvironmentID: parsed.hubEnvironmentID,
                candidates: fromIndex.candidates,
                preSkipped: fromIndex.preSkipped
            )
        }

        // 3. Fallback to migrated `goat.pen.machines` index (e.g. Keychain survived reinstall without SQLite).
        let fromIndex = parsePenMachinesIndex(readCache: readCache)
        return ExtractedCandidates(
            source: fromIndex.candidates.isEmpty && fromIndex.preSkipped == 0 ? "none" : "pen_machines_index",
            hubEnvironmentID: nil,
            candidates: fromIndex.candidates,
            preSkipped: fromIndex.preSkipped
        )
    }

    private static func parseCatalogV1Document(
        _ docObj: [String: Any],
        readCache: MigratedReadCache
    ) -> (hubEnvironmentID: String?, candidates: [PenCandidate], preSkipped: Int) {
        let hubEnv = ((docObj["hub"] as? [String: Any])?["environmentId"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
        let hubID = (hubEnv?.isEmpty == false) ? hubEnv : nil

        let rawTargets = docObj["targets"] as? [[String: Any]] ?? []
        let indexedNodeIDs: Set<String>? = {
            guard let rawIndex = readCache.readMigratedString(forKey: LegacyExpoSecureStoreKeys.penMachinesIndex) else {
                return nil
            }
            guard let data = rawIndex.data(using: .utf8),
                  let ids = try? JSONDecoder().decode([String].self, from: data) else {
                // Damaged `goat.pen.machines` index -> empty set forces every target to fail closed.
                return []
            }
            return Set(ids)
        }()
        var candidates: [PenCandidate] = []
        var preSkipped = 0

        for target in rawTargets where (target["_tag"] as? String) == "Goat2PenConnectionTarget" {
            guard let envID = nonBlank(target["environmentId"]),
                  let label = nonBlank(target["label"]),
                  let nodeID = nonBlank(target["nodeId"]),
                  let noisePub = nonBlank(target["noisePub"]),
                  let relays = CatalogSchemaValidator.exactStringArray(target["relays"]),
                  let phoneKeyRef = nonBlank(target["phoneKeyRef"]) else {
                preSkipped += 1
                continue
            }
            if let indexedNodeIDs, !indexedNodeIDs.contains(nodeID) {
                preSkipped += 1
                continue
            }
            let targetDirect = target["direct"].flatMap(CatalogSchemaValidator.exactStringArray) ?? []

            // Require & cross-check migrated `goat.pen.machine.<nodeId>` so a removed or half-migrated
            // target in local SQLite never produces a half-paired native machine.
            guard let rawMachine = readCache.readMigratedString(forKey: LegacyExpoSecureStoreKeys.penMachineKey(nodeID: nodeID)),
                  let machineObj = parseJSONObject(rawMachine),
                  nonBlank(machineObj["nodeId"]) == nodeID,
                  nonBlank(machineObj["noisePub"]) == noisePub else {
                preSkipped += 1
                continue
            }
            if let refusedAt = machineObj["refusedAt"], !(refusedAt is NSNull) {
                preSkipped += 1
                continue
            }
            if let machineEnvID = nonBlank(machineObj["environmentId"]), machineEnvID != envID {
                preSkipped += 1
                continue
            }
            guard let machineKeyRef = nonBlank(machineObj["phoneKeyRef"]), machineKeyRef == phoneKeyRef else {
                preSkipped += 1
                continue
            }
            let manualDirect = machineObj["manualDirect"].flatMap(CatalogSchemaValidator.exactStringArray) ?? []
            let machineDirect = machineObj["direct"].flatMap(CatalogSchemaValidator.exactStringArray) ?? targetDirect
            let mergedDirect = mergeDirectRoutes(primary: manualDirect, secondary: mergeDirectRoutes(primary: targetDirect, secondary: machineDirect))
            var mergedRelays = relays
            if mergedRelays.isEmpty,
               let machineRelays = machineObj["relays"].flatMap(CatalogSchemaValidator.exactStringArray) {
                mergedRelays = machineRelays
            }

            candidates.append(PenCandidate(
                environmentID: envID,
                nodeID: nodeID,
                displayName: label,
                remoteNoisePubB64: noisePub,
                relays: cleanRoutes(mergedRelays),
                direct: cleanRoutes(mergedDirect),
                phoneKeyRef: phoneKeyRef
            ))
        }

        return (hubID, candidates, preSkipped)
    }

    private static func parsePenMachinesIndex(readCache: MigratedReadCache) -> (candidates: [PenCandidate], preSkipped: Int) {
        guard let rawIndex = readCache.readMigratedString(forKey: LegacyExpoSecureStoreKeys.penMachinesIndex),
              let data = rawIndex.data(using: .utf8),
              let nodeIDs = try? JSONDecoder().decode([String].self, from: data) else {
            return ([], 0)
        }
        var candidates: [PenCandidate] = []
        var preSkipped = 0
        for nodeID in nodeIDs {
            guard LegacyExpoSecureStoreKeys.isValidPenNodeID(nodeID),
                  let rawMachine = readCache.readMigratedString(forKey: LegacyExpoSecureStoreKeys.penMachineKey(nodeID: nodeID)),
                  let obj = parseJSONObject(rawMachine),
                  nonBlank(obj["nodeId"]) == nodeID else {
                preSkipped += 1
                continue
            }
            if let refusedAt = obj["refusedAt"], !(refusedAt is NSNull) {
                preSkipped += 1
                continue
            }
            guard let envID = nonBlank(obj["environmentId"]),
                  let label = nonBlank(obj["label"]),
                  let noisePub = nonBlank(obj["noisePub"]),
                  let relays = obj["relays"].flatMap(CatalogSchemaValidator.exactStringArray),
                  let phoneKeyRef = nonBlank(obj["phoneKeyRef"]) else {
                preSkipped += 1
                continue
            }
            let manualDirect = obj["manualDirect"].flatMap(CatalogSchemaValidator.exactStringArray) ?? []
            let direct = obj["direct"].flatMap(CatalogSchemaValidator.exactStringArray) ?? []
            candidates.append(PenCandidate(
                environmentID: envID,
                nodeID: nodeID,
                displayName: label,
                remoteNoisePubB64: noisePub,
                relays: cleanRoutes(relays),
                direct: cleanRoutes(mergeDirectRoutes(primary: manualDirect, secondary: direct)),
                phoneKeyRef: phoneKeyRef
            ))
        }
        return (candidates, preSkipped)
    }

    // MARK: - Fail-Closed Per-Machine Validation

    private static func validateAndBuildRecord(
        _ candidate: PenCandidate,
        readCache: MigratedReadCache
    ) -> PersistedPairedMachineRecord? {
        guard LegacyExpoSecureStoreKeys.isValidPenNodeID(candidate.nodeID),
              !candidate.environmentID.isEmpty,
              !candidate.displayName.isEmpty,
              !candidate.remoteNoisePubB64.isEmpty,
              candidate.remoteNoisePubB64.rangeOfCharacter(from: .whitespacesAndNewlines) == nil,
              isValidPhoneKeyRef(candidate.phoneKeyRef),
              !(candidate.relays.isEmpty && candidate.direct.isEmpty) else {
            return nil
        }

        // Verify the private Noise key named by `phoneKeyRef` exists in migrated native Keychain.
        guard let privateKey = readCache.loadPhoneNoiseKeyB64(forKeyRef: candidate.phoneKeyRef),
              !privateKey.isEmpty else {
            return nil
        }

        // Verify pairing record consistency for QR-paired machines (`goat.pen.key.<publicKey>`).
        if candidate.phoneKeyRef.hasPrefix(LegacyExpoSecureStoreKeys.penKeyPrefix) {
            guard isPairingRecordValidForCompletedMachine(
                nodeID: candidate.nodeID,
                expectedPhoneKeyRef: candidate.phoneKeyRef,
                readCache: readCache
            ) else {
                return nil
            }
        } else if let rawPairing = readCache.readMigratedString(forKey: LegacyExpoSecureStoreKeys.penPairingKey(nodeID: candidate.nodeID)) {
            // Cloud-approved machine with a retained earlier pairing record: ensure it is well-formed.
            guard isPairingRecordWellFormed(rawJSON: rawPairing) else { return nil }
        }

        let hostAddress = candidate.direct.first ?? candidate.relays.first ?? candidate.nodeID
        let routeKind = inferRouteKind(direct: candidate.direct)

        return PersistedPairedMachineRecord(
            environmentID: candidate.environmentID,
            nodeID: candidate.nodeID,
            displayName: candidate.displayName,
            remoteNoisePubB64: candidate.remoteNoisePubB64,
            relays: candidate.relays,
            direct: candidate.direct,
            hostAddress: hostAddress,
            routeKindRaw: routeKind.rawValue,
            phoneKeyRef: candidate.phoneKeyRef
        )
    }

    private static func isPairingRecordValidForCompletedMachine(
        nodeID: String,
        expectedPhoneKeyRef: String,
        readCache: MigratedReadCache
    ) -> Bool {
        guard let raw = readCache.readMigratedString(forKey: LegacyExpoSecureStoreKeys.penPairingKey(nodeID: nodeID)),
              let obj = parseJSONObject(raw),
              isPairingRecordWellFormed(obj: obj) else {
            return false
        }
        // Fail closed on `pending`-only (half-paired) records: require `current` or `previous` slot
        // matching `expectedPhoneKeyRef`.
        for slotName in ["current", "previous"] {
            if let slot = obj[slotName] as? [String: Any],
               let keyObj = slot["key"] as? [String: Any],
               let privateKeyRef = keyObj["privateKeyRef"] as? String,
               privateKeyRef == expectedPhoneKeyRef {
                return true
            }
        }
        return false
    }

    private static func isPairingRecordWellFormed(rawJSON: String) -> Bool {
        guard let obj = parseJSONObject(rawJSON) else { return false }
        return isPairingRecordWellFormed(obj: obj)
    }

    private static func isPairingRecordWellFormed(obj: [String: Any]) -> Bool {
        var foundSlot = false
        for slotName in ["pending", "current", "previous"] {
            guard let slot = obj[slotName] as? [String: Any],
                  let keyObj = slot["key"] as? [String: Any] else { continue }
            guard let publicKey = keyObj["publicKey"] as? String,
                  !publicKey.isEmpty,
                  let privateKeyRef = keyObj["privateKeyRef"] as? String,
                  privateKeyRef == LegacyExpoSecureStoreKeys.penNoisePrivateKey(publicKey: publicKey),
                  keyObj["privateKey"] == nil else {
                return false
            }
            foundSlot = true
        }
        return foundSlot
    }

    // MARK: - Helpers

    private static func isValidPhoneKeyRef(_ ref: String) -> Bool {
        if ref == LegacyExpoSecureStoreKeys.cloudNoiseKeyV1 { return true }
        return ref.hasPrefix(LegacyExpoSecureStoreKeys.penKeyPrefix)
            && ref.count > LegacyExpoSecureStoreKeys.penKeyPrefix.count
    }

    private static func parseJSONObject(_ raw: String) -> [String: Any]? {
        guard let data = raw.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return nil
        }
        return obj
    }

    private static func nonBlank(_ value: Any?) -> String? {
        guard let str = value as? String else { return nil }
        let trimmed = str.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    private static func cleanRoutes(_ routes: [String]) -> [String] {
        var seen: Set<String> = []
        var out: [String] = []
        for route in routes {
            let trimmed = route.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty, seen.insert(trimmed).inserted else { continue }
            out.append(trimmed)
        }
        return out
    }

    private static func mergeDirectRoutes(primary: [String], secondary: [String]) -> [String] {
        cleanRoutes(primary + secondary)
    }

    private static func inferRouteKind(direct: [String]) -> ConnectionRouteKind {
        guard !direct.isEmpty else { return .penRelay }
        if direct.contains(where: isTailnetAddress) {
            return .tailscaleDirect
        }
        return .directLAN
    }

    private static func isTailnetAddress(_ address: String) -> Bool {
        let lower = address.lowercased()
        if lower.hasPrefix("[fd7a:115c:a1e0:") || lower.contains(".ts.net") {
            return true
        }
        if lower.hasPrefix("100.") {
            let parts = lower.split(separator: ".")
            if parts.count >= 2, let second = Int(parts[1]), (64...127).contains(second) {
                return true
            }
        }
        return false
    }
}
