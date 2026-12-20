import Foundation

/// Failures of an artifact call, classified the way RN reads them (`artifactsClient.ts`,
/// `persistence/queryDenied.ts`, `ArtifactsBrowser.tsx:278-304,469-471,549`).
public enum ArtifactsClientError: Error, Sendable, Equatable, LocalizedError {
    /// No session with the machine (RN `ArtifactsLocalError("not_connected")`).
    case notConnected
    /// The session has no such method (RN `ArtifactsLocalError("unavailable")`).
    case unavailable
    /// The host answered something that is not the expected frame (RN `ArtifactsLocalError("bad_answer")`).
    case badAnswer
    /// The phone is not allowed to read artifacts here (RN `queryDenied`).
    case denied(message: String?)
    /// The artifact or version is gone (`not_found`, `artifact_not_found`, `version_not_found`).
    case notFound(message: String?)
    /// The host refused a pin past its cap (`pinned_version_limit_exceeded`).
    case pinLimit(message: String?)
    /// The artifact changed since it was read (`version_conflict`).
    case versionConflict(message: String?)
    /// Any other host failure, with the host's words.
    case host(message: String)

    /// RN `artifactsErrorMessage`: the host's text, or nil for local errors (the screen uses its own words).
    public var hostMessage: String? {
        let raw: String?
        switch self {
        case .notConnected, .unavailable, .badAnswer: raw = nil
        case .denied(let message), .notFound(let message), .pinLimit(let message), .versionConflict(let message):
            raw = message
        case .host(let message): raw = message
        }
        let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return trimmed.isEmpty ? nil : trimmed
    }

    public var errorDescription: String? { hostMessage }

    /// RN reads host codes anywhere in a failure (`queryFailureMatches`, `isPinLimitError`, the restore
    /// conflict check). A core error that is not already classified is matched by those codes.
    static func classify(_ error: any Error) -> ArtifactsClientError {
        if let known = error as? ArtifactsClientError { return known }
        let message = (error as? any LocalizedError)?.errorDescription ?? error.localizedDescription
        let text = message.lowercased()
        func has(_ codes: [String]) -> Bool { codes.contains { text.contains($0) } }
        if has(deniedCodes) { return .denied(message: message) }
        if has(["not_found", "artifact_not_found", "not-found", "version_not_found"]) { return .notFound(message: message) }
        if has(["pinned_version_limit_exceeded"]) { return .pinLimit(message: message) }
        if has(["version_conflict"]) { return .versionConflict(message: message) }
        return .host(message: message)
    }

    /// RN `queryDenied` codes (`persistence/queryDenied.ts`).
    static let deniedCodes = [
        "environmentauthorizationerror", "access_denied", "forbidden", "unauthorized", "unauthenticated",
        "authentication_required", "cli_unauthenticated", "cli-unauthenticated", "permission_denied", "not_authorized",
    ]
}

/// The artifact calls the Library needs, scoped to one machine. RN call sites: `goat2.artifactList`
/// (every page), `artifactGet`, `artifactReadText`, `artifactSetPinned`, `artifactRename`,
/// `artifactSetStarred`, `artifactDelete`, `artifactRestore` (`artifactsClient.ts:68-164`).
/// A core client opts in by conforming.
public protocol GoatArtifactsClientProtocol: Sendable {
    /// Every artifact on the machine (all list pages).
    func listArtifacts(machineID: String) async throws -> [ArtifactRecord]
    func getArtifact(machineID: String, artifactID: String) async throws -> ArtifactDetail
    func readArtifactText(machineID: String, artifactID: String, version: Int) async throws -> ArtifactText
    func setArtifactPinned(machineID: String, artifactID: String, version: Int, pinned: Bool) async throws -> ArtifactDetail
    func renameArtifact(machineID: String, artifactID: String, title: String) async throws -> ArtifactDetail
    func setArtifactStarred(machineID: String, artifactID: String, starred: Bool) async throws -> ArtifactDetail
    func deleteArtifact(machineID: String, artifactID: String, expectedVersion: Int) async throws
    func restoreArtifact(machineID: String, artifactID: String, version: Int, expectedVersion: Int) async throws -> ArtifactWrite
    func createArtifact(
        machineID: String,
        title: String,
        kind: String,
        text: String,
        projectID: String?,
        threadID: String?
    ) async throws -> ArtifactWrite
    func updateArtifact(
        machineID: String,
        artifactID: String,
        expectedVersion: Int,
        text: String
    ) async throws -> ArtifactWrite
    func promoteArtifact(
        machineID: String,
        threadID: String,
        path: String,
        title: String?,
        kind: String?
    ) async throws -> ArtifactWrite
    func subscribeArtifactChanges(machineID: String) -> AsyncStream<ArtifactChangeEvent>
    func artifactCacheEpoch(machineID: String) -> UInt64
}

public extension GoatArtifactsClientProtocol {
    func createArtifact(
        machineID: String,
        title: String,
        kind: String,
        text: String,
        projectID: String? = nil,
        threadID: String? = nil
    ) async throws -> ArtifactWrite {
        _ = (machineID, title, kind, text, projectID, threadID)
        throw ArtifactsClientError.unavailable
    }

    func updateArtifact(
        machineID: String,
        artifactID: String,
        expectedVersion: Int,
        text: String
    ) async throws -> ArtifactWrite {
        _ = (machineID, artifactID, expectedVersion, text)
        throw ArtifactsClientError.unavailable
    }

    func promoteArtifact(
        machineID: String,
        threadID: String,
        path: String,
        title: String? = nil,
        kind: String? = nil
    ) async throws -> ArtifactWrite {
        _ = (machineID, threadID, path, title, kind)
        throw ArtifactsClientError.unavailable
    }

    func subscribeArtifactChanges(machineID: String) -> AsyncStream<ArtifactChangeEvent> {
        _ = machineID
        return AsyncStream { $0.finish() }
    }

    func artifactCacheEpoch(machineID: String) -> UInt64 {
        _ = machineID
        return 0
    }
}

/// Artifact calls for a core client that has none: every call fails as RN's missing method does
/// (`artifactsClient.ts:60-62`), so a connected machine shows "Could not load artifacts".
public struct UnattachedArtifactsClient: GoatArtifactsClientProtocol {
    public init() {}

    public func listArtifacts(machineID: String) async throws -> [ArtifactRecord] {
        throw ArtifactsClientError.unavailable
    }

    public func getArtifact(machineID: String, artifactID: String) async throws -> ArtifactDetail {
        throw ArtifactsClientError.unavailable
    }

    public func readArtifactText(machineID: String, artifactID: String, version: Int) async throws -> ArtifactText {
        throw ArtifactsClientError.unavailable
    }

    public func setArtifactPinned(machineID: String, artifactID: String, version: Int, pinned: Bool) async throws -> ArtifactDetail {
        throw ArtifactsClientError.unavailable
    }

    public func renameArtifact(machineID: String, artifactID: String, title: String) async throws -> ArtifactDetail {
        throw ArtifactsClientError.unavailable
    }

    public func setArtifactStarred(machineID: String, artifactID: String, starred: Bool) async throws -> ArtifactDetail {
        throw ArtifactsClientError.unavailable
    }

    public func deleteArtifact(machineID: String, artifactID: String, expectedVersion: Int) async throws {
        throw ArtifactsClientError.unavailable
    }

    public func restoreArtifact(machineID: String, artifactID: String, version: Int, expectedVersion: Int) async throws -> ArtifactWrite {
        throw ArtifactsClientError.unavailable
    }
}
