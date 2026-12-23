import Foundation

/// A text file with what a later save needs. The version is missing when the host did not read the whole file.
public struct GoatEditableFile: Sendable, Equatable {
    public let contents: String
    public let truncated: Bool
    public let version: String?
    public let textFormat: WorkspaceFileTextFormat?

    public init(contents: String, truncated: Bool = false, version: String? = nil, textFormat: WorkspaceFileTextFormat? = nil) {
        self.contents = contents
        self.truncated = truncated
        self.version = version
        self.textFormat = textFormat
    }

    /// The host writes back only UTF-8 with one kind of line ending (write_file.rs encode).
    public var canBeSaved: Bool {
        guard !truncated, version != nil, let textFormat else { return false }
        return textFormat.encoding == "utf-8" && ["lf", "crlf", "cr"].contains(textFormat.lineEnding)
    }
}

/// The host's refusal of a file read or save, with its reason (FileFailure, crates/goat2-host-assets file_io.rs).
public struct GoatFileRefusal: Error, LocalizedError, Sendable, Equatable {
    public let reason: String
    public let message: String

    public init(reason: String, message: String) {
        self.reason = reason
        self.message = message
    }

    public var errorDescription: String? { message }
    public var isBinary: Bool { reason == "binary_file" }
}

/// Files calls that need more than GoatCoreClientProtocol carries. A scope names the machine, thread and folder.
public protocol GoatWorkspaceFilesClientProtocol: Sendable {
    /// The folder and project of a scope as far as this phone knows them, without asking the computer.
    func workspacePlace(scope: FilesScope) async -> GoatWorkspacePlace
    func readTextFile(scope: FilesScope, path: String) async throws -> GoatEditableFile
    /// Saves only while the file still has the expected version. Without one the file is written whatever is there.
    /// Answers with the new version.
    func saveTextFile(
        scope: FilesScope, path: String, contents: String, expectedVersion: String?, textFormat: WorkspaceFileTextFormat?
    ) async throws -> String?
    func searchFileContents(scope: FilesScope, query: String, limit: Int) async throws -> WorkspaceSearchContentsSnapshot
    func workspaceGitStatus(scope: FilesScope) async throws -> WorkspaceGitStatusSnapshot
}

public struct GoatWorkspacePlace: Sendable, Equatable {
    public var folder: String?
    public var projectID: String?

    public init(folder: String? = nil, projectID: String? = nil) {
        self.folder = folder
        self.projectID = projectID
    }
}

extension LiveGoatCoreClient: GoatWorkspaceFilesClientProtocol {
    public func workspacePlace(scope: FilesScope) async -> GoatWorkspacePlace {
        guard let target = workspaceWatchTarget(scope) else { return GoatWorkspacePlace(folder: scope.cwd, projectID: scope.projectId) }
        let machine = target.machine?.nodeID ?? target.environmentID
        let thread = target.threadID.flatMap { raw in
            let id = HostScopedThreadID.format(environmentID: machine, threadID: raw)
            return frames.liveThreads().first { $0.id == id }
        }
        return GoatWorkspacePlace(folder: target.cwd, projectID: scope.projectId ?? thread?.projectID)
    }

    /// A save carries up to 1 MB, which a slow connection does not finish in the default time.
    private static let fileSaveTimeoutMs: UInt64 = 60_000

    private func requireWorkspaceTarget(_ scope: FilesScope) throws -> WorkspaceWatchTarget {
        guard let target = workspaceWatchTarget(scope) else {
            throw GoatCoreError.rpcFailure(message: FilesL10n.text("This workspace isn't available right now.", ko: "지금은 이 작업 공간을 사용할 수 없어요."))
        }
        return target
    }

    private func performFileRPC(
        _ method: String, target: WorkspaceWatchTarget, fields: [String: Any], timeoutMs: UInt64 = LiveGoatCoreClient.defaultRpcTimeoutMs
    ) async throws -> [String: Any] {
        var payload = fields
        payload["cwd"] = target.cwd
        if let threadID = target.threadID { payload["threadId"] = threadID }
        if let machine = target.machine { payload["machine"] = machine.wireObject }
        do {
            let raw = try await performCanonicalRPCWithStructuredError(
                environmentID: target.environmentID, method: method, paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
                clientRequestID: UUID().uuidString, timeoutMs: timeoutMs
            )
            return LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        } catch let refusal as LiveStructuredRPCError {
            throw GoatFileRefusal(reason: refusal.reason, message: refusal.message)
        }
    }

