import Foundation
import Security

/// Exact `expo-secure-store@58.0.2` (expo/expo@45be03f) Keychain inventory and attribute contract.
public enum LegacyExpoSecureStoreKeys {
    // Pen Machines & Pairing
    public static let penMachinesIndex = "goat.pen.machines"
    public static let penMachinePrefix = "goat.pen.machine."
    public static let penPairingsIndex = "goat.pen.pairings"
    public static let penPairingPrefix = "goat.pen.pairing."
    public static let penKeyPrefix = "goat.pen.key."

    // Connection Catalog Secrets
    public static let legacyConnectionCatalogV1 = "goat.connection-catalog.v1"
    public static let legacyConnectionsV0 = "goat.connections"
    public static let phoneIdentityV1 = "goat.secret.phone-identity.v1"
    public static let homeTokenV1 = "goat.secret.home-token.v1"
    public static let credentialPrefix = "goat.secret.cred."
    public static let dpopPrefix = "goat.secret.dpop."

    // Cloud Account & Relay Auth
    public static let cloudMetaV1 = "goat.mobile.cloud.meta.v1"
    public static let cloudNoiseKeyV1 = "goat.mobile.cloud.noiseKey.v1"
    public static let cloudRoomKeyV1 = "goat.mobile.cloud.roomKey.v1"
    public static let cloudEntitlementV1 = "goat.mobile.cloud.entitlement.v1"
    public static let cloudDpopProofKey = "goat.cloud.dpop-proof-key"
    public static let cloudRelayAccessTokens = "goat.cloud.relay-access-tokens"

    // Offline Approval Outbox
    public static let offlineOutboxDekPrefix = "goat.offline-outbox.dek."

    // Push & Device Identity
    public static let penPushRegistrations = "goat.pen.push.registrations"
    public static let agentAwarenessDeviceID = "goat.agent-awareness.device-id"
    public static let analyticsDeviceID = "goat.analytics.device-id"
    public static let agentAwarenessRegistration = "goat.agent-awareness.registration"

    // Device-only keys explicitly written with WHEN_UNLOCKED_THIS_DEVICE_ONLY in apps/mobile
    public static let displayCacheKeyV1 = "goat.mobile.display.key.v1"
    public static let voiceEnvironmentGrantV1 = "goat.voice.environment-grant.v1"

    public static let deviceOnlyKeys: Set<String> = [
        displayCacheKeyV1,
        voiceEnvironmentGrantV1,
    ]

    public static func isDeviceOnlyKey(_ key: String) -> Bool {
        deviceOnlyKeys.contains(key)
    }

    public static func penMachineKey(nodeID: String) -> String {
        "\(penMachinePrefix)\(nodeID)"
    }

    public static func penPairingKey(nodeID: String) -> String {
        "\(penPairingPrefix)\(nodeID)"
    }

    public static func penNoisePrivateKey(publicKey: String) -> String {
        "\(penKeyPrefix)\(publicKey)"
    }

    public static func offlineOutboxDekKey(encodedEnvironmentID: String) -> String {
        "\(offlineOutboxDekPrefix)\(encodedEnvironmentID)"
    }
}

/// Keychain accessibility levels used across legacy Expo reads and native migrated writes.
public enum KeychainAccessibility: String, Sendable, Equatable {
    /// Legacy `expo-secure-store` default (`kSecAttrAccessibleWhenUnlocked`).
    case whenUnlocked
    /// Preserved for device-only secrets (`goat.mobile.display.key.v1`, `goat.voice.environment-grant.v1`).
    case whenUnlockedThisDeviceOnly
    /// Native migrated default (`kSecAttrAccessibleAfterFirstUnlock`) so background launches after first unlock succeed.
    case afterFirstUnlock

    public var secAttrValue: CFString {
        switch self {
        case .whenUnlocked:
            return kSecAttrAccessibleWhenUnlocked
        case .whenUnlockedThisDeviceOnly:
            return kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        case .afterFirstUnlock:
            return kSecAttrAccessibleAfterFirstUnlock
        }
    }
}

