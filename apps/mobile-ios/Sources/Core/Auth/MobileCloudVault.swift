import Foundation
import CryptoKit
import Security

/// P-256 public JWK coordinates produced by `MobileCloudDpopSigner` (matching Rust `FfiDpopPublicJwk`).
struct MobileCloudDpopPublicJWK: Equatable, Sendable {
    let kty: String
    let crv: String
    let x: String
    let y: String
}

/// Network and lifecycle state vocabulary accepted by Rust `PenPairingService::update_account_room_network_state`.
enum CloudRoomNetworkState: String, CaseIterable, Equatable, Sendable {
    case wifi
    case cellular
    case offline
    case background
    case foreground
}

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

    private func markDefaultGroupFallback(_ operation: String) {
        lock.withLock { usedDefaultAccessGroupFallback = true }
        GoatCoreLog.warning("MobileCloudKeychainStorage \(operation) fell back to default access group after OSStatus=\(errSecMissingEntitlement)")
    }

    private func query(_ key: String, accessGroup group: String?) -> LegacyKeychainLookupQuery {
        LegacyKeychainLookupQuery(service: service, logicalKey: key, accessGroup: group)
    }

    private func writeItem(key: String, data: Data, accessGroup group: String?) -> NativeKeychainWriteItem {
        NativeKeychainWriteItem(
            service: service,
            logicalKey: key,
            valueData: data,
            accessGroup: group,
            accessibility: .whenUnlockedThisDeviceOnly
        )
    }

    private func throwForStatus(_ status: OSStatus, operation: String) throws {
        if status == errSecInteractionNotAllowed {
            throw MobileLoginError.keychainLocked
        }
        throw MobileLoginError.keychainFailed(operation: operation, status: status)
    }

    private func writeWithFallback(
        operation: String,
        accepted: Set<OSStatus>,
        _ perform: (String?) -> OSStatus
    ) throws {
        let initialGroup = preferredGroup()
        var status = perform(initialGroup)
        if status == errSecMissingEntitlement, initialGroup != nil {
            markDefaultGroupFallback(operation)
            status = perform(nil)
        }
        guard accepted.contains(status) else {
            try throwForStatus(status, operation: operation)
            return
        }
    }

    func getSecret(key: String) throws -> String? {
        let initialGroup = preferredGroup()
        var outcome = backend.copyMatching(query(key, accessGroup: initialGroup))
        if case .osError(errSecMissingEntitlement) = outcome, initialGroup != nil {
            markDefaultGroupFallback("read")
            outcome = backend.copyMatching(query(key, accessGroup: nil))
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
        try writeWithFallback(operation: "write", accepted: [errSecSuccess]) { group in
            backend.upsert(writeItem(key: key, data: data, accessGroup: group))
        }
    }

    func addSecretIfAbsent(key: String, valueData: Data) throws {
        try writeWithFallback(operation: "write", accepted: [errSecSuccess, errSecDuplicateItem]) { group in
            backend.addIfAbsent(writeItem(key: key, data: valueData, accessGroup: group))
        }
    }

    func deleteSecret(key: String) throws {
        if let group = accessGroup {
            let explicitStatus = backend.delete(query(key, accessGroup: group))
            if explicitStatus == errSecMissingEntitlement {
                lock.withLock { usedDefaultAccessGroupFallback = true }
            } else if explicitStatus != errSecSuccess && explicitStatus != errSecItemNotFound {
                try throwForStatus(explicitStatus, operation: "delete")
            }
        }
        // Always sweep the default access group so sign-out never leaves an orphan
        // written under a prior fallback build even after entitlements change.
        let status = backend.delete(query(key, accessGroup: nil))
        guard status == errSecSuccess || status == errSecItemNotFound else {
            try throwForStatus(status, operation: "delete")
            return
        }
    }
}

/// Platform CryptoKit P-256 ES256 signer backing Rust `DpopSignerBridge` (`dpop_signer_ffi.rs`).
/// Kept outside `#if canImport(GoatClientCore)` so JWK coordinate formatting, 64-byte IEEE P1363
/// signature verification, Keychain persistence, and locked-device failure are unit-tested in SwiftPM.
struct MobileCloudDpopSigner: Sendable {
    static let defaultSigningKey = "dpop-signing.v1"

    let storage: MobileCloudKeychainStorage
    let signingKey: String

    init(storage: MobileCloudKeychainStorage, signingKey: String = MobileCloudDpopSigner.defaultSigningKey) {
        self.storage = storage
        self.signingKey = signingKey
    }

    private func loadOrCreateKey() throws -> P256.Signing.PrivateKey {
        if try storage.getSecret(key: signingKey) == nil {
            let generated = P256.Signing.PrivateKey()
            try storage.addSecretIfAbsent(
                key: signingKey,
                valueData: generated.rawRepresentation.base64EncodedData()
            )
        }
        guard let encoded = try storage.getSecret(key: signingKey),
              let data = Data(base64Encoded: encoded) else {
            throw MobileLoginError.keychainFailed(operation: "read-signer", status: errSecDecode)
        }
        return try P256.Signing.PrivateKey(rawRepresentation: data)
    }

