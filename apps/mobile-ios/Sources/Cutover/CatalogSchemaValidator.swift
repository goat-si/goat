import Foundation

/// Strict schema validator matching `apps/mobile/src/connection/catalog-store.ts:48-54`
/// (`LocalCatalogMetadataEnvelope`, `schemaVersion == 2`),
/// `packages/client-runtime/src/platform/storageDocument.ts:19-38,281-342`
/// (`ConnectionCatalogDocument` / `ConnectionCatalogStorageDocument`, `schemaVersion == 1`),
/// `packages/goat2-client/runtime/connection/{model,catalog}.ts`, and `authorization/tokenStore.ts`.
public enum CatalogSchemaValidator {
    public struct ValidatedV2Envelope: Sendable, Equatable {
        public let credentialIDs: [String]
        public let remoteDpopEnvironmentIDs: [String]

        public init(credentialIDs: [String], remoteDpopEnvironmentIDs: [String]) {
            self.credentialIDs = credentialIDs
            self.remoteDpopEnvironmentIDs = remoteDpopEnvironmentIDs
        }
    }

    public static func validateV2Envelope(json raw: String) -> Result<ValidatedV2Envelope, LegacySecureStoreError> {
        guard let data = raw.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return .failure(.decodingFailed(key: "catalog.meta.v2", description: "Envelope is not a JSON object"))
        }
        guard exactInt(obj["schemaVersion"]) == 2 else {
            return .failure(.decodingFailed(key: "catalog.meta.v2", description: "Envelope requires schemaVersion == 2"))
        }
        guard let metadataDocRaw = obj["metadataDocumentRaw"] as? String else {
            return .failure(.decodingFailed(key: "catalog.meta.v2", description: "Missing metadataDocumentRaw string"))
        }
        if case .failure(let docErr) = validateV1CatalogDocument(json: metadataDocRaw) {
            return .failure(docErr)
        }
        guard let credIDs = exactStringArray(obj["credentialIds"]),
              let dpopIDs = exactStringArray(obj["remoteDpopEnvironmentIds"]) else {
            return .failure(.decodingFailed(key: "catalog.meta.v2", description: "Malformed credentialIds or remoteDpopEnvironmentIds"))
        }
        guard isValidLastSeenMap(obj["lastSeenByEnvironmentId"]) else {
            return .failure(.decodingFailed(key: "catalog.meta.v2", description: "Malformed lastSeenByEnvironmentId map"))
        }
        return .success(ValidatedV2Envelope(credentialIDs: credIDs, remoteDpopEnvironmentIDs: dpopIDs))
    }

    public static func validateV1CatalogDocument(json raw: String) -> Result<Void, LegacySecureStoreError> {
        guard let data = raw.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return .failure(.decodingFailed(key: "catalog.v1", description: "Catalog document is not a JSON object"))
        }
        guard exactInt(obj["schemaVersion"]) == 1 else {
            return .failure(.decodingFailed(key: "catalog.v1", description: "Catalog document requires exact schemaVersion == 1"))
        }
        guard let targets = obj["targets"] as? [Any], targets.allSatisfy(isValidPersistedTarget) else {
            return .failure(.decodingFailed(key: "catalog.v1", description: "Invalid targets array in catalog document"))
        }
        guard let profiles = obj["profiles"] as? [Any], profiles.allSatisfy(isValidConnectionProfile) else {
            return .failure(.decodingFailed(key: "catalog.v1", description: "Invalid profiles array in catalog document"))
        }
        guard let credentials = obj["credentials"] as? [Any], credentials.allSatisfy(isValidStoredCredential) else {
            return .failure(.decodingFailed(key: "catalog.v1", description: "Invalid credentials array in catalog document"))
        }
        guard let dpopTokens = obj["remoteDpopTokens"] as? [Any], dpopTokens.allSatisfy(isValidRemoteDpopToken) else {
            return .failure(.decodingFailed(key: "catalog.v1", description: "Invalid remoteDpopTokens array in catalog document"))
        }
        if let disabled = obj["disabledEnvironmentIds"], exactStringArray(disabled) == nil {
            return .failure(.decodingFailed(key: "catalog.v1", description: "Invalid disabledEnvironmentIds array"))
        }
        if let hubTargets = obj["hubProxyTargets"] {
            guard let arr = hubTargets as? [Any],
                  arr.allSatisfy({ entry in
                      guard let dict = entry as? [String: Any],
                            exactInt(dict["index"]) != nil,
                            let value = dict["value"] as? [String: Any],
                            value["_tag"] as? String == "HubProxyConnectionTarget" else { return false }
                      return isValidPersistedTarget(value)
                  }) else {
                return .failure(.decodingFailed(key: "catalog.v1", description: "Invalid hubProxyTargets entry"))
            }
        }
        if let hubProfiles = obj["hubProxyProfiles"] {
            guard let arr = hubProfiles as? [Any],
                  arr.allSatisfy({ entry in
                      guard let dict = entry as? [String: Any],
                            exactInt(dict["index"]) != nil,
                            let value = dict["value"] as? [String: Any],
                            value["_tag"] as? String == "HubProxyConnectionProfile" else { return false }
                      return isValidConnectionProfile(value)
                  }) else {
                return .failure(.decodingFailed(key: "catalog.v1", description: "Invalid hubProxyProfiles entry"))
            }
        }
        return .success(())
    }

    // MARK: - Element Validators

    private static func isValidPersistedTarget(_ element: Any) -> Bool {
        guard let obj = element as? [String: Any],
              let tag = obj["_tag"] as? String,
              let envID = obj["environmentId"] as? String, !envID.isEmpty,
              obj["label"] is String else {
            return false
        }
        switch tag {
        case "BearerConnectionTarget", "SshConnectionTarget", "HubProxyConnectionTarget":
            return obj["connectionId"] is String
        case "RelayConnectionTarget":
            return true
        case "Goat2PenConnectionTarget":
            guard obj["connectionId"] is String,
                  obj["nodeId"] is String,
                  obj["noisePub"] is String,
                  exactStringArray(obj["relays"]) != nil,
                  obj["phoneKeyRef"] is String else {
                return false
            }
            if let direct = obj["direct"], exactStringArray(direct) == nil {
                return false
            }
            return true
        default:
            return false
        }
    }

    private static func isValidConnectionProfile(_ element: Any) -> Bool {
        guard let obj = element as? [String: Any],
              let tag = obj["_tag"] as? String,
              obj["connectionId"] is String,
              let envID = obj["environmentId"] as? String, !envID.isEmpty,
              obj["label"] is String else {
            return false
        }
        switch tag {
        case "BearerConnectionProfile":
            return obj["httpBaseUrl"] is String && obj["wsBaseUrl"] is String
        case "SshConnectionProfile":
            return obj["target"] is [String: Any]
        case "HubProxyConnectionProfile":
            return obj["hubEnvironmentId"] is String
                && obj["hubConnectionId"] is String
                && obj["nodeId"] is String
        default:
            return false
        }
    }

    private static func isValidStoredCredential(_ element: Any) -> Bool {
        guard let obj = element as? [String: Any],
              obj["connectionId"] is String,
              let cred = obj["credential"] as? [String: Any],
              cred["_tag"] as? String == "BearerConnectionCredential",
              cred["token"] is String else {
            return false
        }
        if let grant = cred["sshPairingGrant"] {
            guard let grantObj = grant as? [String: Any],
                  grantObj["key"] is String,
                  exactStringArray(grantObj["scopes"]) != nil else {
                return false
            }
        }
        return true
    }

    private static func isValidRemoteDpopToken(_ element: Any) -> Bool {
        guard let obj = element as? [String: Any],
              let envID = obj["environmentId"] as? String, !envID.isEmpty,
              obj["label"] is String,
              obj["endpoint"] is [String: Any],
              obj["accessToken"] is String,
              isFiniteNonBoolNumber(obj["expiresAtEpochMs"]),
              obj["dpopThumbprint"] is String else {
            return false
        }
        if let accountID = obj["accountId"], !(accountID is String) {
            return false
        }
        return true
    }

    // MARK: - Primitive JSON Validators

    static func exactInt(_ value: Any?) -> Int? {
        guard let num = value as? NSNumber else { return nil }
        if CFGetTypeID(num) == CFBooleanGetTypeID() { return nil }
        let d = num.doubleValue
        guard d.isFinite, floor(d) == d else { return nil }
        return num.intValue
    }

    private static func isFiniteNonBoolNumber(_ value: Any?) -> Bool {
        guard let num = value as? NSNumber else { return false }
        if CFGetTypeID(num) == CFBooleanGetTypeID() { return false }
        return num.doubleValue.isFinite
    }

    static func exactStringArray(_ value: Any?) -> [String]? {
        guard let rawArray = value as? [Any] else { return nil }
        var out: [String] = []
        out.reserveCapacity(rawArray.count)
        for element in rawArray {
            guard let str = element as? String else { return nil }
            out.append(str)
        }
        return out
    }

    private static func isValidLastSeenMap(_ value: Any?) -> Bool {
        guard let dict = value as? [String: Any] else { return false }
        for (_, rawVal) in dict {
            guard let num = rawVal as? NSNumber else { return false }
            if CFGetTypeID(num) == CFBooleanGetTypeID() { return false }
            let d = num.doubleValue
            guard d.isFinite, d >= 0 else { return false }
        }
        return true
    }
}
