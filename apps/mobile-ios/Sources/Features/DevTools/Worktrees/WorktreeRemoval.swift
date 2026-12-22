import Foundation

// MARK: - Models (remove_worktree, crates/goat2-contracts/src/subscribe/client_frame_machines.rs:259-300)

/// Which worktree to remove. The host accepts exactly one of a path and a thread.
public enum WorktreeRemovalTarget: Sendable, Equatable, Hashable {
    case path(String)
    case thread(String)
}

/// The machine whose worktrees a thread's sheet may list.
public enum WorktreeHost: Sendable, Equatable {
    /// The phone talks to this machine itself, so its worktrees can be listed and removed by path.
    case direct(environmentID: String)
    /// Another machine relays the thread. list_worktrees names no machine, so it would answer for the relay.
    case relayed(machineName: String)
}

public struct WorktreeRemovalOutcome: Sendable, Equatable {
    public let removed: Bool
    public let branch: String?
    public let notes: [String]
    public let recoverablePath: String?

    public init(removed: Bool, branch: String?, notes: [String], recoverablePath: String?) {
        self.removed = removed
        self.branch = branch
        self.notes = notes
        self.recoverablePath = recoverablePath
    }
}

/// The host's refusal, with the reason it gave (WEB/worktreeInventory.ts:10).
public struct WorktreeRemovalRefusal: Error, LocalizedError, Sendable, Equatable {
    public enum Reason: String, Sendable, Equatable, CaseIterable {
        case busy
        case mainCheckout = "main_checkout"
        case projectFolder = "project_folder"
        case unsavedWork = "unsaved_work"
        case inUse = "in_use"
        case notAWorktree = "not_a_worktree"
        case defaultBranch = "default_branch"
        case unavailable = "not_available"
        case other
    }

    public let reason: Reason
    public let message: String

    public init(reason: Reason, message: String) {
        self.reason = reason
        self.message = message
    }

    public var errorDescription: String? { WorktreeInventoryL10n.refusal(reason) ?? message }
}

/// A removal the person still has to confirm. It keeps the machine its row was listed from.
public struct WorktreePendingRemoval: Sendable, Equatable, Identifiable {
    public var id: String { "\(path)|\(force)" }
    public let target: WorktreeRemovalTarget
    public let environmentID: String?
    public let path: String
    public let item: WorktreeInventoryItem?
    public let force: Bool

    public init(
        target: WorktreeRemovalTarget, environmentID: String?, path: String, item: WorktreeInventoryItem?, force: Bool = false
    ) {
        self.target = target
        self.environmentID = environmentID
        self.path = path
        self.item = item
        self.force = force
    }

    var forced: WorktreePendingRemoval {
        WorktreePendingRemoval(target: target, environmentID: environmentID, path: path, item: item, force: true)
    }
}

// MARK: - Client seam

public protocol GoatWorktreeRemovalClientProtocol: Sendable {
    func worktreeHost(environmentID: String?, threadID: String?) async throws -> WorktreeHost
    func removeWorktree(
        environmentID: String?, target: WorktreeRemovalTarget, force: Bool
    ) async throws -> WorktreeRemovalOutcome
}

extension LiveGoatCoreClient: GoatWorktreeRemovalClientProtocol {
    /// Removing a worktree snapshots it first, which can take longer than the default timeout.
    static let worktreeRemovalTimeoutMs: UInt64 = 120_000

    public func worktreeHost(environmentID: String?, threadID: String?) async throws -> WorktreeHost {
        let explicit = environmentID?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let thread = threadID?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !thread.isEmpty {
            let target = try resolveReadPageTarget(threadID: thread, machineID: explicit.isEmpty ? nil : explicit)
            if target.remoteMachineWire != nil {
                return .relayed(machineName: target.remoteMachineName ?? target.logicalEnvironmentID)
            }
            return .direct(environmentID: target.transportEnvironmentID)
        }
        guard !explicit.isEmpty else { throw GoatCoreError.environmentOffline(environmentID: "none") }
        let panel = try resolvePanelTransport(for: explicit)
        if let remote = panel.remoteMachine { return .relayed(machineName: remote.name) }
        return .direct(environmentID: panel.transportEnvironmentID)
    }

