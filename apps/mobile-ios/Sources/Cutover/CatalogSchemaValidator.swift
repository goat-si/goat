import Foundation

/// Strict schema validator matching `apps/mobile/src/connection/catalog-store.ts:48-54`
/// (`LocalCatalogMetadataEnvelope`, `schemaVersion == 2`),
/// `packages/client-runtime/src/platform/storageDocument.ts:19-38,281-342`
/// (`ConnectionCatalogDocument` / `ConnectionCatalogStorageDocument`, `schemaVersion == 1`),
/// `packages/contracts/src/{baseSchemas,desktopSshTarget,relay,connectionCatalog}.ts`,
/// `packages/goat2-client/runtime/connection/{model,catalog}.ts`,
/// `packages/client-runtime/src/connection/pullRequestRoutingPermissions.ts`, and `authorization/tokenStore.ts`.
public enum CatalogSchemaValidator {
    public struct ValidatedV2Envelope: Sendable, Equatable {
        public let credentialIDs: [String]
        public let remoteDpopEnvironmentIDs: [String]
        public let environmentIDs: [String]

        public init(
            credentialIDs: [String],
            remoteDpopEnvironmentIDs: [String],
            environmentIDs: [String] = []
        ) {
            self.credentialIDs = credentialIDs
            self.remoteDpopEnvironmentIDs = remoteDpopEnvironmentIDs
            self.environmentIDs = environmentIDs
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
        var envIDs = extractEnvironmentIDs(fromV1CatalogJSON: metadataDocRaw)
        envIDs.append(contentsOf: dpopIDs)
        if let lastSeen = obj["lastSeenByEnvironmentId"] as? [String: Any] {
            envIDs.append(contentsOf: lastSeen.keys)
        }
        return .success(ValidatedV2Envelope(
            credentialIDs: credIDs,
            remoteDpopEnvironmentIDs: dpopIDs,
            environmentIDs: uniqueNonBlank(envIDs)
        ))
    }

    public static func validateV1CatalogDocument(json raw: String) -> Result<Void, LegacySecureStoreError> {
        guard let data = raw.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return .failure(.decodingFailed(key: "catalog.v1", description: "Catalog document is not a JSON object"))
        }
        guard exactInt(obj["schemaVersion"]) == 1 else {
            return .failure(.decodingFailed(key: "catalog.v1", description: "Catalog document requires exact schemaVersion == 1"))
        }
        if let hubValue = obj["hub"] {
            guard let hubObj = hubValue as? [String: Any],
                  isNonBlankString(hubObj["environmentId"]) else {
                return .failure(.decodingFailed(key: "catalog.v1", description: "Invalid hub object in catalog document"))
            }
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
        if let permissions = obj["githubRoutingPermissions"] {
            guard let arr = permissions as? [Any], arr.allSatisfy(isValidPullRequestRoutingPermission) else {
                return .failure(.decodingFailed(key: "catalog.v1", description: "Invalid githubRoutingPermissions array"))
            }
        }
        if let disabled = obj["disabledEnvironmentIds"] {
            guard let arr = disabled as? [Any], arr.allSatisfy(isNonBlankString) else {
                return .failure(.decodingFailed(key: "catalog.v1", description: "Invalid disabledEnvironmentIds array"))
            }
        }
        if let hubTargets = obj["hubProxyTargets"] {
            guard let arr = hubTargets as? [Any],
                  arr.allSatisfy({ entry in
                      guard let dict = entry as? [String: Any],
                            isFiniteNonBoolNumber(dict["index"]),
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
                            isFiniteNonBoolNumber(dict["index"]),
                            let value = dict["value"] as? [String: Any],
                            value["_tag"] as? String == "HubProxyConnectionProfile" else { return false }
                      return isValidConnectionProfile(value)
                  }) else {
                return .failure(.decodingFailed(key: "catalog.v1", description: "Invalid hubProxyProfiles entry"))
            }
        }
        return .success(())
    }

    /// Extracts unique non-blank `environmentId` values from a validated v1 catalog document
    /// for discovering optional per-environment offline approval outbox DEKs.
    public static func extractEnvironmentIDs(fromV1CatalogJSON raw: String) -> [String] {
        guard let data = raw.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return []
        }
        var envIDs: [String] = []
        if let hub = obj["hub"] as? [String: Any], let id = hub["environmentId"] as? String {
            envIDs.append(id)
        }
        for key in ["targets", "profiles", "remoteDpopTokens"] {
            if let arr = obj[key] as? [[String: Any]] {
                for item in arr {
                    if let id = item["environmentId"] as? String {
                        envIDs.append(id)
                    }
                }
            }
        }
        return uniqueNonBlank(envIDs)
    }

