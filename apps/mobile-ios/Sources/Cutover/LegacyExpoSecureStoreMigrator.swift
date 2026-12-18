import Foundation

/// Outcome report produced by `LegacyExpoSecureStoreMigrator` during M5 cutover or manual retry.
public struct KeychainCutoverReport: Sendable, Equatable {
    public let migratedKeys: [String]
    public let postponedKeys: [String]
    public let skippedNotPresentCount: Int
    public let protectedDataReady: Bool

    public init(
        migratedKeys: [String],
        postponedKeys: [String],
        skippedNotPresentCount: Int,
        protectedDataReady: Bool
    ) {
        self.migratedKeys = migratedKeys
        self.postponedKeys = postponedKeys
        self.skippedNotPresentCount = skippedNotPresentCount
        self.protectedDataReady = protectedDataReady
    }

    public var isCleanInstall: Bool {
        migratedKeys.isEmpty && postponedKeys.isEmpty
    }

    public var summaryText: String {
        if !protectedDataReady {
            return "Waiting for iPhone unlock before reading Keychain items."
        }
        if !postponedKeys.isEmpty {
            return "Postponed \(postponedKeys.count) Keychain item(s) until device unlock."
        }
        if migratedKeys.isEmpty {
            return "No legacy Expo Keychain items found (clean native state)."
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
            return report.isCleanInstall ? "Clean" : "Migrated (\(report.migratedKeys.count))"
        case .postponed(let report):
            return "Postponed (\(report.postponedKeys.count))"
        case .failed:
            return "Action required"
        }
    }
}

/// Coordinates safe, non-destructive cutover migration from `expo-secure-store@58.0.2` into
/// native Keychain storage using `LegacyExpoSecureStoreReader` and `ProtectedDataGate`.
///
/// Guarantees:
/// - Never silently reports clean install while iOS protected data is locked.
/// - Never deletes legacy Expo Keychain items during cutover (rollback safe).
/// - Never migrates biometric-authenticated items into `.noAuth` storage.
public final class LegacyExpoSecureStoreMigrator: Sendable {
    public struct MigrationKeySpec: Sendable, Equatable {
        public let key: String
        public let namespace: LegacySecureStoreNamespace

        public init(key: String, namespace: LegacySecureStoreNamespace) {
            self.key = key
            self.namespace = namespace
        }
    }

    public static let defaultInventory: [MigrationKeySpec] = [
        MigrationKeySpec(key: LegacyExpoSecureStoreKeys.penMachinesIndex, namespace: .migratingStorage),
        MigrationKeySpec(key: LegacyExpoSecureStoreKeys.penPairingsIndex, namespace: .migratingStorage),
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

    public let reader: LegacyExpoSecureStoreReader
    public let protectedDataGate: ProtectedDataGate
    public let inventory: [MigrationKeySpec]

    public init(
        reader: LegacyExpoSecureStoreReader,
        protectedDataGate: ProtectedDataGate,
        inventory: [MigrationKeySpec] = LegacyExpoSecureStoreMigrator.defaultInventory
    ) {
        self.reader = reader
        self.protectedDataGate = protectedDataGate
        self.inventory = inventory
    }

    /// Synchronously inspects whether protected data is unlocked without mutating Keychain items.
    public var isProtectedDataAvailableNow: Bool {
        protectedDataGate.isAvailableNow
    }

    /// Runs non-destructive cutover migration across static and indexed Pen keys.
    ///
    /// - Parameter waitForUnlock: When `false`, returns `.waitingForDeviceUnlock` immediately if
    ///   iOS protected data is currently locked. When `true`, suspends on `ProtectedDataGate` first.
    public func runMigration(waitForUnlock: Bool = false) async -> KeychainCutoverMigrationState {
        if !protectedDataGate.isAvailableNow {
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
        }

        var keysToMigrate = inventory
        do {
            if let machineIDs = try await reader.readPenMachineIDs() {
                for nodeID in machineIDs where !nodeID.isEmpty {
                    keysToMigrate.append(
                        MigrationKeySpec(
                            key: LegacyExpoSecureStoreKeys.penMachineKey(nodeID: nodeID),
                            namespace: .migratingStorage
                        )
                    )
                }
            }
            if let pairingIDs = try await reader.readPenPairingIDs() {
                for nodeID in pairingIDs where !nodeID.isEmpty {
                    keysToMigrate.append(
                        MigrationKeySpec(
                            key: LegacyExpoSecureStoreKeys.penPairingKey(nodeID: nodeID),
                            namespace: .migratingStorage
                        )
                    )
                }
            }
        } catch LegacySecureStoreError.interactionNotAllowed, LegacySecureStoreError.protectedDataUnavailable {
            let report = KeychainCutoverReport(
                migratedKeys: [],
                postponedKeys: [LegacyExpoSecureStoreKeys.penMachinesIndex],
                skippedNotPresentCount: 0,
                protectedDataReady: false
            )
            return .postponed(report)
        } catch {
            return .failed(error.localizedDescription)
        }

        var migrated: [String] = []
        var postponed: [String] = []
        var skipped = 0

        for spec in keysToMigrate {
            do {
                let outcome = try reader.migrateKeyToNativeStorage(
                    forKey: spec.key,
                    namespace: spec.namespace,
                    authMode: .noAuth
                )
                switch outcome {
                case .migrated:
                    migrated.append(spec.key)
                case .notPresent:
                    skipped += 1
                case .postponedInteractionNotAllowed:
                    postponed.append(spec.key)
                }
            } catch {
                return .failed("Migration failed for \(spec.key): \(error.localizedDescription)")
            }
        }

        let report = KeychainCutoverReport(
            migratedKeys: migrated,
            postponedKeys: postponed,
            skippedNotPresentCount: skipped,
            protectedDataReady: true
        )
        return postponed.isEmpty ? .completed(report) : .postponed(report)
    }
}
