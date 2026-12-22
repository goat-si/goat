import Foundation

/// Both sides of one file, for showing the unchanged lines around a hunk (DiffFileContents).
public struct ThreadDiffFileContents: Sendable, Equatable {
    public let oldContents: String
    public let newContents: String

    public init(oldContents: String, newContents: String) {
        self.oldContents = oldContents
        self.newContents = newContents
    }
}

/// The host no longer serves this diff range, or the file moved on. Reading the diff again fixes it.
public struct ThreadDiffStaleError: Error, LocalizedError, Sendable, Equatable {
    public init() {}
    public var errorDescription: String? { ThreadReviewHunkL10n.contextStale() }
}

/// Thread diff reads beyond loadThreadReview: the staged changes and whole file contents.
public protocol GoatThreadReviewDiffClientProtocol: Sendable {
    /// The changes in the index, or only those of one file. Nil when nothing there is staged.
    func loadStagedReviewSection(thread: GoatThreadRef, onlyPath: String?) async throws -> ThreadReviewSectionPayload?

    /// from and to are the refs the host gave with the section, the only ranges it answers for.
    func loadThreadDiffFileContents(
        thread: GoatThreadRef, from: String, to: String, oldPath: String, newPath: String, changeType: ThreadDiffChangeType
    ) async throws -> ThreadDiffFileContents
}

extension LiveGoatCoreClient: GoatThreadReviewDiffClientProtocol {
    static let stagedReviewSectionID = "staged"
    /// The same cap loadThreadReview puts on one patch request.
    private static let stagedPatchFileCap = 50

    private func performThreadDiffRPC(
        _ method: String, context: GitThreadContext, payload: [String: Any]
    ) async throws -> [String: Any] {
        var wire = payload
        wire["threadId"] = context.rawThreadID
        if let machine = context.remoteMachine { wire["machine"] = machine.wireObject }
        let raw = try await performCanonicalRPC(
            environmentID: context.transportEnvID,
            method: method,
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(wire)
        )
        return LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
    }

    public func loadStagedReviewSection(thread: GoatThreadRef, onlyPath: String?) async throws -> ThreadReviewSectionPayload? {
        let context = try resolveGitThreadContext(thread)
        // Equal reads share one request, and an earlier one may predate the last change to the index.
        // The refresh flag asks the client for a request of its own. The host ignores it.
        let root = try await performThreadDiffRPC(
            "vcs_diff", context: context, payload: ["scope": "staged", "refresh": true]
        )
        guard let diff = root["diff"] as? [String: Any] else {
            throw GoatCoreError.rpcFailure(message: "The host returned no staged diff.")
        }
        // A failed read also arrives as a list without files, so the state decides. A folder without git stages nothing.
        let state = (diff["state"] as? String) ?? "ready"
        if state == "not_repository" { return nil }
        guard state == "ready" else {
            throw GoatCoreError.rpcFailure(
                message: (diff["message"] as? String) ?? ThreadReviewHunkL10n.stagedUnavailable()
            )
        }
        let listIsCut = (diff["truncated"] as? Bool) == true
        var files: [ThreadReviewFileStat] = ((diff["files"] as? [[String: Any]]) ?? []).compactMap { dict in
            guard let path = (dict["path"] as? String) ?? (dict["newPath"] as? String), !path.isEmpty else { return nil }
            return ThreadReviewFileStat(
                path: path, additions: (dict["additions"] as? Int) ?? 0, deletions: (dict["deletions"] as? Int) ?? 0
            )
        }
        if let onlyPath {
            files.removeAll { $0.path != onlyPath }
            guard !files.isEmpty || !listIsCut else {
                throw GoatCoreError.rpcFailure(message: ThreadReviewHunkL10n.stagedTooLarge())
            }
        }
        guard !files.isEmpty else { return nil }
        guard let from = diff["from"] as? String, let to = diff["to"] as? String else {
            throw GoatCoreError.rpcFailure(message: "The host returned a staged diff without its range.")
        }
        let patchRoot = try await performThreadDiffRPC("vcs_patch", context: context, payload: [
            "from": from, "to": to, "paths": Array(files.prefix(Self.stagedPatchFileCap).map(\.path)), "refresh": true,
        ])
        let patch = (patchRoot["patch"] as? [String: Any]) ?? patchRoot
        guard let text = patch["patch"] as? String else {
            throw GoatCoreError.rpcFailure(message: "The host returned no staged patch.")
        }
        return ThreadReviewSectionPayload(
            id: Self.stagedReviewSectionID,
            kind: .staged,
            title: ThreadReviewHunkL10n.stagedTitle(),
            diff: text,
            diffHash: diff["diffHash"] as? String,
            files: files,
            truncated: (listIsCut && onlyPath == nil) || (patch["truncated"] as? Bool) == true
                || files.count > Self.stagedPatchFileCap,
            baseRef: from,
            headRef: to
        )
    }