    public func removeWorktree(
        environmentID: String?, target: WorktreeRemovalTarget, force: Bool
    ) async throws -> WorktreeRemovalOutcome {
        var payload: [String: Any] = [:]
        let transportEnvID: String
        switch target {
        case .path(let raw):
            let path = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !path.isEmpty, path.utf16.count <= 4096 else {
                throw GoatCoreError.rpcFailure(message: "remove_worktree requires a path of at most 4096 characters.")
            }
            // A path means nothing without its machine: never fall back to the active one.
            guard case .direct(let envID) = try await worktreeHost(environmentID: environmentID, threadID: nil) else {
                throw WorktreeRemovalRefusal(reason: .unavailable, message: WorktreeInventoryL10n.relayedPathRefused())
            }
            transportEnvID = envID
            payload["path"] = path
        case .thread(let threadID):
            let resolved = try resolveReadPageTarget(threadID: threadID, machineID: environmentID)
            guard !resolved.wireThreadID.isEmpty else {
                throw GoatCoreError.rpcFailure(message: "remove_worktree requires a thread.")
            }
            transportEnvID = resolved.transportEnvironmentID
            payload["threadId"] = resolved.wireThreadID
            if let machine = resolved.remoteMachineWire { payload["machine"] = machine }
        }
        if force { payload["force"] = true }

        let raw: String?
        do {
            raw = try await performCanonicalRPCWithStructuredError(
                environmentID: transportEnvID,
                method: "remove_worktree",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
                clientRequestID: UUID().uuidString,
                timeoutMs: Self.worktreeRemovalTimeoutMs
            )
        } catch let error as LiveStructuredRPCError {
            throw WorktreeRemovalRefusal(
                reason: WorktreeRemovalRefusal.Reason(rawValue: error.reason) ?? .other,
                message: error.message
            )
        }
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        guard let result = root["worktreeRemoval"] as? [String: Any], let removed = result["removed"] as? Bool else {
            throw GoatCoreError.rpcFailure(message: "The host returned no worktree removal result.")
        }
        return WorktreeRemovalOutcome(
            removed: removed,
            branch: result["branch"] as? String,
            notes: (result["notes"] as? [String]) ?? [],
            recoverablePath: result["recoverablePath"] as? String
        )
    }
}

extension CutoverGatedGoatCoreClient: GoatWorktreeRemovalClientProtocol {
    public func worktreeHost(environmentID: String?, threadID: String?) async throws -> WorktreeHost {
        try await gated("resolving the worktree machine") { underlying in
            guard let client = underlying as? any GoatWorktreeRemovalClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "worktreeHost")
            }
            return try await client.worktreeHost(environmentID: environmentID, threadID: threadID)
        }
    }

    public func removeWorktree(
        environmentID: String?, target: WorktreeRemovalTarget, force: Bool
    ) async throws -> WorktreeRemovalOutcome {
        try await gated("removing worktree") { underlying in
            guard let client = underlying as? any GoatWorktreeRemovalClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "removeWorktree")
            }
            return try await client.removeWorktree(environmentID: environmentID, target: target, force: force)
        }
    }
}

extension DeferredLiveGoatCoreClient: GoatWorktreeRemovalClientProtocol {
    private func worktreeRemovalClient(_ operation: String) throws -> any GoatWorktreeRemovalClientProtocol {
        guard let client = resolveForPenPairing() as? any GoatWorktreeRemovalClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: operation)
        }
        return client
    }

    func worktreeHost(environmentID: String?, threadID: String?) async throws -> WorktreeHost {
        try await worktreeRemovalClient("worktreeHost").worktreeHost(environmentID: environmentID, threadID: threadID)
    }

    func removeWorktree(
        environmentID: String?, target: WorktreeRemovalTarget, force: Bool
    ) async throws -> WorktreeRemovalOutcome {
        try await worktreeRemovalClient("removeWorktree")
            .removeWorktree(environmentID: environmentID, target: target, force: force)
    }
}
