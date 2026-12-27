import Foundation

/// Versioned completion record persisted once a full Keychain cutover finishes cleanly so
/// subsequent cold launches skip redundant Keychain/SQLite scans (Cat 1 P0).
/// Contains zero secrets, node IDs, or key names.
public struct CutoverCompletionSentinel: Codable, Sendable, Equatable {
    /// v2: ensures already-cutover v1 installs run one post-VULN-7 pass to upgrade both native
    /// and lingering legacy Expo Keychain items in-place to `*ThisDeviceOnly` before re-arming
    /// the zero-scan fast path.
    public static let currentSchemaVersion = 2

    public let schemaVersion: Int
    public let hadLegacyData: Bool
    public let completedAtMs: Int64

    public init(
        schemaVersion: Int = CutoverCompletionSentinel.currentSchemaVersion,
        hadLegacyData: Bool,
        completedAtMs: Int64 = Int64(Date().timeIntervalSince1970 * 1_000)
    ) {
        self.schemaVersion = schemaVersion
        self.hadLegacyData = hadLegacyData
        self.completedAtMs = completedAtMs
    }
}

/// Durable persistence seam for the Keychain cutover completion sentinel.
public protocol CutoverCompletionSentinelStore: AnyObject, Sendable {
    func readCompletion() -> CutoverCompletionSentinel?
    func writeCompletion(_ sentinel: CutoverCompletionSentinel)
    func clearCompletion()
}

/// Production `UserDefaults`-backed sentinel store scoped per bundle identifier so preview, dev,
/// and cutover installs stay strictly isolated.
public final class UserDefaultsCutoverCompletionSentinelStore: CutoverCompletionSentinelStore, @unchecked Sendable {
    public static let keyPrefix = "si.goat.native.keychain-cutover.completed.v1."

    public let storageKey: String
    private let defaults: UserDefaults
    private let lock = NSLock()

    public init(bundleIdentifier: String, defaults: UserDefaults = .standard) {
        let cleanBundle = bundleIdentifier.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        self.storageKey = Self.keyPrefix + (cleanBundle.isEmpty ? "default" : cleanBundle)
        self.defaults = defaults
    }

    public func readCompletion() -> CutoverCompletionSentinel? {
        lock.withLock {
            guard let data = defaults.data(forKey: storageKey),
                  let decoded = try? JSONDecoder().decode(CutoverCompletionSentinel.self, from: data),
                  decoded.schemaVersion == CutoverCompletionSentinel.currentSchemaVersion else {
                return nil
            }
            return decoded
        }
    }

    public func writeCompletion(_ sentinel: CutoverCompletionSentinel) {
        guard sentinel.schemaVersion == CutoverCompletionSentinel.currentSchemaVersion,
              let data = try? JSONEncoder().encode(sentinel) else { return }
        lock.withLock {
            defaults.set(data, forKey: storageKey)
        }
    }

    public func clearCompletion() {
        lock.withLock {
            defaults.removeObject(forKey: storageKey)
        }
    }
}

/// Deterministic in-memory sentinel store for unit tests.
public final class InMemoryCutoverCompletionSentinelStore: CutoverCompletionSentinelStore, @unchecked Sendable {
    private let lock = NSLock()
    private var sentinel: CutoverCompletionSentinel?

    public init(initial: CutoverCompletionSentinel? = nil) {
        self.sentinel = initial
    }

    public func readCompletion() -> CutoverCompletionSentinel? {
        lock.withLock { sentinel }
    }

    public func writeCompletion(_ sentinel: CutoverCompletionSentinel) {
        lock.withLock { self.sentinel = sentinel }
    }

