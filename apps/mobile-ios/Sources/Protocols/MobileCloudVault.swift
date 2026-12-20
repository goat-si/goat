import Foundation
import CryptoKit
import Security

/// Keychain storage for native mobile cloud sessions and DPoP signing keys.
///
/// Uses the target's explicit `kSecAttrAccessGroup` first, and falls back to the app's own default
/// entitled Keychain access group (`accessGroup: nil`) ONLY when Security.framework returns
/// `errSecMissingEntitlement` (`-34018`, e.g. Simulator or `AppIdentifierPrefix` mismatch).
/// Device-lock errors (`errSecInteractionNotAllowed`) and other OS failures always fail closed.
final class MobileCloudKeychainStorage: @unchecked Sendable {
    static let defaultService = "si.goat.native.mobile-cloud.v1"

    let accessGroup: String?
    let service: String
    private let backend: any KeychainStorageBackend
    private let lock = NSLock()
    private var usedDefaultAccessGroupFallback = false

    init(
        group: String?,
        service: String = MobileCloudKeychainStorage.defaultService,
        backend: any KeychainStorageBackend = SecurityFrameworkKeychainBackend()
    ) {
        let trimmed = group?.trimmingCharacters(in: .whitespacesAndNewlines)
        self.accessGroup = (trimmed?.isEmpty == false) ? trimmed : nil
        self.service = service
        self.backend = backend
    }

    var isUsingDefaultAccessGroupFallback: Bool {
        lock.withLock { usedDefaultAccessGroupFallback }
    }

    private func preferredGroup() -> String? {
        lock.withLock { usedDefaultAccessGroupFallback ? nil : accessGroup }
    }

    private func markDefaultGroupFallback() {
        lock.withLock { usedDefaultAccessGroupFallback = true }
    }

    private func query(_ key: String, accessGroup group: String?) -> LegacyKeychainLookupQuery {
        LegacyKeychainLookupQuery(service: service, logicalKey: key, accessGroup: group)
    }

    func getSecret(key: String) throws -> String? {
        let initialGroup = preferredGroup()
        let firstOutcome = backend.copyMatching(query(key, accessGroup: initialGroup))
        let outcome: KeychainLookupOutcome
        if case .osError(errSecMissingEntitlement) = firstOutcome, initialGroup != nil {
            markDefaultGroupFallback()
            GoatCoreLog.warning("MobileCloudKeychainStorage read fell back to default access group after OSStatus=\(errSecMissingEntitlement)")
            outcome = backend.copyMatching(query(key, accessGroup: nil))
        } else {
            outcome = firstOutcome
        }
        switch outcome {
        case .notFound:
            return nil
        case .found(let data):
            guard let value = String(data: data, encoding: .utf8) else {
                throw MobileLoginError.keychainFailed(operation: "read", status: errSecDecode)
            }
            return value
        case .interactionNotAllowed:
            throw MobileLoginError.keychainLocked
        case .osError(let status):
            throw MobileLoginError.keychainFailed(operation: "read", status: status)
        }
    }

    func setSecret(key: String, value: String) throws {
        let data = Data(value.utf8)
        let initialGroup = preferredGroup()
        var status = backend.upsert(
            NativeKeychainWriteItem(
                service: service,
                logicalKey: key,
                valueData: data,
                accessGroup: initialGroup,
                accessibility: .whenUnlockedThisDeviceOnly
            )
        )
        if status == errSecMissingEntitlement, initialGroup != nil {
            markDefaultGroupFallback()
            GoatCoreLog.warning("MobileCloudKeychainStorage write fell back to default access group after OSStatus=\(errSecMissingEntitlement)")
            status = backend.upsert(
                NativeKeychainWriteItem(
                    service: service,
                    logicalKey: key,
                    valueData: data,
                    accessGroup: nil,
                    accessibility: .whenUnlockedThisDeviceOnly
                )
            )
        }
        guard status == errSecSuccess else {
            if status == errSecInteractionNotAllowed {
                throw MobileLoginError.keychainLocked
            }
            throw MobileLoginError.keychainFailed(operation: "write", status: status)
        }
    }

    func addSecretIfAbsent(key: String, valueData: Data) throws {
        let initialGroup = preferredGroup()
        var status = backend.addIfAbsent(
            NativeKeychainWriteItem(
                service: service,
                logicalKey: key,
                valueData: valueData,
                accessGroup: initialGroup,
                accessibility: .whenUnlockedThisDeviceOnly
            )
        )
        if status == errSecMissingEntitlement, initialGroup != nil {
            markDefaultGroupFallback()
            GoatCoreLog.warning("MobileCloudKeychainStorage add fell back to default access group after OSStatus=\(errSecMissingEntitlement)")
            status = backend.addIfAbsent(
                NativeKeychainWriteItem(
                    service: service,
                    logicalKey: key,
                    valueData: valueData,
                    accessGroup: nil,
                    accessibility: .whenUnlockedThisDeviceOnly
                )
            )
        }
        guard status == errSecSuccess || status == errSecDuplicateItem else {
            if status == errSecInteractionNotAllowed {
                throw MobileLoginError.keychainLocked
            }
            throw MobileLoginError.keychainFailed(operation: "write", status: status)
        }
    }

