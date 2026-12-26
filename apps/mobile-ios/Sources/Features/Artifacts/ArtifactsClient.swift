import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Failures of an artifact call, classified via Rust `wire_classify_rpc_error_json` (`MIG-20`)
/// and RN artifact domain codes (`artifactsClient.ts`, `persistence/queryDenied.ts`).
public enum ArtifactsClientError: Error, Sendable, Equatable, LocalizedError {
    case notConnected
    case unavailable
    case badAnswer
    case denied(message: String?)
    case notFound(message: String?)
    case pinLimit(message: String?)
    case versionConflict(message: String?)
    case host(message: String)

    public var hostMessage: String? {
        let raw: String? = switch self {
        case .notConnected, .unavailable, .badAnswer: nil
        case .denied(let m), .notFound(let m), .pinLimit(let m), .versionConflict(let m): m
        case .host(let m): m
        }
        let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return trimmed.isEmpty ? nil : trimmed
    }

    public var errorDescription: String? { hostMessage }

    static func classify(_ error: any Error) -> ArtifactsClientError {
        if let known = error as? ArtifactsClientError { return known }
        let message = (error as? any LocalizedError)?.errorDescription ?? error.localizedDescription
        // The message is for people and follows the app's language. The codes and the Rust classifier read English.
        let raw = error.englishDescription, text = raw.lowercased()
        if ["pinned_version_limit_exceeded"].contains(where: { text.contains($0) }) { return .pinLimit(message: message) }
        if ["version_conflict"].contains(where: { text.contains($0) }) { return .versionConflict(message: message) }
        if ["not_found", "artifact_not_found", "not-found", "version_not_found"].contains(where: { text.contains($0) }) {
            return .notFound(message: message)
        }
        #if canImport(GoatClientCore)
        if let kind = classifyWireRPCErrorKind(rawMessage: raw) {
            if kind == "unauthorized" || kind == "forbidden" { return .denied(message: message) }
            if kind == "offline_or_disconnected" { return .notConnected }
        }
        #endif
        if deniedCodes.contains(where: { text.contains($0) }) { return .denied(message: message) }
        return .host(message: message)
    }

    #if canImport(GoatClientCore)
    static func classifyWireRPCErrorKind(rawMessage: String) -> String? {
        let payload: [String: Any] = ["schemaVersion": 1, "rawMessage": rawMessage]
        guard let data = try? JSONSerialization.data(withJSONObject: payload),
              let input = String(data: data, encoding: .utf8) else { return nil }
        let out = GoatClientCore.wireClassifyRpcErrorJson(inputJson: input)
        guard let outData = out.data(using: .utf8),
              let root = try? JSONSerialization.jsonObject(with: outData) as? [String: Any],
              (root["ok"] as? Bool) == true,
              let inner = root["data"] as? [String: Any] else { return nil }
        return inner["kind"] as? String
    }
    #endif

    static let deniedCodes = [
        "environmentauthorizationerror", "access_denied", "forbidden", "unauthorized", "unauthenticated",
        "authentication_required", "cli_unauthenticated", "cli-unauthenticated", "permission_denied", "not_authorized",
    ]
}

public protocol GoatArtifactsClientProtocol: Sendable {
    func listArtifacts(machineID: String) async throws -> [ArtifactRecord]
    func getArtifact(machineID: String, artifactID: String) async throws -> ArtifactDetail
    func readArtifactText(machineID: String, artifactID: String, version: Int) async throws -> ArtifactText
    func setArtifactPinned(machineID: String, artifactID: String, version: Int, pinned: Bool) async throws -> ArtifactDetail
    func renameArtifact(machineID: String, artifactID: String, title: String) async throws -> ArtifactDetail
    func setArtifactStarred(machineID: String, artifactID: String, starred: Bool) async throws -> ArtifactDetail
    func deleteArtifact(machineID: String, artifactID: String, expectedVersion: Int) async throws
    func restoreArtifact(machineID: String, artifactID: String, version: Int, expectedVersion: Int) async throws -> ArtifactWrite
    func createArtifact(machineID: String, title: String, kind: String, text: String, projectID: String?, threadID: String?) async throws -> ArtifactWrite
    func updateArtifact(machineID: String, artifactID: String, expectedVersion: Int, text: String) async throws -> ArtifactWrite
    /// The same writes with a key for the request: the host answers a repeated key again and never writes twice.
    func createArtifact(machineID: String, title: String, kind: String, text: String, projectID: String?, threadID: String?, requestKey: String) async throws -> ArtifactWrite
    func updateArtifact(machineID: String, artifactID: String, expectedVersion: Int, text: String, requestKey: String) async throws -> ArtifactWrite
    func promoteArtifact(machineID: String, threadID: String, path: String, title: String?, kind: String?) async throws -> ArtifactWrite
    func subscribeArtifactChanges(machineID: String) -> AsyncStream<ArtifactChangeEvent>
    func artifactCacheEpoch(machineID: String) -> UInt64
    func cachedArtifactsList(machineID: String) async -> (records: [ArtifactRecord], savedAt: Date)?
    func cachedArtifactDetail(machineID: String, artifactID: String) async -> (detail: ArtifactDetail, savedAt: Date)?
    func cachedArtifactText(
        machineID: String,
        artifactID: String,
        versionID: String,
        contentSha256: String
    ) async -> (text: String, savedAt: Date)?
    func cachedPinnedArtifactIDs(machineID: String, records: [ArtifactRecord]) async -> Set<String>
    func clearCachedArtifacts(machineID: String) async
    func removeCachedArtifact(machineID: String, artifactID: String) async
}

