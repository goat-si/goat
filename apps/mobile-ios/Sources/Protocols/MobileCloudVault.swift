#if canImport(GoatClientCore)
import Foundation
import CryptoKit
import Security
import GoatClientCore

/// Storage for the native mobile flow. Separate from the RN service and the provisioned phone record.
final class MobileCloudVault: SecretStoreBridge, DpopSignerBridge {
    let accessGroup: String
    private let backend = SecurityFrameworkKeychainBackend()
    private let service = "si.goat.native.mobile-cloud.v1"
    private let signingKey = "dpop-signing.v1"

    init(group: String) { accessGroup = group }

    private func query(_ key: String) -> LegacyKeychainLookupQuery {
        LegacyKeychainLookupQuery(service: service, logicalKey: key, accessGroup: accessGroup)
    }

    func getSecret(key: String) throws -> String? {
        switch backend.copyMatching(query(key)) {
        case .notFound: return nil
        case .found(let data):
            if let value = String(data: data, encoding: .utf8) { return value }
            fallthrough
        default: throw FfiSecretStoreError.Storage(reason: "Read failed")
        }
    }

    func setSecret(key: String, value: String) throws {
        let item = NativeKeychainWriteItem(service: service, logicalKey: key, valueData: Data(value.utf8),
                                           accessGroup: accessGroup, accessibility: .whenUnlockedThisDeviceOnly)
        guard backend.upsert(item) == errSecSuccess else { throw FfiSecretStoreError.Storage(reason: "Write failed") }
    }

    func deleteSecret(key: String) throws {
        let status = backend.delete(query(key))
        guard status == errSecSuccess || status == errSecItemNotFound else {
            throw FfiSecretStoreError.Storage(reason: "Delete failed")
        }
    }

    private func signer() throws -> P256.Signing.PrivateKey {
        if try getSecret(key: signingKey) == nil {
            let generated = P256.Signing.PrivateKey()
            let item = NativeKeychainWriteItem(service: service, logicalKey: signingKey,
                valueData: generated.rawRepresentation.base64EncodedData(), accessGroup: accessGroup,
                accessibility: .whenUnlockedThisDeviceOnly)
            let result = backend.addIfAbsent(item)
            guard result == errSecSuccess || result == errSecDuplicateItem else { throw MobileLoginError.refused }
        }
        guard let encoded = try getSecret(key: signingKey), let data = Data(base64Encoded: encoded) else {
            throw MobileLoginError.refused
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