    public func readTextFile(scope: FilesScope, path: String) async throws -> GoatEditableFile {
        guard let target = workspaceWatchTarget(scope) else {
            // The folder is not known yet. The plain read asks with what there is, and nothing can be saved.
            let file = try await loadFileContent(scope: scope, path: path)
            return GoatEditableFile(contents: file.contents, truncated: file.truncated)
        }
        let root = try await performFileRPC("workspace_read_file", target: target, fields: ["relativePath": path])
        let file = (root["workspaceFile"] as? [String: Any]) ?? root
        let format = (file["textFormat"] as? [String: Any]).flatMap { raw -> WorkspaceFileTextFormat? in
            guard let encoding = raw["encoding"] as? String, let lineEnding = raw["lineEnding"] as? String else { return nil }
            return WorkspaceFileTextFormat(encoding: encoding, bom: (raw["bom"] as? Bool) ?? false, lineEnding: lineEnding)
        }
        return GoatEditableFile(
            contents: (file["contents"] as? String) ?? (file["content"] as? String) ?? (file["text"] as? String) ?? "",
            truncated: (file["truncated"] as? Bool) ?? false,
            version: (file["version"] as? String).flatMap { $0.isEmpty ? nil : $0 },
            textFormat: format
        )
    }

    public func saveTextFile(
        scope: FilesScope, path: String, contents: String, expectedVersion: String?, textFormat: WorkspaceFileTextFormat?
    ) async throws -> String? {
        let target = try requireWorkspaceTarget(scope)
        // The host picks the folder to write in by the thread, never by the path it is sent.
        guard target.threadID != nil else {
            throw GoatCoreError.rpcFailure(message: FilesL10n.text("Files can be edited only in a thread.", ko: "파일은 스레드 안에서만 편집할 수 있어요."))
        }
        var fields: [String: Any] = ["relativePath": path, "contents": contents]
        if let expectedVersion { fields["expectedVersion"] = expectedVersion }
        if let textFormat { fields["textFormat"] = textFormat.wireObject() }
        let root = try await performFileRPC("workspace_write_file", target: target, fields: fields, timeoutMs: Self.fileSaveTimeoutMs)
        let written = (root["workspaceFileWritten"] as? [String: Any]) ?? root
        return written["version"] as? String
    }

    public func searchFileContents(scope: FilesScope, query: String, limit: Int) async throws -> WorkspaceSearchContentsSnapshot {
        let target = try requireWorkspaceTarget(scope)
        return try await searchWorkspaceContents(
            environmentID: target.machine?.nodeID ?? target.environmentID, cwd: target.cwd, query: query, limit: limit,
            threadID: target.threadID
        )
    }

    public func workspaceGitStatus(scope: FilesScope) async throws -> WorkspaceGitStatusSnapshot {
        let target = try requireWorkspaceTarget(scope)
        return try await loadWorkspaceGitStatus(
            environmentID: target.machine?.nodeID ?? target.environmentID, cwd: target.cwd, threadID: target.threadID
        )
    }
}

extension GoatCoreClientForwarding {
    private func workspaceFilesClient(_ operation: String) async throws -> any GoatWorkspaceFilesClientProtocol {
        guard let client = try await forwardingTarget(operation: operation) as? any GoatWorkspaceFilesClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: operation)
        }
        return client
    }

    public func workspacePlace(scope: FilesScope) async -> GoatWorkspacePlace {
        await (try? workspaceFilesClient("reading the workspace"))?.workspacePlace(scope: scope)
            ?? GoatWorkspacePlace(folder: scope.cwd, projectID: scope.projectId)
    }

    public func readTextFile(scope: FilesScope, path: String) async throws -> GoatEditableFile {
        let target = try await forwardingTarget(operation: "reading a file")
        if let client = target as? any GoatWorkspaceFilesClientProtocol { return try await client.readTextFile(scope: scope, path: path) }
        let file = try await target.loadFileContent(scope: scope, path: path)
        return GoatEditableFile(contents: file.contents, truncated: file.truncated)
    }

    public func saveTextFile(
        scope: FilesScope, path: String, contents: String, expectedVersion: String?, textFormat: WorkspaceFileTextFormat?
    ) async throws -> String? {
        try await workspaceFilesClient("saving a file")
            .saveTextFile(scope: scope, path: path, contents: contents, expectedVersion: expectedVersion, textFormat: textFormat)
    }

    public func searchFileContents(scope: FilesScope, query: String, limit: Int) async throws -> WorkspaceSearchContentsSnapshot {
        try await workspaceFilesClient("searching file contents").searchFileContents(scope: scope, query: query, limit: limit)
    }

    public func workspaceGitStatus(scope: FilesScope) async throws -> WorkspaceGitStatusSnapshot {
        try await workspaceFilesClient("reading Git status").workspaceGitStatus(scope: scope)
    }
}

extension CutoverGatedGoatCoreClient: GoatWorkspaceFilesClientProtocol {}
extension DeferredLiveGoatCoreClient: GoatWorkspaceFilesClientProtocol {}
