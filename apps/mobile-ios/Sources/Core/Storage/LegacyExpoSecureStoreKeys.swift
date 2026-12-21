import Foundation
import Security

/// Exact `expo-secure-store@58.0.2` (expo/expo@45be03f) Keychain inventory,
/// `migratingStorage` alias fallback (`t3code.*`), and removal-tombstone contract.
public enum LegacyExpoSecureStoreKeys {
    /// Removal tombstone written by `migratingStorage.removeItem` (`packages/goat2-client/runtime/storageMigration.ts:3`)
    /// so deleting a `goat.*` key does not resurrect a retained legacy `t3code.*` copy.
    public static let removedStorageTombstone = "__goat_storage_removed_v1__"

    // Pen Machines & Pairing (`secureStore` -> `migratingStorage`, except raw Noise keys -> `nativeSecretStore`)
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

    /// Exact port of `legacyStorageKey` (`packages/contracts/src/legacyT3Names.ts:252-258`).
    public static func legacyAliasKey(for key: String) -> String? {
        if key == "goat:chatgpt-sharing-welcome:v1" {
            return "t3:chatgpt-sharing-welcome:v1"
        }
        if key == "goat.backgroundActivity.clientId" {
            return "t3.backgroundActivity.clientId"
        }
        if key.hasPrefix("goat:") {
            return "t3code:\(key.dropFirst(5))"
        }
        if key.hasPrefix("goat.") {
            return "t3code.\(key.dropFirst(5))"
        }
        return nil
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

    /// Exact port of JS `encodeURIComponent` used by RN `encrypted-offline-store.ts:90-91`
    /// (`goat.offline-outbox.dek.${encodeURIComponent(environmentId)}`).
    public static func encodeURIComponent(_ raw: String) -> String {
        let hex = Array("0123456789ABCDEF".utf8)
        var out = ""
        out.reserveCapacity(raw.utf8.count)
        for byte in raw.utf8 {
            let isUnescaped = (byte >= 0x41 && byte <= 0x5A) // A-Z
                || (byte >= 0x61 && byte <= 0x7A) // a-z
                || (byte >= 0x30 && byte <= 0x39) // 0-9
                || byte == 0x2D || byte == 0x5F || byte == 0x2E // - _ .
                || byte == 0x21 || byte == 0x7E || byte == 0x2A // ! ~ *
                || byte == 0x27 || byte == 0x28 || byte == 0x29 // ' ( )
            if isUnescaped {
                out.append(Character(UnicodeScalar(byte)))
            } else {
                out.append("%")
                out.append(Character(UnicodeScalar(hex[Int(byte >> 4)])))
                out.append(Character(UnicodeScalar(hex[Int(byte & 0x0F)])))
            }
        }
        return out
    }

    /// Exact chunked cloud account metadata part key matching `apps/mobile/src/features/cloud/mobileCloudSession.ts:124`.
    public static func cloudMetaPartKey(slot: Int, index: Int) -> String {
        "\(cloudMetaV1).s\(slot).part\(index)"
    }

    /// Exact port of `encodeSecureKeySegment` (`apps/mobile/src/connection/catalog-store.ts:56-61`):
    /// replaces every character outside `[A-Za-z0-9._-]` with `_\(codePointHex)_`.
    public static func encodeSecureKeySegment(_ raw: String) -> String {
        var result = ""
        result.reserveCapacity(raw.count)
        for scalar in raw.unicodeScalars {
            let v = scalar.value
            let isAlpha = (v >= 0x41 && v <= 0x5A) || (v >= 0x61 && v <= 0x7A)
            let isDigit = v >= 0x30 && v <= 0x39
            let isSafePunct = v == 0x2E || v == 0x5F || v == 0x2D // . _ -
            if isAlpha || isDigit || isSafePunct {
                result.unicodeScalars.append(scalar)
            } else {
                result += "_\(String(v, radix: 16))_"
            }
        }
        return result
    }

    public static func shardedCredentialKey(connectionID: String) -> String {
        "\(credentialPrefix)\(encodeSecureKeySegment(connectionID))"
    }

    public static func shardedDpopKey(environmentID: String) -> String {
        "\(dpopPrefix)\(encodeSecureKeySegment(environmentID))"
    }

    /// Exact Pen node ID validator matching `apps/mobile/src/connection/penSecureItems.ts:13`
    /// (`^[a-z2-7]{25}[aeimquy4]$`).
    public static func isValidPenNodeID(_ nodeID: String) -> Bool {
        guard nodeID.count == 26 else { return false }
        let chars = Array(nodeID)
        for index in 0..<25 {
            let c = chars[index]
            let isLower = c >= "a" && c <= "z"
            let isBase32Digit = c >= "2" && c <= "7"
            if !isLower && !isBase32Digit {
                return false
            }
        }
        return "aeimquy4".contains(chars[25])
    }
}

/// Distinguishes `apps/mobile`'s `secureStore` (`migratingStorage`) from `nativeSecretStore`.
public enum LegacySecureStoreNamespace: Sendable, Equatable {
    case migratingStorage
    case nativeSecretStore
}

/// Keychain accessibility levels used across legacy Expo reads and native migrated writes.
public enum KeychainAccessibility: String, Sendable, Equatable {
    case whenUnlocked
    case whenUnlockedThisDeviceOnly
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

/// Authentication suffix modes actually written by published `expo-secure-store@58.0.2`.
public enum ExpoSecureStoreAuthMode: Sendable, Equatable {
    case noAuth
    case biometricAuth