/// Authentication suffix mode matching `expo-secure-store@58.0.2` (`expo/expo@45be03f`).
public enum ExpoSecureStoreAuthMode: Sendable, Equatable {
    case noAuth
    case biometricAuth
    case deviceCredentialsAuth

    public var serviceSuffix: String {
        switch self {
        case .noAuth:
            return ":no-auth"
        case .biometricAuth:
            return ":auth"
        case .deviceCredentialsAuth:
            return ":auth-deviceCredentials"
        }
    }
}

/// Exact Keychain lookup query matching `expo-secure-store`'s `kSecClassGenericPassword` attributes:
/// BOTH `kSecAttrAccount` AND `kSecAttrGeneric` hold `Data(key.utf8)`.
public struct LegacyKeychainLookupQuery: Sendable, Equatable {
    public let service: String
    public let accountData: Data
    public let genericData: Data
    public let accessGroup: String?

    public init(service: String, logicalKey: String, accessGroup: String?) {
        let utf8 = Data(logicalKey.utf8)
        self.service = service
        self.accountData = utf8
        self.genericData = utf8
        self.accessGroup = accessGroup
    }
}

/// Native Keychain write specification used when migrating legacy items into the native namespace.
public struct NativeKeychainWriteItem: Sendable, Equatable {
    public let service: String
    public let accountData: Data
    public let genericData: Data
    public let valueData: Data
    public let accessGroup: String?
    public let accessibility: KeychainAccessibility

    public init(
        service: String,
        logicalKey: String,
        valueData: Data,
        accessGroup: String?,
        accessibility: KeychainAccessibility
    ) {
        let utf8 = Data(logicalKey.utf8)
        self.service = service
        self.accountData = utf8
        self.genericData = utf8
        self.valueData = valueData
        self.accessGroup = accessGroup
        self.accessibility = accessibility
    }
}

/// Result of a low-level Keychain query, explicitly separating `errSecItemNotFound` from `errSecInteractionNotAllowed`.
public enum KeychainLookupOutcome: Sendable, Equatable {
    case found(Data)
    case notFound
    /// iOS 15+ prewarming or locked background launch (`errSecInteractionNotAllowed`).
    /// Callers MUST postpone migration and NEVER treat this as logged-out or missing.
    case interactionNotAllowed
    case osError(OSStatus)
}

/// Errors surfaced by `LegacyExpoSecureStoreReader`.
public enum LegacySecureStoreError: Error, Sendable, Equatable {
    /// Protected data is not yet available (e.g. synchronous read before unlock). Never treated as `nil`.
    case protectedDataUnavailable
    /// Keychain returned `errSecInteractionNotAllowed`. Migration MUST be postponed (never treated as logged-out).
    case interactionNotAllowed
    /// Underlying Keychain OSStatus failure.
    case keychainStatus(OSStatus)
    /// Stored bytes were not valid UTF-8.
    case invalidUTF8(key: String)
    /// JSON decoding failed for a structured legacy record.
    case decodingFailed(key: String, description: String)
    /// Post-write read-back verification did not match the migrated payload.
    case migrationVerificationMismatch(key: String)
}

/// Outcome of migrating a single key from `expo-secure-store` into native Keychain storage.
public enum LegacyMigrationOutcome: Sendable, Equatable {
    /// Key existed in legacy `expo-secure-store`, was written to native storage, and passed exact read-back verification.
    /// The legacy Expo Keychain item is intentionally left intact during preview/rollout.
    case migrated(matchedService: String, accessibility: KeychainAccessibility)
    /// Key was genuinely absent (`errSecItemNotFound` across all candidate services).
    case notPresent
    /// Device was locked / prewarmed (`errSecInteractionNotAllowed` or protected data unavailable).
    /// Migration MUST be postponed; NEVER treat the user as logged-out.
    case postponedInteractionNotAllowed
}

/// Injectable backend over `Security.framework` for deterministic unit testing.
public protocol KeychainStorageBackend: Sendable {
    func copyMatching(_ query: LegacyKeychainLookupQuery) -> KeychainLookupOutcome
    func upsert(_ item: NativeKeychainWriteItem) -> OSStatus
}