    /// Validates a legacy `goat.connections` v0 JSON blob (array or object) and extracts any environment IDs.
    public static func extractEnvironmentIDs(fromLegacyConnectionsV0JSON raw: String) -> Result<[String], LegacySecureStoreError> {
        guard let data = raw.data(using: .utf8),
              let json = try? JSONSerialization.jsonObject(with: data) else {
            return .failure(.decodingFailed(key: "connections.v0", description: "Legacy connections v0 is not valid JSON"))
        }
        var envIDs: [String] = []
        if let arr = json as? [Any] {
            for entry in arr {
                if let str = entry as? String {
                    envIDs.append(str)
                } else if let dict = entry as? [String: Any] {
                    if let id = (dict["environmentId"] as? String) ?? (dict["id"] as? String) {
                        envIDs.append(id)
                    }
                }
            }
            return .success(uniqueNonBlank(envIDs))
        }
        if let dict = json as? [String: Any] {
            if let arr = dict["connections"] as? [[String: Any]] {
                for item in arr {
                    if let id = (item["environmentId"] as? String) ?? (item["id"] as? String) {
                        envIDs.append(id)
                    }
                }
            }
            return .success(uniqueNonBlank(envIDs))
        }
        return .failure(.decodingFailed(key: "connections.v0", description: "Legacy connections v0 must be a JSON array or object"))
    }

    private static func uniqueNonBlank(_ values: [String]) -> [String] {
        var seen: Set<String> = []
        var out: [String] = []
        for raw in values {
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty, seen.insert(trimmed).inserted else { continue }
            out.append(trimmed)
        }
        return out
    }

    // MARK: - Element & Nested Contract Validators

    private static func isValidPersistedTarget(_ element: Any) -> Bool {
        guard let obj = element as? [String: Any],
              let tag = obj["_tag"] as? String,
              isNonBlankString(obj["environmentId"]),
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
              isNonBlankString(obj["environmentId"]),
              obj["label"] is String else {
            return false
        }
        switch tag {
        case "BearerConnectionProfile":
            guard obj["httpBaseUrl"] is String, obj["wsBaseUrl"] is String else { return false }
            if let learned = obj["learned"] {
                guard exactBool(learned) == true else { return false }
            }
            if let auth = obj["authorization"] {
                guard auth as? String == "t3-connect" else { return false }
            }
            if let network = obj["network"] {
                guard network as? String == "tailscale" else { return false }
            }
            return true

        case "SshConnectionProfile":
            guard isValidDesktopSshTarget(obj["target"]) else { return false }
            if let addedBy = obj["addedBy"] {
                guard isValidConnectionAddedBy(addedBy) else { return false }
            }
            return true

        case "HubProxyConnectionProfile":
            guard isNonBlankString(obj["hubEnvironmentId"]),
                  obj["hubConnectionId"] is String,
                  obj["nodeId"] is String else {
                return false
            }
            if let hubLabel = obj["hubLabel"], !(hubLabel is String) {
                return false
            }
            return true

        default:
            return false
        }
    }

    private static func isValidDesktopSshTarget(_ value: Any?) -> Bool {
        guard let obj = value as? [String: Any],
              obj["alias"] is String,
              obj["hostname"] is String,
              let usernameVal = obj["username"],
              let portVal = obj["port"] else {
            return false
        }
        let validUsername = (usernameVal is NSNull) || (usernameVal is String)
        let validPort = (portVal is NSNull) || isFiniteNonBoolNumber(portVal)
        return validUsername && validPort
    }

    private static func isValidConnectionAddedBy(_ value: Any?) -> Bool {
        guard let obj = value as? [String: Any],
              obj["kind"] as? String == "agent",
              obj["at"] is String else {
            return false
        }
        if let threadId = obj["threadId"], !isNonBlankString(threadId) {
            return false
        }
        if let client = obj["client"], !isNonBlankString(client) {
            return false
        }
        return true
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
              isNonBlankString(obj["environmentId"]),
              obj["label"] is String,
              isValidRelayManagedEndpoint(obj["endpoint"]),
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

    private static func isValidRelayManagedEndpoint(_ value: Any?) -> Bool {
        guard let obj = value as? [String: Any],
              isNonBlankString(obj["httpBaseUrl"]),
              isNonBlankString(obj["wsBaseUrl"]),
              let providerKind = obj["providerKind"] as? String else {
            return false
        }
        return providerKind == "manual"
            || providerKind == "cloudflare_tunnel"
            || providerKind == "goat_relay"
    }

    private static func isValidPullRequestRoutingPermission(_ element: Any) -> Bool {
        guard let obj = element as? [String: Any],
              isNonBlankString(obj["environmentId"]),
              obj["connectionKey"] is String,
              let permission = obj["permission"] as? String else {
            return false
        }
        return permission == "off" || permission == "read" || permission == "read-write"
    }

    // MARK: - Primitive JSON Validators

    static func exactInt(_ value: Any?) -> Int? {
        guard let num = value as? NSNumber else { return nil }
        if CFGetTypeID(num) == CFBooleanGetTypeID() { return nil }
        let d = num.doubleValue
        guard d.isFinite, floor(d) == d else { return nil }
        return num.intValue
    }

    private static func exactBool(_ value: Any?) -> Bool? {
        guard let num = value as? NSNumber, CFGetTypeID(num) == CFBooleanGetTypeID() else {
            return nil
        }
        return num.boolValue
    }

    private static func isFiniteNonBoolNumber(_ value: Any?) -> Bool {
        guard let num = value as? NSNumber else { return false }
        if CFGetTypeID(num) == CFBooleanGetTypeID() { return false }
        return num.doubleValue.isFinite
    }

    private static func isNonBlankString(_ value: Any?) -> Bool {
        guard let str = value as? String else { return false }
        return !str.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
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
