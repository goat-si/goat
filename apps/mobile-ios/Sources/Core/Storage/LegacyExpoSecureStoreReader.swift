import Foundation
import Security

/// Reads `expo-secure-store@58.0.2` Keychain items with protected-data gating, `migratingStorage` alias/tombstone
/// support, and safe cutover migration.
public final class LegacyExpoSecureStoreReader: Sendable {
    public static let defaultLegacyServiceBase = "app"
    public static let defaultNativeService = "si.goat.goat2.native.secure-store.v1"

    public let legacyServiceBase: String
    public let nativeService: String
    public let accessGroup: String?
    private let backend: any KeychainStorageBackend
    private let protectedDataGate: ProtectedDataGate

    public init(
        legacyServiceBase: String = LegacyExpoSecureStoreReader.defaultLegacyServiceBase,
        nativeService: String = LegacyExpoSecureStoreReader.defaultNativeService,
        accessGroup: String? = nil,
        backend: any KeychainStorageBackend = SecurityFrameworkKeychainBackend(),
        protectedDataGate: ProtectedDataGate
    ) {
        self.legacyServiceBase = legacyServiceBase
        self.nativeService = nativeService
        self.accessGroup = accessGroup
        self.backend = backend
        self.protectedDataGate = protectedDataGate
    }

    /// Exact ordered list of `kSecAttrService` candidates matching published `expo-secure-store@58.0.2`.
    public func candidateServices(authMode: ExpoSecureStoreAuthMode = .noAuth) -> [String] {
        [
            "\(legacyServiceBase)\(authMode.serviceSuffix)",
            legacyServiceBase,
        ]
    }

    /// Legacy accessibility expected for `key` when written by `apps/mobile`.
    public static func legacyAccessibility(for key: String) -> KeychainAccessibility {
        LegacyExpoSecureStoreKeys.isDeviceOnlyKey(key)
            ? .whenUnlockedThisDeviceOnly
            : .whenUnlocked
    }

    /// Native accessibility used when migrating `key` into native Keychain storage.
    public static func migratedAccessibility(for key: String) -> KeychainAccessibility {
        LegacyExpoSecureStoreKeys.isDeviceOnlyKey(key)
            ? .whenUnlockedThisDeviceOnly
            : .afterFirstUnlock
    }

    /// Awaits protected-data availability before querying `expo-secure-store` Keychain entries.
    public func readString(
        forKey key: String,
        namespace: LegacySecureStoreNamespace = .nativeSecretStore,
        authMode: ExpoSecureStoreAuthMode = .noAuth
    ) async throws -> String? {
        try await protectedDataGate.waitUntilAvailable()
        return try readStringIfProtectedDataAvailable(forKey: key, namespace: namespace, authMode: authMode)
    }

    /// Synchronously reads an item ONLY if protected data is already available; otherwise throws
    /// `LegacySecureStoreError.protectedDataUnavailable` (never silently returns `nil`).
    public func readStringIfProtectedDataAvailable(
        forKey key: String,
        namespace: LegacySecureStoreNamespace = .nativeSecretStore,
        authMode: ExpoSecureStoreAuthMode = .noAuth
    ) throws -> String? {
        guard protectedDataGate.isAvailableNow else {
            throw LegacySecureStoreError.protectedDataUnavailable
        }
        guard let resolved = try resolveEntry(forKey: key, namespace: namespace, authMode: authMode) else {
            return nil
        }
        guard let string = String(data: resolved.data, encoding: .utf8) else {
            throw LegacySecureStoreError.invalidUTF8(key: resolved.matchedKey)
        }
        return string
    }

    /// Decodes a JSON-serialized legacy SecureStore item (such as `goat.pen.machines` or `goat.pen.pairings`).
    public func readJSON<T: Decodable>(
        _ type: T.Type,
        forKey key: String,
        namespace: LegacySecureStoreNamespace = .migratingStorage,
        authMode: ExpoSecureStoreAuthMode = .noAuth,
        decoder: JSONDecoder = JSONDecoder()
    ) async throws -> T? {
        try await protectedDataGate.waitUntilAvailable()
        guard let resolved = try resolveEntry(forKey: key, namespace: namespace, authMode: authMode) else {
            return nil
        }
        do {
            return try decoder.decode(type, from: resolved.data)
        } catch {
            throw LegacySecureStoreError.decodingFailed(key: resolved.matchedKey, description: String(describing: error))
        }
    }

    public func readPenMachineIDs() async throws -> [String]? {
        try await readJSON(
            [String].self,
            forKey: LegacyExpoSecureStoreKeys.penMachinesIndex,
            namespace: .migratingStorage
        )
    }

    public func readPenPairingIDs() async throws -> [String]? {
        try await readJSON(
            [String].self,
            forKey: LegacyExpoSecureStoreKeys.penPairingsIndex,
            namespace: .migratingStorage
        )
    }