    public var serviceSuffix: String {
        switch self {
        case .noAuth:
            return ":no-auth"
        case .biometricAuth:
            return ":auth"
        }
    }
}

/// Exact Keychain lookup query matching `expo-secure-store@58.0.2`:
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

public enum KeychainLookupOutcome: Sendable, Equatable {
    case found(Data)
    case notFound
    case interactionNotAllowed
    case osError(OSStatus)
}

public enum LegacySecureStoreError: Error, Sendable, Equatable {
    case protectedDataUnavailable
    case interactionNotAllowed
    case keychainStatus(OSStatus)
    case invalidUTF8(key: String)
    case decodingFailed(key: String, description: String)
    case migrationVerificationMismatch(key: String)
    case authenticatedMigrationUnsupported(key: String)
}

public enum LegacyMigrationOutcome: Sendable, Equatable {
    case migrated(matchedService: String, matchedKey: String, accessibility: KeychainAccessibility)
    case alreadyPresentInNative
    case notPresent
    case postponedInteractionNotAllowed
}

/// Injectable backend over `Security.framework` for deterministic unit testing.
public protocol KeychainStorageBackend: Sendable {
    func copyMatching(_ query: LegacyKeychainLookupQuery) -> KeychainLookupOutcome
    func upsert(_ item: NativeKeychainWriteItem) -> OSStatus
    /// Insert-only atomic write (`SecItemAdd`). Returns `errSecDuplicateItem` if an entry already exists,
    /// preventing TOCTOU overwrites of concurrently rotated native credentials.
    func addIfAbsent(_ item: NativeKeychainWriteItem) -> OSStatus
    /// Explicit Keychain item deletion (`SecItemDelete`) for opt-in post-cutover cleanup or rollback.
    func delete(_ query: LegacyKeychainLookupQuery) -> OSStatus
}

public extension KeychainStorageBackend {
    func addIfAbsent(_ item: NativeKeychainWriteItem) -> OSStatus {
        let lookup = LegacyKeychainLookupQuery(
            service: item.service,
            logicalKey: String(decoding: item.accountData, as: UTF8.self),
            accessGroup: item.accessGroup
        )
        switch copyMatching(lookup) {
        case .found:
            return errSecDuplicateItem
        case .interactionNotAllowed:
            return errSecInteractionNotAllowed
        case .osError(let status):
            return status
        case .notFound:
            return upsert(item)
        }
    }

    func delete(_ query: LegacyKeychainLookupQuery) -> OSStatus {
        errSecUnimplemented
    }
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

    public func addIfAbsent(_ item: NativeKeychainWriteItem) -> OSStatus {
        var addQuery: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: item.service,
            kSecAttrAccount as String: item.accountData,
            kSecAttrGeneric as String: item.genericData,
            kSecValueData as String: item.valueData,
            kSecAttrAccessible as String: item.accessibility.secAttrValue,
        ]
        if let accessGroup = item.accessGroup, !accessGroup.isEmpty {
            addQuery[kSecAttrAccessGroup as String] = accessGroup
        }
        return SecItemAdd(addQuery as CFDictionary, nil)
    }

    public func delete(_ query: LegacyKeychainLookupQuery) -> OSStatus {
        var deleteQuery: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: query.service,
            kSecAttrAccount as String: query.accountData,
            kSecAttrGeneric as String: query.genericData,
        ]
        if let accessGroup = query.accessGroup, !accessGroup.isEmpty {
            deleteQuery[kSecAttrAccessGroup as String] = accessGroup
        }
        return SecItemDelete(deleteQuery as CFDictionary)
    }
}
