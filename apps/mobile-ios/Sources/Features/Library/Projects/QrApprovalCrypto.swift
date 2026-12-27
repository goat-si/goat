import CryptoKit
import Foundation

/// Signs canonical QR approval transcripts (`MeshJoinApproveV1`, `PhoneBindSessionV1`, `TempWebGrantV1`)
/// with the phone's Ed25519 approval signing key. Never exposes raw private seeds to callers or logs.
public protocol QrApprovalSigningKeyProvider: Sendable {
    func publicKeyRaw32() throws -> Data
    func signTranscript(_ transcript: Data) throws -> Data
}

/// Keychain-backed Ed25519 approval signing key provider (`.whenUnlockedThisDeviceOnly`).
public final class KeychainQrApprovalSigningKeyProvider: QrApprovalSigningKeyProvider, @unchecked Sendable {
    private static let keyName = "goat.native.ios.approval-sign-key.v1"

    private let backend: any KeychainStorageBackend
    private let accessGroup: String?
    private let service: String
    private let lock = NSLock()
    private var cachedSeed: Data?

    public init(
        backend: any KeychainStorageBackend = SecurityFrameworkKeychainBackend(),
        accessGroup: String? = nil,
        service: String = LegacyExpoSecureStoreReader.defaultNativeService
    ) {
        self.backend = backend
        self.accessGroup = accessGroup
        self.service = service
    }

    public func publicKeyRaw32() throws -> Data {
        try loadOrCreatePrivateKey().publicKey.rawRepresentation
    }

    public func signTranscript(_ transcript: Data) throws -> Data {
        let key = try loadOrCreatePrivateKey()
        return try key.signature(for: transcript)
    }

    private func loadOrCreatePrivateKey() throws -> Curve25519.Signing.PrivateKey {
        if let seed = lock.withLock({ cachedSeed }),
           let key = try? Curve25519.Signing.PrivateKey(rawRepresentation: seed) {
            return key
        }
        let query = LegacyKeychainLookupQuery(service: service, logicalKey: Self.keyName, accessGroup: accessGroup)
        if case .found(let data) = backend.copyMatching(query),
           let key = try? Curve25519.Signing.PrivateKey(rawRepresentation: data) {
            lock.withLock { cachedSeed = data }
            return key
        }
        let fresh = Curve25519.Signing.PrivateKey()
        let seed = fresh.rawRepresentation
        let item = NativeKeychainWriteItem(
            service: service,
            logicalKey: Self.keyName,
            valueData: seed,
            accessGroup: accessGroup,
            accessibility: .whenUnlockedThisDeviceOnly
        )
        let status = backend.upsert(item)
        guard status == errSecSuccess else {
            throw QrApprovalServerError(
                status: 500,
                code: "keychain_write_failed",
                message: GoatL10n.sourceText("Could not persist biometric approval signing key to Keychain (OSStatus \(status)).")
            )
        }
        lock.withLock { cachedSeed = seed }
        return fresh
    }
}

/// Byte-for-byte compatible cryptographic transcripts matching `crates/goat2-host-mesh/src/qr_crypto.rs`
/// and `packages/shared/src/qrApproval.ts`.
public enum QrApprovalCrypto {
    public static func encodeBase64URL(_ data: Data) -> String {
        data.base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }

