import Foundation

/// Outcome report produced by `LegacyExpoSecureStoreMigrator` during M5 cutover or manual retry.
public struct KeychainCutoverReport: Sendable, Equatable {
    public let migratedKeys: [String]
    public let preservedExistingNativeKeys: [String]
    public let postponedKeys: [String]
    public let skippedNotPresentCount: Int
    public let protectedDataReady: Bool

    public init(
        migratedKeys: [String],
        preservedExistingNativeKeys: [String] = [],
        postponedKeys: [String],
        skippedNotPresentCount: Int,
        protectedDataReady: Bool
    ) {
        self.migratedKeys = migratedKeys
        self.preservedExistingNativeKeys = preservedExistingNativeKeys
        self.postponedKeys = postponedKeys
        self.skippedNotPresentCount = skippedNotPresentCount
        self.protectedDataReady = protectedDataReady
    }

    public var isCleanInstall: Bool {
        protectedDataReady && migratedKeys.isEmpty && preservedExistingNativeKeys.isEmpty && postponedKeys.isEmpty
    }

    public var summaryText: String {
        if !protectedDataReady {
            return "Waiting for iPhone unlock before reading Keychain items."
        }
        if !postponedKeys.isEmpty {
            return "Postponed \(postponedKeys.count) Keychain item(s) until device unlock."
        }
        if migratedKeys.isEmpty && preservedExistingNativeKeys.isEmpty {
            return "No legacy Expo Keychain items found (clean native state)."
        }
        if migratedKeys.isEmpty {
            return "Verified \(preservedExistingNativeKeys.count) existing native Keychain item(s)."
        }
        return "Migrated \(migratedKeys.count) Keychain item(s) to native storage."
    }
}

/// Presentation state for the Keychain Cutover Migration banner.
public enum KeychainCutoverMigrationState: Sendable, Equatable {
    case idle
    case waitingForDeviceUnlock
    case migrating
    case completed(KeychainCutoverReport)
    case postponed(KeychainCutoverReport)
    case failed(String)

    public var needsAttentionBanner: Bool {
        switch self {
        case .waitingForDeviceUnlock, .postponed, .failed:
            return true
        case .completed(let report):
            return !report.migratedKeys.isEmpty
        case .idle, .migrating:
            return false
        }
    }

    public var statusLabel: String {
        switch self {
        case .idle:
            return "Not checked"
        case .waitingForDeviceUnlock:
            return "Locked"
        case .migrating:
            return "Migrating"
        case .completed(let report):
            if report.isCleanInstall { return "Clean" }
            if !report.migratedKeys.isEmpty { return "Migrated (\(report.migratedKeys.count))" }
            return "Verified (\(report.preservedExistingNativeKeys.count))"
        case .postponed(let report):
            return "Postponed (\(report.postponedKeys.count))"
        case .failed:
            return "Action required"
        }
    }
}