/// Production `Security.framework` implementation matching `expo-secure-store@58.0.2`.
public struct SecurityFrameworkKeychainBackend: KeychainStorageBackend {
    public init() {}

    public func copyMatching(_ query: LegacyKeychainLookupQuery) -> KeychainLookupOutcome {
        var dict: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: query.service,
            kSecAttrAccount as String: query.accountData,
            kSecAttrGeneric as String: query.genericData,
            kSecReturnData as String: true,
            kSecMatchLimit as String: kSecMatchLimitOne,
        ]
        if let accessGroup = query.accessGroup, !accessGroup.isEmpty {
            dict[kSecAttrAccessGroup as String] = accessGroup
        }

        var result: CFTypeRef?
        let status = SecItemCopyMatching(dict as CFDictionary, &result)
        switch status {
        case errSecSuccess:
            if let data = result as? Data {
                return .found(data)
            }
            return .osError(errSecDecode)
        case errSecItemNotFound:
            return .notFound
        case errSecInteractionNotAllowed:
            return .interactionNotAllowed
        default:
            return .osError(status)
        }
    }

    public func upsert(_ item: NativeKeychainWriteItem) -> OSStatus {
        var matchQuery: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: item.service,
            kSecAttrAccount as String: item.accountData,
            kSecAttrGeneric as String: item.genericData,
        ]
        if let accessGroup = item.accessGroup, !accessGroup.isEmpty {
            matchQuery[kSecAttrAccessGroup as String] = accessGroup
        }

        let updateAttrs: [String: Any] = [
            kSecValueData as String: item.valueData,
            kSecAttrAccessible as String: item.accessibility.secAttrValue,
        ]

        let updateStatus = SecItemUpdate(matchQuery as CFDictionary, updateAttrs as CFDictionary)
        if updateStatus == errSecSuccess {
            return errSecSuccess
        }
        if updateStatus != errSecItemNotFound {
            return updateStatus
        }

        var addQuery = matchQuery
        addQuery[kSecValueData as String] = item.valueData
        addQuery[kSecAttrAccessible as String] = item.accessibility.secAttrValue
        return SecItemAdd(addQuery as CFDictionary, nil)
    }
}