public extension GoatArtifactsClientProtocol {
    func createArtifact(machineID: String, title: String, kind: String, text: String, projectID: String? = nil, threadID: String? = nil) async throws -> ArtifactWrite {
        throw ArtifactsClientError.unavailable
    }
    func updateArtifact(machineID: String, artifactID: String, expectedVersion: Int, text: String) async throws -> ArtifactWrite {
        throw ArtifactsClientError.unavailable
    }
    func createArtifact(machineID: String, title: String, kind: String, text: String, projectID: String?, threadID: String?, requestKey: String) async throws -> ArtifactWrite {
        try await createArtifact(machineID: machineID, title: title, kind: kind, text: text, projectID: projectID, threadID: threadID)
    }
    func updateArtifact(machineID: String, artifactID: String, expectedVersion: Int, text: String, requestKey: String) async throws -> ArtifactWrite {
        try await updateArtifact(machineID: machineID, artifactID: artifactID, expectedVersion: expectedVersion, text: text)
    }
    func promoteArtifact(machineID: String, threadID: String, path: String, title: String? = nil, kind: String? = nil) async throws -> ArtifactWrite {
        throw ArtifactsClientError.unavailable
    }
    func subscribeArtifactChanges(machineID: String) -> AsyncStream<ArtifactChangeEvent> {
        AsyncStream { $0.finish() }
    }
    func artifactCacheEpoch(machineID: String) -> UInt64 { 0 }
    func cachedArtifactsList(machineID: String) async -> (records: [ArtifactRecord], savedAt: Date)? { nil }
    func cachedArtifactDetail(machineID: String, artifactID: String) async -> (detail: ArtifactDetail, savedAt: Date)? { nil }
    func cachedArtifactText(
        machineID: String,
        artifactID: String,
        versionID: String,
        contentSha256: String
    ) async -> (text: String, savedAt: Date)? { nil }
    func cachedPinnedArtifactIDs(machineID: String, records: [ArtifactRecord]) async -> Set<String> { [] }
    func clearCachedArtifacts(machineID: String) async {}
    func removeCachedArtifact(machineID: String, artifactID: String) async {}
}

public struct UnattachedArtifactsClient: GoatArtifactsClientProtocol {
    public init() {}
    public func listArtifacts(machineID: String) async throws -> [ArtifactRecord] { throw ArtifactsClientError.unavailable }
    public func getArtifact(machineID: String, artifactID: String) async throws -> ArtifactDetail { throw ArtifactsClientError.unavailable }
    public func readArtifactText(machineID: String, artifactID: String, version: Int) async throws -> ArtifactText { throw ArtifactsClientError.unavailable }
    public func setArtifactPinned(machineID: String, artifactID: String, version: Int, pinned: Bool) async throws -> ArtifactDetail { throw ArtifactsClientError.unavailable }
    public func renameArtifact(machineID: String, artifactID: String, title: String) async throws -> ArtifactDetail { throw ArtifactsClientError.unavailable }
    public func setArtifactStarred(machineID: String, artifactID: String, starred: Bool) async throws -> ArtifactDetail { throw ArtifactsClientError.unavailable }
    public func deleteArtifact(machineID: String, artifactID: String, expectedVersion: Int) async throws { throw ArtifactsClientError.unavailable }
    public func restoreArtifact(machineID: String, artifactID: String, version: Int, expectedVersion: Int) async throws -> ArtifactWrite { throw ArtifactsClientError.unavailable }
}