    public static func decodeBase64URL(_ raw: String) -> Data? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed.count % 4 != 1 else { return nil }
        var std = trimmed
            .replacingOccurrences(of: "-", with: "+")
            .replacingOccurrences(of: "_", with: "/")
        let rem = std.count % 4
        if rem > 0 { std.append(String(repeating: "=", count: 4 - rem)) }
        return Data(base64Encoded: std)
    }

    /// `base64url(SHA-256(signPub(32) || 0x00 || noisePub(32)))` — 43 chars.
    public static func devicePubKeyHashBase64URL(signPub: Data, noisePub: Data) -> String? {
        guard signPub.count == 32, noisePub.count == 32 else { return nil }
        var hasher = SHA256()
        hasher.update(data: signPub)
        hasher.update(data: Data([0x00]))
        hasher.update(data: noisePub)
        return encodeBase64URL(Data(hasher.finalize()))
    }

    public static func verifyPubKeyHash(
        signPubBase64URL: String,
        noisePubBase64URL: String,
        expectedHashBase64URL: String
    ) -> Bool {
        guard let signPub = decodeBase64URL(signPubBase64URL),
              let noisePub = decodeBase64URL(noisePubBase64URL),
              let computed = devicePubKeyHashBase64URL(signPub: signPub, noisePub: noisePub) else {
            return false
        }
        return computed == expectedHashBase64URL
    }

    /// Binds the approval key to one pairing. The host checks it over the bytes behind the six digits.
    static func phoneBindPairV1Transcript(noisePub: Data, sas: Data, signPub: Data) -> Data {
        Data("goat2-phone-bind-pair/v1\0".utf8) + noisePub + sas + signPub
    }

    public static func phoneBindSessionV1Transcript(
        meshID: String,
        phoneID: String,
        pairingGen: UInt64,
        noisePub: Data,
        signPub: Data
    ) -> Data {
        var out = Data("goat2-phone-bind-session/v1\0".utf8)
        appendLengthPrefixed(&out, meshID)
        appendLengthPrefixed(&out, phoneID)
        appendUInt64BE(&out, pairingGen)
        out.append(noisePub)
        out.append(signPub)
        return out
    }

    public static func meshJoinApproveV1Transcript(
        meshID: String,
        accountID: String,
        approverNodeID: String,
        requestID: String,
        joinChallenge: String,
        qrExpiresAtMs: UInt64,
        newDeviceSignPub: Data,
        newDeviceNoisePub: Data,
        hostFingerprint: String,
        verifyCode: String,
        approverPhoneID: String,
        approverSignPub: Data,
        approvedAtMs: UInt64
    ) -> Data {
        var out = Data("goat2-qr-mesh-join/v1\0".utf8)
        appendLengthPrefixed(&out, meshID)
        appendLengthPrefixed(&out, accountID)
        appendLengthPrefixed(&out, approverNodeID)
        appendLengthPrefixed(&out, requestID)
        appendLengthPrefixed(&out, joinChallenge)
        appendUInt64BE(&out, qrExpiresAtMs)
        out.append(newDeviceSignPub)
        out.append(newDeviceNoisePub)
        appendLengthPrefixed(&out, hostFingerprint)
        appendLengthPrefixed(&out, verifyCode)
        appendLengthPrefixed(&out, approverPhoneID)
        out.append(approverSignPub)
        appendUInt64BE(&out, approvedAtMs)
        return out
    }

    public static func tempWebGrantV1Transcript(
        accountID: String,
        meshID: String,
        targetNodeID: String,
        grantID: String,
        sessionID: String,
        nonce: String,
        origin: String,
        webSignPub: Data,
        webNoisePub: Data,
        issuedAtMs: UInt64,
        expiresAtMs: UInt64,
        idleTimeoutMs: UInt64,
        approverPhoneID: String,
        approverSignPub: Data
    ) -> Data {
        var out = Data("goat2-temp-web-grant/v1\0".utf8)
        appendLengthPrefixed(&out, accountID)
        appendLengthPrefixed(&out, meshID)
        appendLengthPrefixed(&out, targetNodeID)
        appendLengthPrefixed(&out, grantID)
        appendLengthPrefixed(&out, sessionID)
        appendLengthPrefixed(&out, nonce)
        appendLengthPrefixed(&out, origin)
        out.append(webSignPub)
        out.append(webNoisePub)
        appendLengthPrefixed(&out, QrApprovalScanCopy.tempWebSessionScope)
        appendUInt64BE(&out, issuedAtMs)
        appendUInt64BE(&out, expiresAtMs)
        appendUInt64BE(&out, idleTimeoutMs)
        appendLengthPrefixed(&out, approverPhoneID)
        out.append(approverSignPub)
        return out
    }

    private static func appendLengthPrefixed(_ out: inout Data, _ text: String) {
        let bytes = Data(text.utf8)
        var len = UInt32(bytes.count).bigEndian
        withUnsafeBytes(of: &len) { out.append(contentsOf: $0) }
        out.append(bytes)
    }

    private static func appendUInt64BE(_ out: inout Data, _ value: UInt64) {
        var be = value.bigEndian
        withUnsafeBytes(of: &be) { out.append(contentsOf: $0) }
    }
}