    public func loadThreadDiffFileContents(
        thread: GoatThreadRef, from: String, to: String, oldPath: String, newPath: String, changeType: ThreadDiffChangeType
    ) async throws -> ThreadDiffFileContents {
        let context = try resolveGitThreadContext(thread)
        let root = try await performThreadDiffRPC("vcs_diff_file_contents", context: context, payload: [
            "from": from, "to": to, "oldPath": oldPath, "newPath": newPath, "changeType": changeType.rawValue,
        ])
        guard let contents = root["contents"] as? [String: Any],
              let old = contents["oldContents"] as? String, let new = contents["newContents"] as? String else {
            throw GoatCoreError.rpcFailure(message: "The host returned no file contents.")
        }
        return ThreadDiffFileContents(oldContents: old, newContents: new)
    }
}

extension CutoverGatedGoatCoreClient: GoatThreadReviewDiffClientProtocol {
    public func loadStagedReviewSection(thread: GoatThreadRef, onlyPath: String?) async throws -> ThreadReviewSectionPayload? {
        try await gated("loading staged changes") { underlying in
            guard let client = underlying as? any GoatThreadReviewDiffClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "loadStagedReviewSection")
            }
            return try await client.loadStagedReviewSection(thread: thread, onlyPath: onlyPath)
        }
    }

    public func loadThreadDiffFileContents(
        thread: GoatThreadRef, from: String, to: String, oldPath: String, newPath: String, changeType: ThreadDiffChangeType
    ) async throws -> ThreadDiffFileContents {
        try await gated("loading diff context") { underlying in
            guard let client = underlying as? any GoatThreadReviewDiffClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "loadThreadDiffFileContents")
            }
            return try await client.loadThreadDiffFileContents(
                thread: thread, from: from, to: to, oldPath: oldPath, newPath: newPath, changeType: changeType
            )
        }
    }
}

extension DeferredLiveGoatCoreClient: GoatThreadReviewDiffClientProtocol {
    private func threadReviewDiffClient(_ operation: String) throws -> any GoatThreadReviewDiffClientProtocol {
        guard let client = resolveForPenPairing() as? any GoatThreadReviewDiffClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: operation)
        }
        return client
    }

    func loadStagedReviewSection(thread: GoatThreadRef, onlyPath: String?) async throws -> ThreadReviewSectionPayload? {
        try await threadReviewDiffClient("loadStagedReviewSection").loadStagedReviewSection(thread: thread, onlyPath: onlyPath)
    }

    func loadThreadDiffFileContents(
        thread: GoatThreadRef, from: String, to: String, oldPath: String, newPath: String, changeType: ThreadDiffChangeType
    ) async throws -> ThreadDiffFileContents {
        try await threadReviewDiffClient("loadThreadDiffFileContents").loadThreadDiffFileContents(
            thread: thread, from: from, to: to, oldPath: oldPath, newPath: newPath, changeType: changeType
        )
    }
}