    /// Migrates a `.noAuth` key from `expo-secure-store` into native Keychain storage without deleting
    /// the original Expo entry and without overwriting an existing authoritative native value unless
    /// `overwriteExistingNative` is explicitly set. Rejects `.biometricAuth` to prevent protection downgrades.
    public func migrateKeyToNativeStorage(
        forKey key: String,
        namespace: LegacySecureStoreNamespace = .nativeSecretStore,
        authMode: ExpoSecureStoreAuthMode = .noAuth,
        overwriteExistingNative: Bool = false
    ) throws -> LegacyMigrationOutcome {
        guard authMode == .noAuth else {
            throw LegacySecureStoreError.authenticatedMigrationUnsupported(key: key)
        }
        guard protectedDataGate.isCurrentlyUnlockedNow else {
            return .postponedInteractionNotAllowed
        }

        let nativeLookupQuery = LegacyKeychainLookupQuery(
            service: nativeService,
            logicalKey: key,
            accessGroup: accessGroup
        )
        if !overwriteExistingNative {
            switch backend.copyMatching(nativeLookupQuery) {
            case .found:
                return .alreadyPresentInNative
            case .interactionNotAllowed:
                return .postponedInteractionNotAllowed
            case .notFound:
                break
            case .osError(let status):
                throw LegacySecureStoreError.keychainStatus(status)
            }
        }

        let resolved: (service: String, matchedKey: String, data: Data)?
        do {
            resolved = try resolveEntry(forKey: key, namespace: namespace, authMode: authMode)
        } catch LegacySecureStoreError.interactionNotAllowed {
            return .postponedInteractionNotAllowed
        }

        guard let resolved else {
            return .notPresent
        }

        let targetAccessibility = Self.migratedAccessibility(for: key)
        let writeItem = NativeKeychainWriteItem(
            service: nativeService,
            logicalKey: key,
            valueData: resolved.data,
            accessGroup: accessGroup,
            accessibility: targetAccessibility
        )
        let writeStatus: OSStatus = overwriteExistingNative
            ? backend.upsert(writeItem)
            : backend.addIfAbsent(writeItem)
        if writeStatus == errSecDuplicateItem && !overwriteExistingNative {
            return .alreadyPresentInNative
        }
        if writeStatus == errSecInteractionNotAllowed {
            return .postponedInteractionNotAllowed
        }
        guard writeStatus == errSecSuccess else {
            throw LegacySecureStoreError.keychainStatus(writeStatus)
        }

        switch backend.copyMatching(nativeLookupQuery) {
        case .found(let verifiedData):
            guard verifiedData == resolved.data else {
                throw LegacySecureStoreError.migrationVerificationMismatch(key: key)
            }
            return .migrated(
                matchedService: resolved.service,
                matchedKey: resolved.matchedKey,
                accessibility: targetAccessibility
            )
        case .interactionNotAllowed:
            return .postponedInteractionNotAllowed
        case .notFound:
            throw LegacySecureStoreError.migrationVerificationMismatch(key: key)
        case .osError(let status):
            throw LegacySecureStoreError.keychainStatus(status)
        }
    }

    /// Explicit opt-in Keychain deletion helper for post-cutover cleanup or rollback.
    /// Never called automatically during migration (legacy Expo entries remain intact until cleanup is requested).
    @discardableResult
    public func deleteItem(forKey key: String, service: String) -> OSStatus {
        let query = LegacyKeychainLookupQuery(
            service: service,
            logicalKey: key,
            accessGroup: accessGroup
        )
        return backend.delete(query)
    }

    private func resolveEntry(
        forKey key: String,
        namespace: LegacySecureStoreNamespace,
        authMode: ExpoSecureStoreAuthMode
    ) throws -> (service: String, matchedKey: String, data: Data)? {
        if let primary = try readRawWithMatchedService(forKey: key, authMode: authMode) {
            if namespace == .migratingStorage,
               LegacyExpoSecureStoreKeys.legacyAliasKey(for: key) != nil,
               primary.data == Data(LegacyExpoSecureStoreKeys.removedStorageTombstone.utf8) {
                return nil
            }
            return (primary.service, key, primary.data)
        }

        if namespace == .migratingStorage,
           let alias = LegacyExpoSecureStoreKeys.legacyAliasKey(for: key),
           let legacy = try readRawWithMatchedService(forKey: alias, authMode: authMode) {
            return (legacy.service, alias, legacy.data)
        }

        return nil
    }

    private func readRawWithMatchedService(
        forKey key: String,
        authMode: ExpoSecureStoreAuthMode
    ) throws -> (service: String, data: Data)? {
        for service in candidateServices(authMode: authMode) {
            let query = LegacyKeychainLookupQuery(
                service: service,
                logicalKey: key,
                accessGroup: accessGroup
            )
            switch backend.copyMatching(query) {
            case .found(let data):
                return (service, data)
            case .notFound:
                continue
            case .interactionNotAllowed:
                throw LegacySecureStoreError.interactionNotAllowed
            case .osError(let status):
                throw LegacySecureStoreError.keychainStatus(status)
            }
        }
        return nil
    }
}