    func deleteSecret(key: String) throws {
        let hadFallback = isUsingDefaultAccessGroupFallback
        if let group = accessGroup, !hadFallback {
            let status = backend.delete(query(key, accessGroup: group))
            if status == errSecMissingEntitlement {
                markDefaultGroupFallback()
                try deleteFromDefaultGroup(key: key)
                return
            }
            guard status == errSecSuccess || status == errSecItemNotFound else {
                if status == errSecInteractionNotAllowed {
                    throw MobileLoginError.keychainLocked
                }
                throw MobileLoginError.keychainFailed(operation: "delete", status: status)
            }
            return
        }
        // When default-group fallback was active (or no explicit group was set), wipe the default group
        // and best-effort wipe the explicit group if present so sign-out never leaves an orphan entry.
        try deleteFromDefaultGroup(key: key)
        if let group = accessGroup {
            let explicitStatus = backend.delete(query(key, accessGroup: group))
            if explicitStatus != errSecSuccess
                && explicitStatus != errSecItemNotFound
                && explicitStatus != errSecMissingEntitlement {
                if explicitStatus == errSecInteractionNotAllowed {
                    throw MobileLoginError.keychainLocked
                }
                throw MobileLoginError.keychainFailed(operation: "delete", status: explicitStatus)
            }
        }
    }

    private func deleteFromDefaultGroup(key: String) throws {
        let status = backend.delete(query(key, accessGroup: nil))
        guard status == errSecSuccess || status == errSecItemNotFound else {
            if status == errSecInteractionNotAllowed {
                throw MobileLoginError.keychainLocked
            }
            throw MobileLoginError.keychainFailed(operation: "delete", status: status)
        }
    }
}

#if canImport(GoatClientCore)
import GoatClientCore

/// Storage for the native mobile flow. Separate from the RN service and the provisioned phone record.
final class MobileCloudVault: SecretStoreBridge, DpopSignerBridge, @unchecked Sendable {
    let accessGroup: String
    private let storage: MobileCloudKeychainStorage
    private let signingKey = "dpop-signing.v1"

    init(
        group: String,
        backend: any KeychainStorageBackend = SecurityFrameworkKeychainBackend()
    ) {
        accessGroup = group
        storage = MobileCloudKeychainStorage(group: group, backend: backend)
    }

    /// Direct mobile-session Keychain read preserving typed `MobileLoginError` diagnostics.
    func readMobileSecret(key: String) throws -> String? {
        try storage.getSecret(key: key)
    }

    /// Direct mobile-session Keychain write preserving typed `MobileLoginError` diagnostics.
    func writeMobileSecret(key: String, value: String) throws {
        try storage.setSecret(key: key, value: value)
    }

    /// Direct mobile-session Keychain delete preserving typed `MobileLoginError` diagnostics.
    func removeMobileSecret(key: String) throws {
        try storage.deleteSecret(key: key)
    }

    private static func mapSecretStoreError(_ error: MobileLoginError, fallback: String) -> FfiSecretStoreError {
        if case .keychainLocked = error {
            return .Locked(reason: error.errorDescription ?? fallback)
        }
        return .Storage(reason: error.errorDescription ?? fallback)
    }

    func getSecret(key: String) throws -> String? {
        do {
            return try storage.getSecret(key: key)
        } catch let error as MobileLoginError {
            throw Self.mapSecretStoreError(error, fallback: "Read failed")
        }
    }

    func setSecret(key: String, value: String) throws {
        do {
            try storage.setSecret(key: key, value: value)
        } catch let error as MobileLoginError {
            throw Self.mapSecretStoreError(error, fallback: "Write failed")
        }
    }

    func deleteSecret(key: String) throws {
        do {
            try storage.deleteSecret(key: key)
        } catch let error as MobileLoginError {
            throw Self.mapSecretStoreError(error, fallback: "Delete failed")
        }
    }

    private func signer() throws -> P256.Signing.PrivateKey {
        if try storage.getSecret(key: signingKey) == nil {
            let generated = P256.Signing.PrivateKey()
            try storage.addSecretIfAbsent(
                key: signingKey,
                valueData: generated.rawRepresentation.base64EncodedData()
            )
        }
        guard let encoded = try storage.getSecret(key: signingKey), let data = Data(base64Encoded: encoded) else {
            throw MobileLoginError.keychainFailed(operation: "read-signer", status: errSecDecode)
        }
        return try P256.Signing.PrivateKey(rawRepresentation: data)
    }

    func publicKeyJwk() throws -> FfiDpopPublicJwk {
        do {
            let data = try signer().publicKey.x963Representation
            return FfiDpopPublicJwk(kty: "EC", crv: "P-256",
                x: CloudMobileLogin.encoded(data[1..<33]), y: CloudMobileLogin.encoded(data.suffix(32)))
        } catch { throw FfiDpopSignerError.Unavailable(reason: "Signing key unavailable") }
    }

    func signEs256(signingInput: Data) throws -> Data {
        do { return try signer().signature(for: signingInput).rawRepresentation }
        catch { throw FfiDpopSignerError.SigningFailed(reason: "Signing failed") }
    }

    func manager() throws -> CloudAuthManagerHandle {
        var config = defaultCloudAuthConfig()
        let support = try FileManager.default.url(for: .applicationSupportDirectory, in: .userDomainMask,
                                                  appropriateFor: nil, create: true)
        let directory = support.appendingPathComponent("mobile-cloud-auth", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        config.stateDirPath = directory.path
        config.vaultNamespace = "goat.mobile.ios"
        return try CloudAuthManagerHandle(secretStore: self, dpopSigner: self, config: config)
    }
}
#endif