    public func clearCompletion() {
        lock.withLock { self.sentinel = nil }
    }
}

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
            return GoatL10n.sourceText("Waiting for iPhone unlock before reading Keychain items.")
        }
        if !postponedKeys.isEmpty {
            return GoatL10n.sourceText("Postponed \(postponedKeys.count) Keychain item(s) until device unlock.")
        }
        if migratedKeys.isEmpty && preservedExistingNativeKeys.isEmpty {
            return GoatL10n.sourceText("No legacy Expo Keychain items found (clean native state).")
        }
        if migratedKeys.isEmpty {
            return GoatL10n.sourceText("Verified \(preservedExistingNativeKeys.count) existing native Keychain item(s).")
        }
        return GoatL10n.sourceText("Migrated \(migratedKeys.count) Keychain item(s) to native storage.")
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
        case .idle, .migrating, .completed:
            return false
        }
    }

    /// U1-16: RN never blocks launch on a keychain screen. Only a cutover that cannot finish
    /// (device locked, keys postponed, migration failed) replaces the shell; the happy path is silent.
    /// Client calls stay gated by `CutoverGatedGoatCoreClient` in every state.
    public var blocksShell: Bool {
        switch self {
        case .waitingForDeviceUnlock, .postponed, .failed:
            return true
        case .idle, .migrating, .completed:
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
/// 2. Discovers and migrates leaf dependencies first (`goat.pen.key.<publicKey>`, `goat.mobile.cloud.noiseKey.v1`,
///    chunked Cloud v2 metadata parts `goat.mobile.cloud.meta.v1.s<slot>.part<i>`, and authoritative sharded
///    credentials/DPoP tokens from `goat-hot-shell.db` `hot_shell_kv['goat.catalog.metadata.v2']`).
/// 3. Respects authoritative local catalog metadata removals (never merges stale legacy monolith blobs when
///    the v2 metadata envelope exists).
/// 4. Publishes parent records (`goat.pen.machine.*`, `goat.pen.pairing.*`), then headers & indexes LAST.
/// 5. Uses atomic insert-only `addIfAbsent` and checks live unlock before, during, and after scanning.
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

    /// Static non-index inventory (excludes `cloudMetaV1` and `legacyConnectionCatalogV1`, which are
    /// dependency-ordered explicitly in `buildDependencyOrderedPlan`).
    public static let defaultStaticInventory: [MigrationKeySpec] = [
        MigrationKeySpec(key: LegacyExpoSecureStoreKeys.phoneIdentityV1, namespace: .nativeSecretStore),
        MigrationKeySpec(key: LegacyExpoSecureStoreKeys.homeTokenV1, namespace: .nativeSecretStore),
        MigrationKeySpec(key: LegacyExpoSecureStoreKeys.cloudNoiseKeyV1, namespace: .nativeSecretStore),
        MigrationKeySpec(key: LegacyExpoSecureStoreKeys.cloudRoomKeyV1, namespace: .nativeSecretStore),
        MigrationKeySpec(key: LegacyExpoSecureStoreKeys.cloudEntitlementV1, namespace: .nativeSecretStore),
        MigrationKeySpec(key: LegacyExpoSecureStoreKeys.cloudDpopProofKey, namespace: .nativeSecretStore),
        MigrationKeySpec(key: LegacyExpoSecureStoreKeys.cloudRelayAccessTokens, namespace: .nativeSecretStore),
        MigrationKeySpec(key: LegacyExpoSecureStoreKeys.penPushRegistrations, namespace: .migratingStorage),
        MigrationKeySpec(key: LegacyExpoSecureStoreKeys.agentAwarenessRegistration, namespace: .migratingStorage),
        MigrationKeySpec(key: LegacyExpoSecureStoreKeys.displayCacheKeyV1, namespace: .nativeSecretStore),
        MigrationKeySpec(key: LegacyExpoSecureStoreKeys.voiceEnvironmentGrantV1, namespace: .nativeSecretStore),
    ]

    public static let completionSentinelMarker = "cutover.sentinel.v1"

    public nonisolated let reader: LegacyExpoSecureStoreReader
    public nonisolated let protectedDataGate: ProtectedDataGate
    public nonisolated let staticInventory: [MigrationKeySpec]
    private let localCatalogMetadataProvider: any LocalCatalogMetadataProvider
    private let shardedSecretKeysProvider: (@Sendable () -> [String])?
    private let sentinelStore: (any CutoverCompletionSentinelStore)?

    public init(
        reader: LegacyExpoSecureStoreReader,
        protectedDataGate: ProtectedDataGate,
        staticInventory: [MigrationKeySpec] = LegacyExpoSecureStoreMigrator.defaultStaticInventory,
        localCatalogMetadataProvider: any LocalCatalogMetadataProvider = SQLiteHotShellCatalogMetadataProvider(),
        shardedSecretKeysProvider: (@Sendable () -> [String])? = nil,
        sentinelStore: (any CutoverCompletionSentinelStore)? = nil
    ) {
        self.reader = reader
        self.protectedDataGate = protectedDataGate
        self.staticInventory = staticInventory
        self.localCatalogMetadataProvider = localCatalogMetadataProvider
        self.shardedSecretKeysProvider = shardedSecretKeysProvider
        self.sentinelStore = sentinelStore
    }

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

        // Fast path (Cat 1 P0): a prior launch already completed full Keychain cutover cleanly.
        // Skip legacy Keychain + hot-shell SQLite discovery (0 Keychain reads, 0 SQLite opens, 0 writes).
        if let sentinel = sentinelStore?.readCompletion(),
           sentinel.schemaVersion == CutoverCompletionSentinel.currentSchemaVersion {
            GoatCoreLog.info("Keychain cutover fast-path via persisted sentinel (hadLegacyData=\(sentinel.hadLegacyData))")
            return .completed(KeychainCutoverReport(
                migratedKeys: [],
                preservedExistingNativeKeys: sentinel.hadLegacyData ? [Self.completionSentinelMarker] : [],
                postponedKeys: [],
                skippedNotPresentCount: 0,
                protectedDataReady: true
            ))
        }

        let orderedSpecs: [MigrationKeySpec]
        switch buildDependencyOrderedPlan() {
        case .success(let specs):
            orderedSpecs = specs
        case .postponed(let key):
            return .postponed(KeychainCutoverReport(
                migratedKeys: [], preservedExistingNativeKeys: [], postponedKeys: [key],
                skippedNotPresentCount: 0, protectedDataReady: false
            ))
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
                return .postponed(KeychainCutoverReport(
                    migratedKeys: migrated, preservedExistingNativeKeys: preserved, postponedKeys: postponed,
                    skippedNotPresentCount: skipped, protectedDataReady: false
                ))
            }
            do {
                let outcome = try reader.migrateKeyToNativeStorage(
                    forKey: spec.key, namespace: spec.namespace, authMode: .noAuth, overwriteExistingNative: false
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
                    return .postponed(KeychainCutoverReport(
                        migratedKeys: migrated, preservedExistingNativeKeys: preserved, postponedKeys: postponed,
                        skippedNotPresentCount: skipped, protectedDataReady: false
                    ))
                }
            } catch {
                return .failed("Migration failed for \(spec.key): \(error.localizedDescription)")
            }
        }

        guard protectedDataGate.isCurrentlyUnlockedNow else {
            return .waitingForDeviceUnlock
        }

        let report = KeychainCutoverReport(
            migratedKeys: migrated, preservedExistingNativeKeys: preserved, postponedKeys: postponed,
            skippedNotPresentCount: skipped, protectedDataReady: true
        )
        sentinelStore?.writeCompletion(CutoverCompletionSentinel(hadLegacyData: !report.isCleanInstall))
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

        // 1. Pen machines & pairings (Noise leaf keys -> records -> indexes last).
        var discoveredOutboxEnvIDs: [String] = []
        var penMachineCount = 0, penPairingCount = 0, penKeyRefCount = 0, shardedSecretCount = 0
        var catalogSource = "none"
        switch inspectPenIndex(
            indexKey: LegacyExpoSecureStoreKeys.penMachinesIndex,
            recordKeyBuilder: LegacyExpoSecureStoreKeys.penMachineKey(nodeID:),
            label: "Pen machine",
            extractKeyRefs: extractMachineNoiseKeyRefs(from:)
        ) {
        case .postponed(let key): return .postponed(key)
        case .failure(let message): return .failure(message)
        case .found(let refs, let records, let envIDs):
            penMachineCount = records.count; penKeyRefCount += refs.count
            discoveredOutboxEnvIDs.append(contentsOf: envIDs)
            for keyRef in refs {
                appendUnique(MigrationKeySpec(key: keyRef, namespace: .nativeSecretStore, required: true), into: &leafKeySpecs)
            }
            for recKey in records {
                appendUnique(MigrationKeySpec(key: recKey, namespace: .migratingStorage, required: true), into: &parentRecordSpecs)
            }
            appendUnique(MigrationKeySpec(key: LegacyExpoSecureStoreKeys.penMachinesIndex, namespace: .migratingStorage, required: true), into: &indexSpecs)
        case .absent: break
        }

        switch inspectPenIndex(
            indexKey: LegacyExpoSecureStoreKeys.penPairingsIndex,
            recordKeyBuilder: LegacyExpoSecureStoreKeys.penPairingKey(nodeID:),
            label: "Pen pairing",
            extractKeyRefs: extractPairingNoiseKeyRefs(from:)
        ) {
        case .postponed(let key): return .postponed(key)
        case .failure(let message): return .failure(message)
        case .found(let refs, let records, _):
            penPairingCount = records.count; penKeyRefCount += refs.count
            for keyRef in refs {
                appendUnique(MigrationKeySpec(key: keyRef, namespace: .nativeSecretStore, required: true), into: &leafKeySpecs)
            }
            for recKey in records {
                appendUnique(MigrationKeySpec(key: recKey, namespace: .migratingStorage, required: true), into: &parentRecordSpecs)
            }
            appendUnique(MigrationKeySpec(key: LegacyExpoSecureStoreKeys.penPairingsIndex, namespace: .migratingStorage, required: true), into: &indexSpecs)
        case .absent: break
        }

        // 2. Cloud v2 chunked account metadata (parts first -> header last!).
        switch inspectCloudAccountMeta() {
        case .postponed(let key): return .postponed(key)
        case .failure(let message): return .failure(message)
        case .found(let partKeys):
            for partKey in partKeys {
                appendUnique(MigrationKeySpec(key: partKey, namespace: .nativeSecretStore, required: true), into: &leafKeySpecs)
            }
            appendUnique(MigrationKeySpec(key: LegacyExpoSecureStoreKeys.cloudMetaV1, namespace: .nativeSecretStore, required: true), into: &indexSpecs)
        case .absent: break
        }

        // 3. Authoritative sharded secrets (hot-shell SQLite envelope supersedes legacy monolith & v0!).
        switch discoverShardedSecretKeys() {
        case .postponed(let key): return .postponed(key)
        case .failure(let message): return .failure(message)
        case .authoritativeEnvelope(let keys, let envIDs):
            catalogSource = "catalog_v2"; shardedSecretCount = keys.count
            discoveredOutboxEnvIDs.append(contentsOf: envIDs)
            for secretKey in keys {
                appendUnique(MigrationKeySpec(key: secretKey, namespace: .nativeSecretStore, required: true), into: &leafKeySpecs)
            }
        case .legacyMonolithFallback(let keys, let includeMonolith, let includeLegacyV0, let envIDs):
            catalogSource = includeMonolith ? "catalog_v1" : (includeLegacyV0 ? "connections_v0" : "none"); shardedSecretCount = keys.count
            discoveredOutboxEnvIDs.append(contentsOf: envIDs)
            for secretKey in keys {
                appendUnique(MigrationKeySpec(key: secretKey, namespace: .nativeSecretStore, required: true), into: &leafKeySpecs)
            }
            if includeMonolith {
                appendUnique(MigrationKeySpec(key: LegacyExpoSecureStoreKeys.legacyConnectionCatalogV1, namespace: .migratingStorage, required: false), into: &parentRecordSpecs)
            }
            if includeLegacyV0 {
                appendUnique(MigrationKeySpec(key: LegacyExpoSecureStoreKeys.legacyConnectionsV0, namespace: .migratingStorage, required: false), into: &parentRecordSpecs)
            }
        }

        // 4. Optional per-environment offline approval outbox DEKs (RN uses JS `encodeURIComponent(envId)`).
        for envID in discoveredOutboxEnvIDs {
            let uriEncoded = LegacyExpoSecureStoreKeys.encodeURIComponent(envID)
            appendUnique(MigrationKeySpec(key: LegacyExpoSecureStoreKeys.offlineOutboxDekKey(encodedEnvironmentID: uriEncoded), namespace: .nativeSecretStore, required: false), into: &leafKeySpecs)
            let segEncoded = LegacyExpoSecureStoreKeys.encodeSecureKeySegment(envID)
            if segEncoded != uriEncoded {
                appendUnique(MigrationKeySpec(key: LegacyExpoSecureStoreKeys.offlineOutboxDekKey(encodedEnvironmentID: segEncoded), namespace: .nativeSecretStore, required: false), into: &leafKeySpecs)
            }
        }

        var staticSpecs: [MigrationKeySpec] = []
        for spec in staticInventory { appendUnique(spec, into: &staticSpecs) }
        let planned = leafKeySpecs + parentRecordSpecs + staticSpecs + indexSpecs
        GoatCoreLog.info("Keychain cutover discovery: penMachines=\(penMachineCount) penPairings=\(penPairingCount) penKeyRefs=\(penKeyRefCount) catalogSource=\(catalogSource) shardedSecrets=\(shardedSecretCount) plannedKeys=\(planned.count)")
        return .success(planned)
    }

    private enum CloudMetaInspectionResult {
        case absent
        case found(partKeys: [String])
        case postponed(String)
        case failure(String)
    }

    private func inspectCloudAccountMeta() -> CloudMetaInspectionResult {
        let raw: String?
        do {
            raw = try reader.readStringIfProtectedDataAvailable(
                forKey: LegacyExpoSecureStoreKeys.cloudMetaV1,
                namespace: .nativeSecretStore
            )
        } catch LegacySecureStoreError.interactionNotAllowed, LegacySecureStoreError.protectedDataUnavailable {
            return .postponed(LegacyExpoSecureStoreKeys.cloudMetaV1)
        } catch {
            return .failure("Could not inspect cloud account metadata: \(error.localizedDescription)")
        }

        guard let raw else { return .absent }
        guard let data = raw.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return .failure("Cloud account metadata is damaged.")
        }

        if let version = obj["v"] as? Int, version == 2 {
            guard let slot = obj["slot"] as? Int, (slot == 0 || slot == 1),
                  let parts = obj["parts"] as? Int, (1...32).contains(parts) else {
                return .failure("Cloud v2 account metadata header is damaged.")
            }
            var partKeys: [String] = []
            for index in 0..<parts {
                let partKey = LegacyExpoSecureStoreKeys.cloudMetaPartKey(slot: slot, index: index)
                do {
                    guard try reader.readStringIfProtectedDataAvailable(forKey: partKey, namespace: .nativeSecretStore) != nil else {
                        return .failure("Missing cloud account metadata part \(partKey).")
                    }
                } catch LegacySecureStoreError.interactionNotAllowed, LegacySecureStoreError.protectedDataUnavailable {
                    return .postponed(partKey)
                } catch {
                    return .failure("Could not inspect cloud metadata part \(partKey): \(error.localizedDescription)")
                }
                partKeys.append(partKey)
            }
            return .found(partKeys: partKeys)
        }

        return .found(partKeys: [])
    }

    private enum IndexInspectionResult {
        case absent
        case found(keyRefs: [String], recordKeys: [String], envIDs: [String])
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
        var envIDs: [String] = []
        for nodeID in nodeIDs {
            guard LegacyExpoSecureStoreKeys.isValidPenNodeID(nodeID) else {
                return .failure("\(label) index contains invalid Pen node id '\(nodeID)'.")
            }
            envIDs.append(nodeID)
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
                if let obj = try? JSONSerialization.jsonObject(with: recordData) as? [String: Any],
                   let envID = obj["environmentId"] as? String, !envID.isEmpty {
                    envIDs.append(envID)
                }
            } catch {
                return .failure("\(label) record \(recordKey) is damaged: \(error.localizedDescription)")
            }
            recordKeys.append(recordKey)
        }
        return .found(keyRefs: keyRefs, recordKeys: recordKeys, envIDs: envIDs)
    }

    private static func isValidPhoneKeyRef(_ ref: String) -> Bool {
        if ref == LegacyExpoSecureStoreKeys.cloudNoiseKeyV1 { return true }
        return ref.hasPrefix(LegacyExpoSecureStoreKeys.penKeyPrefix) && ref.count > LegacyExpoSecureStoreKeys.penKeyPrefix.count
    }

    private func extractMachineNoiseKeyRefs(from data: Data) throws -> [String] {
        guard let obj = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw LegacySecureStoreError.decodingFailed(key: "pen.machine", description: "Expected JSON object")
        }
        guard let phoneKeyRef = obj["phoneKeyRef"] as? String, Self.isValidPhoneKeyRef(phoneKeyRef) else {
            throw LegacySecureStoreError.decodingFailed(key: "phoneKeyRef", description: "Missing or invalid phoneKeyRef")
        }
        var refs = [phoneKeyRef]
        if let prevRef = obj["previousPhoneKeyRef"] as? String, !prevRef.isEmpty {
            guard Self.isValidPhoneKeyRef(prevRef) else {
                throw LegacySecureStoreError.decodingFailed(key: "previousPhoneKeyRef", description: "Invalid previousPhoneKeyRef")
            }
            refs.append(prevRef)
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
                  let keyObj = slot["key"] as? [String: Any] else { continue }
            guard let publicKey = keyObj["publicKey"] as? String,
                  !publicKey.isEmpty,
                  let privateKeyRef = keyObj["privateKeyRef"] as? String,
                  privateKeyRef == LegacyExpoSecureStoreKeys.penNoisePrivateKey(publicKey: publicKey),
                  keyObj["privateKey"] == nil else {
                throw LegacySecureStoreError.decodingFailed(key: slotName, description: "Damaged pairing key slot")
            }
            refs.append(privateKeyRef)
        }
        guard !refs.isEmpty else {
            throw LegacySecureStoreError.decodingFailed(key: "pen.pairing", description: "No valid key slots")
        }
        return refs
    }

    private enum ShardedDiscoveryResult {
        case authoritativeEnvelope([String], envIDs: [String])
        case legacyMonolithFallback([String], includeMonolith: Bool, includeLegacyV0: Bool, envIDs: [String])
        case postponed(String)
        case failure(String)
    }

    private func discoverShardedSecretKeys() -> ShardedDiscoveryResult {
        var extraKeys = shardedSecretKeysProvider?() ?? []

        // 1. Authoritative local catalog metadata envelope in `goat-hot-shell.db`.
        // When present, validate strictly (`schemaVersion == 2`, inner v1 catalog, `lastSeenByEnvironmentId`)
        // and never merge stale monolith removals.
        do {
            if let envelopeRaw = try localCatalogMetadataProvider.readCatalogMetadataEnvelopeJSON() {
                switch CatalogSchemaValidator.validateV2Envelope(json: envelopeRaw) {
                case .success(let validated):
                    for connID in validated.credentialIDs where !connID.isEmpty {
                        extraKeys.append(LegacyExpoSecureStoreKeys.shardedCredentialKey(connectionID: connID))
                    }
                    for envID in validated.remoteDpopEnvironmentIDs where !envID.isEmpty {
                        extraKeys.append(LegacyExpoSecureStoreKeys.shardedDpopKey(environmentID: envID))
                    }
                    return .authoritativeEnvelope(extraKeys, envIDs: validated.environmentIDs)
                case .failure(let error):
                    return .failure("Local connection catalog metadata invalid: \(error)")
                }
            }
        } catch {
            return .failure("Could not read local catalog metadata envelope: \(error.localizedDescription)")
        }

        // 2. Fallback to legacy monolith blob (`goat.connection-catalog.v1`) and v0 (`goat.connections`)
        // ONLY when local v2 envelope is absent.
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

        var includeMonolith = false
        var envIDs: [String] = []
        if let catalogRaw {
            switch CatalogSchemaValidator.validateV1CatalogDocument(json: catalogRaw) {
            case .success:
                includeMonolith = true
                envIDs.append(contentsOf: CatalogSchemaValidator.extractEnvironmentIDs(fromV1CatalogJSON: catalogRaw))
            case .failure(let error):
                return .failure("Legacy connection catalog invalid: \(error)")
            }
        }

        let v0Raw: String?
        do {
            v0Raw = try reader.readStringIfProtectedDataAvailable(
                forKey: LegacyExpoSecureStoreKeys.legacyConnectionsV0,
                namespace: .migratingStorage
            )
        } catch LegacySecureStoreError.interactionNotAllowed, LegacySecureStoreError.protectedDataUnavailable {
            return .postponed(LegacyExpoSecureStoreKeys.legacyConnectionsV0)
        } catch {
            return .failure("Could not inspect legacy connections v0: \(error.localizedDescription)")
        }

        var includeLegacyV0 = false
        if let v0Raw {
            switch CatalogSchemaValidator.extractEnvironmentIDs(fromLegacyConnectionsV0JSON: v0Raw) {
            case .success(let v0EnvIDs):
                includeLegacyV0 = true
                envIDs.append(contentsOf: v0EnvIDs)
            case .failure(let error):
                return .failure("Legacy connections v0 invalid: \(error)")
            }
        }
        return .legacyMonolithFallback(extraKeys, includeMonolith: includeMonolith, includeLegacyV0: includeLegacyV0, envIDs: envIDs)
    }
}