/// Serializes cutover migrations and enforces strict dependency-first Keychain migration:
/// 1. Validates Pen node IDs (`^[a-z2-7]{25}[aeimquy4]$`).
/// 2. Discovers and migrates leaf dependencies first (`goat.pen.key.<publicKey>`, sharded credentials & DPoP tokens).
/// 3. Migrates and verifies parent records (`goat.pen.machine.<nodeId>`, `goat.pen.pairing.<nodeId>`), failing if any indexed record or key reference is missing.
/// 4. Publishes indexes (`goat.pen.machines`, `goat.pen.pairings`) LAST.
/// 5. Preserves existing authoritative native Keychain values across retries and verifies live unlock before and after scanning.
public actor LegacyExpoSecureStoreMigrator {
    public struct MigrationKeySpec: Sendable, Equatable {
        public let key: String
        public let namespace: LegacySecureStoreNamespace
        public let required: Bool

        public init(key: String, namespace: LegacySecureStoreNamespace, required: Bool = false) {
            self.key = key
            self.namespace = namespace
            self.required = required
        }
    }

    /// Static non-index inventory migrated after Pen dependency graph & sharded secrets.
    public static let defaultStaticInventory: [MigrationKeySpec] = [
        MigrationKeySpec(key: LegacyExpoSecureStoreKeys.legacyConnectionCatalogV1, namespace: .migratingStorage),
        MigrationKeySpec(key: LegacyExpoSecureStoreKeys.phoneIdentityV1, namespace: .nativeSecretStore),
        MigrationKeySpec(key: LegacyExpoSecureStoreKeys.homeTokenV1, namespace: .nativeSecretStore),
        MigrationKeySpec(key: LegacyExpoSecureStoreKeys.cloudMetaV1, namespace: .migratingStorage),
        MigrationKeySpec(key: LegacyExpoSecureStoreKeys.cloudEntitlementV1, namespace: .migratingStorage),
        MigrationKeySpec(key: LegacyExpoSecureStoreKeys.penPushRegistrations, namespace: .migratingStorage),
        MigrationKeySpec(key: LegacyExpoSecureStoreKeys.agentAwarenessRegistration, namespace: .migratingStorage),
        MigrationKeySpec(key: LegacyExpoSecureStoreKeys.displayCacheKeyV1, namespace: .nativeSecretStore),
        MigrationKeySpec(key: LegacyExpoSecureStoreKeys.voiceEnvironmentGrantV1, namespace: .nativeSecretStore),
    ]

    public nonisolated let reader: LegacyExpoSecureStoreReader
    public nonisolated let protectedDataGate: ProtectedDataGate
    public nonisolated let staticInventory: [MigrationKeySpec]
    private let shardedSecretKeysProvider: (@Sendable () -> [String])?
    private var lastCompletedReport: KeychainCutoverReport?

    public init(
        reader: LegacyExpoSecureStoreReader,
        protectedDataGate: ProtectedDataGate,
        staticInventory: [MigrationKeySpec] = LegacyExpoSecureStoreMigrator.defaultStaticInventory,
        shardedSecretKeysProvider: (@Sendable () -> [String])? = nil
    ) {
        self.reader = reader
        self.protectedDataGate = protectedDataGate
        self.staticInventory = staticInventory
        self.shardedSecretKeysProvider = shardedSecretKeysProvider
    }

    /// Live uncached protected-data readiness check.
    public nonisolated var isProtectedDataAvailableNow: Bool {
        protectedDataGate.isCurrentlyUnlockedNow
    }

    public func runMigration(waitForUnlock: Bool = false) async -> KeychainCutoverMigrationState {
        if !protectedDataGate.isCurrentlyUnlockedNow {
            if !waitForUnlock {
                return .waitingForDeviceUnlock
            }
            do {
                try await protectedDataGate.waitUntilAvailable()
            } catch is CancellationError {
                return .waitingForDeviceUnlock
            } catch {
                return .failed(error.localizedDescription)
            }
            guard protectedDataGate.isCurrentlyUnlockedNow else {
                return .waitingForDeviceUnlock
            }
        }

        let planResult = buildDependencyOrderedPlan()
        let orderedSpecs: [MigrationKeySpec]
        switch planResult {
        case .success(let specs):
            orderedSpecs = specs
        case .postponed(let key):
            return .postponed(
                KeychainCutoverReport(
                    migratedKeys: [],
                    preservedExistingNativeKeys: [],
                    postponedKeys: [key],
                    skippedNotPresentCount: 0,
                    protectedDataReady: false
                )
            )
        case .failure(let message):
            return .failed(message)
        }

        var migrated: [String] = []
        var preserved: [String] = []
        var postponed: [String] = []
        var skipped = 0

        for spec in orderedSpecs {
            guard protectedDataGate.isCurrentlyUnlockedNow else {
                postponed.append(spec.key)
                return .postponed(
                    KeychainCutoverReport(
                        migratedKeys: migrated,
                        preservedExistingNativeKeys: preserved,
                        postponedKeys: postponed,
                        skippedNotPresentCount: skipped,
                        protectedDataReady: false
                    )
                )
            }
            do {
                let outcome = try reader.migrateKeyToNativeStorage(
                    forKey: spec.key,
                    namespace: spec.namespace,
                    authMode: .noAuth,
                    overwriteExistingNative: false
                )
                switch outcome {
                case .migrated:
                    migrated.append(spec.key)
                case .alreadyPresentInNative:
                    preserved.append(spec.key)
                case .notPresent:
                    if spec.required {
                        return .failed("Incomplete Keychain migration: required item \(spec.key) is missing.")
                    }
                    skipped += 1
                case .postponedInteractionNotAllowed:
                    postponed.append(spec.key)
                    // Stop before publishing downstream indexes when any dependency is postponed.
                    return .postponed(
                        KeychainCutoverReport(
                            migratedKeys: migrated,
                            preservedExistingNativeKeys: preserved,
                            postponedKeys: postponed,
                            skippedNotPresentCount: skipped,
                            protectedDataReady: false
                        )
                    )
                }
            } catch {
                return .failed("Migration failed for \(spec.key): \(error.localizedDescription)")
            }
        }

        // Re-verify live unlock before reporting completion so a relock mid-scan never reports clean install.
        guard protectedDataGate.isCurrentlyUnlockedNow else {
            return .waitingForDeviceUnlock
        }

        let report = KeychainCutoverReport(
            migratedKeys: migrated,
            preservedExistingNativeKeys: preserved,
            postponedKeys: postponed,
            skippedNotPresentCount: skipped,
            protectedDataReady: true
        )
        lastCompletedReport = report
        return .completed(report)
    }

    // MARK: - Dependency-Ordered Plan Construction

    private enum PlanBuildResult {
        case success([MigrationKeySpec])
        case postponed(String)
        case failure(String)
    }

    private func buildDependencyOrderedPlan() -> PlanBuildResult {
        var leafKeySpecs: [MigrationKeySpec] = []
        var parentRecordSpecs: [MigrationKeySpec] = []
        var indexSpecs: [MigrationKeySpec] = []
        var seenKeys: Set<String> = []

        func appendUnique(_ spec: MigrationKeySpec, into array: inout [MigrationKeySpec]) {
            guard seenKeys.insert(spec.key).inserted else { return }
            array.append(spec)
        }

        // 1. Inspect Pen machines index -> validate IDs -> inspect machine records & referenced Noise keys.
        switch inspectPenIndex(
            indexKey: LegacyExpoSecureStoreKeys.penMachinesIndex,
            recordKeyBuilder: LegacyExpoSecureStoreKeys.penMachineKey(nodeID:),
            label: "Pen machine",
            extractKeyRefs: extractMachineNoiseKeyRefs(from:)
        ) {
        case .postponed(let key):
            return .postponed(key)
        case .failure(let message):
            return .failure(message)
        case .found(let refs, let records):
            for keyRef in refs {
                appendUnique(MigrationKeySpec(key: keyRef, namespace: .nativeSecretStore, required: true), into: &leafKeySpecs)
            }
            for recKey in records {
                appendUnique(MigrationKeySpec(key: recKey, namespace: .migratingStorage, required: true), into: &parentRecordSpecs)
            }
            appendUnique(MigrationKeySpec(key: LegacyExpoSecureStoreKeys.penMachinesIndex, namespace: .migratingStorage, required: true), into: &indexSpecs)
        case .absent:
            break
        }

        // 2. Inspect Pen pairings index -> validate IDs -> inspect pairing records & slot Noise private key refs.
        switch inspectPenIndex(
            indexKey: LegacyExpoSecureStoreKeys.penPairingsIndex,
            recordKeyBuilder: LegacyExpoSecureStoreKeys.penPairingKey(nodeID:),
            label: "Pen pairing",
            extractKeyRefs: extractPairingNoiseKeyRefs(from:)
        ) {
        case .postponed(let key):
            return .postponed(key)
        case .failure(let message):
            return .failure(message)
        case .found(let refs, let records):
            for keyRef in refs {
                appendUnique(MigrationKeySpec(key: keyRef, namespace: .nativeSecretStore, required: true), into: &leafKeySpecs)
            }
            for recKey in records {
                appendUnique(MigrationKeySpec(key: recKey, namespace: .migratingStorage, required: true), into: &parentRecordSpecs)
            }
            appendUnique(MigrationKeySpec(key: LegacyExpoSecureStoreKeys.penPairingsIndex, namespace: .migratingStorage, required: true), into: &indexSpecs)
        case .absent:
            break
        }

        // 3. Discover sharded connection credentials & DPoP tokens from provider and/or legacy catalog.
        switch discoverShardedSecretKeys() {
        case .postponed(let key):
            return .postponed(key)
        case .failure(let message):
            return .failure(message)
        case .keys(let keys):
            for secretKey in keys {
                appendUnique(MigrationKeySpec(key: secretKey, namespace: .nativeSecretStore, required: true), into: &leafKeySpecs)
            }
        }

        // 4. Static remaining keys, then publish indexes strictly LAST.
        var staticSpecs: [MigrationKeySpec] = []
        for spec in staticInventory {
            appendUnique(spec, into: &staticSpecs)
        }

        return .success(leafKeySpecs + parentRecordSpecs + staticSpecs + indexSpecs)
    }

    private enum IndexInspectionResult {
        case absent
        case found(keyRefs: [String], recordKeys: [String])
        case postponed(String)
        case failure(String)
    }

    private func inspectPenIndex(
        indexKey: String,
        recordKeyBuilder: (String) -> String,
        label: String,
        extractKeyRefs: (Data) throws -> [String]
    ) -> IndexInspectionResult {
        let rawIndex: String?
        do {
            rawIndex = try reader.readStringIfProtectedDataAvailable(forKey: indexKey, namespace: .migratingStorage)
        } catch LegacySecureStoreError.interactionNotAllowed, LegacySecureStoreError.protectedDataUnavailable {
            return .postponed(indexKey)
        } catch {
            return .failure("Could not read \(label) index: \(error.localizedDescription)")
        }

        guard let rawIndex else { return .absent }
        guard let indexData = rawIndex.data(using: .utf8),
              let nodeIDs = try? JSONDecoder().decode([String].self, from: indexData) else {
            return .failure("\(label) index is damaged.")
        }

        var keyRefs: [String] = []
        var recordKeys: [String] = []
        for nodeID in nodeIDs {
            guard LegacyExpoSecureStoreKeys.isValidPenNodeID(nodeID) else {
                return .failure("\(label) index contains invalid Pen node id '\(nodeID)'.")
            }
            let recordKey = recordKeyBuilder(nodeID)
            let rawRecord: String?
            do {
                rawRecord = try reader.readStringIfProtectedDataAvailable(forKey: recordKey, namespace: .migratingStorage)
            } catch LegacySecureStoreError.interactionNotAllowed, LegacySecureStoreError.protectedDataUnavailable {
                return .postponed(recordKey)
            } catch {
                return .failure("Could not read \(label) record \(recordKey): \(error.localizedDescription)")
            }
            guard let rawRecord, let recordData = rawRecord.data(using: .utf8) else {
                return .failure("Missing \(label) record for indexed node \(nodeID).")
            }
            do {
                keyRefs.append(contentsOf: try extractKeyRefs(recordData))
            } catch {
                return .failure("\(label) record \(recordKey) is damaged: \(error.localizedDescription)")
            }
            recordKeys.append(recordKey)
        }
        return .found(keyRefs: keyRefs, recordKeys: recordKeys)
    }

    private func extractMachineNoiseKeyRefs(from data: Data) throws -> [String] {
        guard let obj = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw LegacySecureStoreError.decodingFailed(key: "pen.machine", description: "Expected JSON object")
        }
        var refs: [String] = []
        for field in ["phoneKeyRef", "previousPhoneKeyRef", "privateKeyRef"] {
            if let ref = obj[field] as? String, !ref.isEmpty {
                guard ref.hasPrefix(LegacyExpoSecureStoreKeys.penKeyPrefix) else {
                    throw LegacySecureStoreError.decodingFailed(key: field, description: "Invalid Pen key reference \(ref)")
                }
                refs.append(ref)
            }
        }
        return refs
    }

    private func extractPairingNoiseKeyRefs(from data: Data) throws -> [String] {
        guard let obj = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw LegacySecureStoreError.decodingFailed(key: "pen.pairing", description: "Expected JSON object")
        }
        var refs: [String] = []
        for slotName in ["pending", "current", "previous"] {
            guard let slot = obj[slotName] as? [String: Any],
                  let keyObj = slot["key"] as? [String: Any] else {
                continue
            }
            guard let publicKey = keyObj["publicKey"] as? String,
                  let privateKeyRef = keyObj["privateKeyRef"] as? String,
                  privateKeyRef == LegacyExpoSecureStoreKeys.penNoisePrivateKey(publicKey: publicKey),
                  keyObj["privateKey"] == nil else {
                throw LegacySecureStoreError.decodingFailed(key: slotName, description: "Damaged pairing key slot")
            }
            refs.append(privateKeyRef)
        }
        return refs
    }

    private enum ShardedDiscoveryResult {
        case keys([String])
        case postponed(String)
        case failure(String)
    }

    private func discoverShardedSecretKeys() -> ShardedDiscoveryResult {
        var keys: [String] = []
        if let providerKeys = shardedSecretKeysProvider?() {
            keys.append(contentsOf: providerKeys)
        }

        let catalogRaw: String?
        do {
            catalogRaw = try reader.readStringIfProtectedDataAvailable(
                forKey: LegacyExpoSecureStoreKeys.legacyConnectionCatalogV1,
                namespace: .migratingStorage
            )
        } catch LegacySecureStoreError.interactionNotAllowed, LegacySecureStoreError.protectedDataUnavailable {
            return .postponed(LegacyExpoSecureStoreKeys.legacyConnectionCatalogV1)
        } catch {
            return .failure("Could not inspect legacy connection catalog: \(error.localizedDescription)")
        }

        if let catalogRaw,
           let data = catalogRaw.data(using: .utf8),
           let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
            if let creds = obj["credentials"] as? [[String: Any]] {
                for entry in creds {
                    if let connID = entry["connectionId"] as? String, !connID.isEmpty {
                        keys.append(LegacyExpoSecureStoreKeys.shardedCredentialKey(connectionID: connID))
                    }
                }
            }
            if let credIDs = obj["credentialIds"] as? [String] {
                for connID in credIDs where !connID.isEmpty {
                    keys.append(LegacyExpoSecureStoreKeys.shardedCredentialKey(connectionID: connID))
                }
            }
            if let dpopIDs = obj["remoteDpopEnvironmentIds"] as? [String] {
                for envID in dpopIDs where !envID.isEmpty {
                    keys.append(LegacyExpoSecureStoreKeys.shardedDpopKey(environmentID: envID))
                }
            }
        }
        return .keys(keys)
    }
}