/// Reads `expo-secure-store@58.0.2` Keychain items with protected-data gating and safe cutover migration.
///
/// Key guarantees (Architecture Section 1.2 + expo/expo@45be03f):
/// 1. Queries `kSecClassGenericPassword` with `kSecAttrService` order `["<base>:no-auth", "<base>"]`
///    (default `<base> = "app"`, or `":auth"` / `":auth-deviceCredentials"` when requested).
/// 2. Populates BOTH `kSecAttrAccount` AND `kSecAttrGeneric` with `Data(key.utf8)`.
/// 3. Gates reads behind `ProtectedDataGate` so pre-unlock reads never silently return `nil`.
/// 4. Treats `errSecInteractionNotAllowed` as a distinct postponable error/outcome — NEVER logged-out.
/// 5. Migrates items into the native service with `kSecAttrAccessibleAfterFirstUnlock` (preserving
///    `kSecAttrAccessibleWhenUnlockedThisDeviceOnly` on device-only keys), verifies read-back equality,
///    and leaves the original Expo item intact during preview/rollout.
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

    /// Exact ordered list of `kSecAttrService` candidates matching `expo-secure-store@58.0.2`.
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
    /// Returns `nil` ONLY when every candidate service returns `errSecItemNotFound`.
    public func readString(
        forKey key: String,
        authMode: ExpoSecureStoreAuthMode = .noAuth
    ) async throws -> String? {
        try await protectedDataGate.waitUntilAvailable()
        return try readStringIfProtectedDataAvailable(forKey: key, authMode: authMode)
    }

    /// Synchronously reads an item ONLY if protected data is already available; otherwise throws
    /// `LegacySecureStoreError.protectedDataUnavailable` (never silently returns `nil`).
    public func readStringIfProtectedDataAvailable(
        forKey key: String,
        authMode: ExpoSecureStoreAuthMode = .noAuth
    ) throws -> String? {
        guard protectedDataGate.isAvailableNow else {
            throw LegacySecureStoreError.protectedDataUnavailable
        }
        guard let (_, data) = try readRawWithMatchedService(forKey: key, authMode: authMode) else {
            return nil
        }
        guard let string = String(data: data, encoding: .utf8) else {
            throw LegacySecureStoreError.invalidUTF8(key: key)
        }
        return string
    }

    /// Decodes a JSON-serialized legacy SecureStore item (such as `goat.pen.machines` or `goat.pen.pairings`).
    public func readJSON<T: Decodable>(
        _ type: T.Type,
        forKey key: String,
        authMode: ExpoSecureStoreAuthMode = .noAuth,
        decoder: JSONDecoder = JSONDecoder()
    ) async throws -> T? {
        try await protectedDataGate.waitUntilAvailable()
        guard let (_, data) = try readRawWithMatchedService(forKey: key, authMode: authMode) else {
            return nil
        }
        do {
            return try decoder.decode(type, from: data)
        } catch {
            throw LegacySecureStoreError.decodingFailed(key: key, description: String(describing: error))
        }
    }

    /// Convenience helper decoding `goat.pen.machines` node ID index.
    public func readPenMachineIDs() async throws -> [String]? {
        try await readJSON([String].self, forKey: LegacyExpoSecureStoreKeys.penMachinesIndex)
    }

    /// Convenience helper decoding `goat.pen.pairings` node ID index.
    public func readPenPairingIDs() async throws -> [String]? {
        try await readJSON([String].self, forKey: LegacyExpoSecureStoreKeys.penPairingsIndex)
    }

    /// Migrates a single key from `expo-secure-store` into native Keychain storage without deleting
    /// the original Expo entry.
    ///
    /// - Returns `.postponedInteractionNotAllowed` if protected data is locked or Keychain returns
    ///   `errSecInteractionNotAllowed` (NEVER treating it as missing/logged-out).
    /// - Re-saves using `migratedAccessibility(for:)` (`kSecAttrAccessibleAfterFirstUnlock` for standard
    ///   keys; `kSecAttrAccessibleWhenUnlockedThisDeviceOnly` for device-only keys).
    /// - Reads back the written native entry and verifies exact byte equality before reporting `.migrated`.
    public func migrateKeyToNativeStorage(
        forKey key: String,
        authMode: ExpoSecureStoreAuthMode = .noAuth
    ) throws -> LegacyMigrationOutcome {
        guard protectedDataGate.isAvailableNow else {
            return .postponedInteractionNotAllowed
        }

        let matched: (service: String, data: Data)?
        do {
            matched = try readRawWithMatchedService(forKey: key, authMode: authMode)
        } catch LegacySecureStoreError.interactionNotAllowed {
            return .postponedInteractionNotAllowed
        }

        guard let (matchedService, rawData) = matched else {
            return .notPresent
        }

        let targetAccessibility = Self.migratedAccessibility(for: key)
        let writeItem = NativeKeychainWriteItem(
            service: nativeService,
            logicalKey: key,
            valueData: rawData,
            accessGroup: accessGroup,
            accessibility: targetAccessibility
        )
        let writeStatus = backend.upsert(writeItem)
        if writeStatus == errSecInteractionNotAllowed {
            return .postponedInteractionNotAllowed
        }
        guard writeStatus == errSecSuccess else {
            throw LegacySecureStoreError.keychainStatus(writeStatus)
        }

        // Verify exact read-back before caller records any migration completion flag.
        let verifyQuery = LegacyKeychainLookupQuery(
            service: nativeService,
            logicalKey: key,
            accessGroup: accessGroup
        )
        switch backend.copyMatching(verifyQuery) {
        case .found(let verifiedData):
            guard verifiedData == rawData else {
                throw LegacySecureStoreError.migrationVerificationMismatch(key: key)
            }
            return .migrated(matchedService: matchedService, accessibility: targetAccessibility)
        case .interactionNotAllowed:
            return .postponedInteractionNotAllowed
        case .notFound:
            throw LegacySecureStoreError.migrationVerificationMismatch(key: key)
        case .osError(let status):
            throw LegacySecureStoreError.keychainStatus(status)
        }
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
