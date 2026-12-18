import Foundation

/// Strict schema validator matching `apps/mobile/src/connection/catalog-store.ts:48-54`
/// (`LocalCatalogMetadataEnvelope`, `schemaVersion == 2`) and
/// `packages/client-runtime/src/platform/storageDocument.ts:25-38,329-342`
/// (`ConnectionCatalogDocument`, `schemaVersion == 1`).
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
            return .failure(.decodingFailed(key: "catalog.meta.v2", description: "Envelope is not valid JSON object"))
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
        guard obj["targets"] is [Any],
              obj["profiles"] is [Any],
              obj["credentials"] is [Any],
              obj["remoteDpopTokens"] is [Any] else {
            return .failure(.decodingFailed(key: "catalog.v1", description: "Catalog document missing required arrays (targets/profiles/credentials/remoteDpopTokens)"))
        }
        return .success(())
    }

    static func exactInt(_ value: Any?) -> Int? {
        guard let num = value as? NSNumber else { return nil }
        if CFGetTypeID(num) == CFBooleanGetTypeID() { return nil }
        let d = num.doubleValue
        guard d.isFinite, floor(d) == d else { return nil }
        return num.intValue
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