    func publicKeyJWK() throws -> MobileCloudDpopPublicJWK {
        let x963 = try loadOrCreateKey().publicKey.x963Representation
        return MobileCloudDpopPublicJWK(
            kty: "EC",
            crv: "P-256",
            x: CloudMobileLogin.encoded(x963[1..<33]),
            y: CloudMobileLogin.encoded(x963.suffix(32))
        )
    }

    func signES256(signingInput: Data) throws -> Data {
        try loadOrCreateKey().signature(for: signingInput).rawRepresentation
    }
}

#if canImport(GoatClientCore)
import GoatClientCore

/// Storage and Rust `CloudAuthManagerHandle` + `DpopSignerBridge` bridge for the native mobile flow.
/// Separate from the RN service and the provisioned phone record.
final class MobileCloudVault: SecretStoreBridge, DpopSignerBridge, @unchecked Sendable {
    let accessGroup: String
    private let storage: MobileCloudKeychainStorage
    private let dpopSigner: MobileCloudDpopSigner
    private let stateDirLock = NSLock()
    private var cachedStateDirPath: String?

    init(
        group: String,
        backend: any KeychainStorageBackend = SecurityFrameworkKeychainBackend()
    ) {
        accessGroup = group
        let keychain = MobileCloudKeychainStorage(group: group, backend: backend)
        storage = keychain
        dpopSigner = MobileCloudDpopSigner(storage: keychain)
    }

    func readMobileSecret(key: String) throws -> String? {
        try storage.getSecret(key: key)
    }

    func writeMobileSecret(key: String, value: String) throws {
        try storage.setSecret(key: key, value: value)
    }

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

    func publicKeyJwk() throws -> FfiDpopPublicJwk {
        do {
            let jwk = try dpopSigner.publicKeyJWK()
            return FfiDpopPublicJwk(kty: jwk.kty, crv: jwk.crv, x: jwk.x, y: jwk.y)
        } catch MobileLoginError.keychainLocked {
            throw FfiDpopSignerError.Locked(reason: "Device is locked")
        } catch {
            throw FfiDpopSignerError.Unavailable(reason: "Signing key unavailable")
        }
    }

    func signEs256(signingInput: Data) throws -> Data {
        do {
            return try dpopSigner.signES256(signingInput: signingInput)
        } catch MobileLoginError.keychainLocked {
            throw FfiDpopSignerError.Locked(reason: "Device is locked")
        } catch {
            throw FfiDpopSignerError.SigningFailed(reason: "Signing failed")
        }
    }

    private func resolveStateDirPath() throws -> String {
        if let existing = stateDirLock.withLock({ cachedStateDirPath }) {
            return existing
        }
        let support = try FileManager.default.url(
            for: .applicationSupportDirectory,
            in: .userDomainMask,
            appropriateFor: nil,
            create: true
        )
        let directory = support.appendingPathComponent("mobile-cloud-auth", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let path = directory.path
        stateDirLock.withLock { cachedStateDirPath = path }
        return path
    }

    /// Constructs a Rust `CloudAuthManagerHandle` bound to `self` without retaining a cycle.
    func manager() throws -> CloudAuthManagerHandle {
        var config = defaultCloudAuthConfig()
        config.stateDirPath = try resolveStateDirPath()
        config.vaultNamespace = "goat.mobile.ios"
        return try CloudAuthManagerHandle(secretStore: self, dpopSigner: self, config: config)
    }

    func verifyOAuthCallback(
        callbackURL: String,
        expectedRedirectURI: String,
        expectedState: String
    ) throws -> String {
        try manager()
            .verifyOauthCallback(
                callbackUrl: callbackURL,
                expectedRedirectUri: expectedRedirectURI,
                expectedState: expectedState
            )
            .code()
    }

    func dpopPublicKeyThumbprint() throws -> String {
        try manager().publicKeyThumbprint()
    }

    func recordDpopNonce(targetURL: String, nonce: String) throws -> String {
        try manager().recordDpopNonce(targetUrl: targetURL, nonce: nonce)
    }

    func mintDpopProof(
        httpMethod: String,
        targetURL: String,
        nonce: String?,
        issuedAtSecs: UInt64,
        bindAccessToken: Bool
    ) throws -> FfiDpopProofResult {
        try manager().mintDpopProof(
            httpMethod: httpMethod,
            targetUrl: targetURL,
            nonce: nonce,
            issuedAtSecs: issuedAtSecs,
            bindAccessToken: bindAccessToken
        )
    }

    func signOutCloudAuth() throws {
        try manager().signOut()
    }
}
#endif
