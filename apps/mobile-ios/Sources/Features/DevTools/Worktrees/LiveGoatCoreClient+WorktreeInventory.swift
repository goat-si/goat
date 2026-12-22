import Foundation

/// Live `list_worktrees` and `get_thread_workspace_status` RPC bindings (`U-P1-4`).
extension LiveGoatCoreClient: GoatWorktreeInventoryClientProtocol {
    private static let worktreePathMaxUTF16 = 4096

    public func listWorktrees(
        environmentID: String? = nil,
        repo: String? = nil
    ) async throws -> WorktreeInventorySnapshot {
        let envID = try resolveEnvironmentID(explicit: environmentID?.isEmpty == false ? environmentID : nil)
        var payload: [String: Any] = [:]
        if let repo = repo?.trimmingCharacters(in: .whitespacesAndNewlines), !repo.isEmpty {
            guard repo.utf16.count <= Self.worktreePathMaxUTF16 else {
                throw GoatCoreError.rpcFailure(message: "Repository path exceeds maximum length for list_worktrees.")
            }
            payload["repo"] = repo
        }
        let raw = try await performCanonicalRPC(
            environmentID: envID,
            method: "list_worktrees",
            paramsJSON: payload.isEmpty ? "{}" : LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let invObj = (root["worktreeInventory"] as? [String: Any]) ?? root
        let worktrees = ((invObj["worktrees"] as? [[String: Any]]) ?? []).compactMap(Self.parseWorktreeRow)
        let snapshots = ((invObj["snapshots"] as? [[String: Any]]) ?? []).compactMap(Self.parseWorktreeSnapshotRow)
        let truncated = (invObj["truncated"] as? Bool) ?? false
        return WorktreeInventorySnapshot(worktrees: worktrees, snapshots: snapshots, truncated: truncated)
    }

    public func getThreadWorkspaceStatus(threadID: String) async throws -> ThreadWorkspaceStatusSnapshot {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        guard !target.wireThreadID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Thread ID cannot be empty for get_thread_workspace_status.")
        }
        var payload: [String: Any] = ["threadId": target.wireThreadID]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "get_thread_workspace_status",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        let root = LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:]
        let statusObj = (root["threadWorkspaceStatus"] as? [String: Any]) ?? root
        let rawState = (statusObj["state"] as? String) ?? "none"
        let snapshot = (statusObj["snapshot"] as? [String: Any]).flatMap(Self.parseWorktreeSnapshotRow)
        return ThreadWorkspaceStatusSnapshot(
            threadID: (statusObj["threadId"] as? String) ?? target.wireThreadID,
            state: ThreadWorkspaceStateKind(wire: rawState),
            worktreePath: statusObj["worktreePath"] as? String,
            branch: statusObj["branch"] as? String,
            snapshot: snapshot,
            setupIncomplete: (statusObj["setupIncomplete"] as? Bool) ?? false,
            recreatable: (statusObj["recreatable"] as? Bool) ?? false
        )
    }

    private static func parseWorktreeRow(_ obj: [String: Any]) -> WorktreeInventoryItem? {
        guard let path = obj["path"] as? String, !path.isEmpty else { return nil }
        let threads: [WorktreeInventoryThreadRef] = ((obj["threads"] as? [[String: Any]]) ?? []).compactMap { item in
            guard let id = item["threadId"] as? String, !id.isEmpty else { return nil }
            return WorktreeInventoryThreadRef(
                threadID: id,
                title: (item["title"] as? String) ?? id,
                status: (item["status"] as? String) ?? "idle",
                archived: (item["archived"] as? Bool) ?? false,
                busy: (item["busy"] as? Bool) ?? false
            )
        }
        let cleanup = (obj["cleanup"] as? [String: Any]).map { plan in
            WorktreeCleanupPlan(
                planned: (plan["planned"] as? Bool) ?? false,
                reason: (plan["reason"] as? String) ?? ""
            )
        }
        let artifacts = (obj["buildArtifacts"] as? [String: Any]).map { art in
            WorktreeBuildArtifactsSummary(
                folders: (art["folders"] as? [String]) ?? [],
                bytes: LiveGoatCoreClientProjections.uint64Value(art["bytes"]),
                dsymCount: UInt32(clamping: LiveGoatCoreClientProjections.uint64Value(art["dsymCount"]) ?? 0)
            )
        }
        return WorktreeInventoryItem(
            path: path,
            repository: (obj["repository"] as? String) ?? "",
            branch: obj["branch"] as? String,
            isMain: (obj["main"] as? Bool) ?? false,
            isMissing: (obj["missing"] as? Bool) ?? false,
            isManaged: (obj["managed"] as? Bool) ?? true,
            threads: threads,
            dirtyCount: LiveGoatCoreClientProjections.uint64Value(obj["dirtyCount"]),
            aheadCount: LiveGoatCoreClientProjections.uint64Value(obj["aheadCount"]),
            projectID: obj["projectId"] as? String,
            sizeBytes: LiveGoatCoreClientProjections.uint64Value(obj["sizeBytes"]),
            lastUsedAt: obj["lastUsedAt"] as? String,
            cleanup: cleanup,
            buildArtifacts: artifacts
        )
    }

    private static func parseWorktreeSnapshotRow(_ obj: [String: Any]) -> WorktreeSnapshotItem? {
        guard let threadID = obj["threadId"] as? String, !threadID.isEmpty,
              let worktreePath = obj["worktreePath"] as? String, !worktreePath.isEmpty else {
            return nil
        }
        return WorktreeSnapshotItem(
            threadID: threadID,
            worktreePath: worktreePath,
            branch: obj["branch"] as? String,
            baseRef: obj["baseRef"] as? String,
            headSHA: (obj["headSha"] as? String) ?? "",
            snapshotSHA: (obj["snapshotSha"] as? String) ?? "",
            snapshotRef: (obj["snapshotRef"] as? String) ?? "",
            createdAt: (obj["createdAt"] as? String) ?? "",
            reason: (obj["reason"] as? String) ?? "",
            restoredAt: obj["restoredAt"] as? String
        )
    }
}

extension CutoverGatedGoatCoreClient: GoatWorktreeInventoryClientProtocol {
    public func listWorktrees(environmentID: String?, repo: String?) async throws -> WorktreeInventorySnapshot {
        try await gated("loading worktree inventory") { underlying in
            guard let client = underlying as? any GoatWorktreeInventoryClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "listWorktrees")
            }
            return try await client.listWorktrees(environmentID: environmentID, repo: repo)
        }
    }

    public func getThreadWorkspaceStatus(threadID: String) async throws -> ThreadWorkspaceStatusSnapshot {
        try await gated("loading thread workspace status") { underlying in
            guard let client = underlying as? any GoatWorktreeInventoryClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: "getThreadWorkspaceStatus")
            }
            return try await client.getThreadWorkspaceStatus(threadID: threadID)
        }
    }
}

extension DeferredLiveGoatCoreClient: GoatWorktreeInventoryClientProtocol {
    public func listWorktrees(environmentID: String?, repo: String?) async throws -> WorktreeInventorySnapshot {
        guard let client = resolveForPenPairing() as? any GoatWorktreeInventoryClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "listWorktrees")
        }
        return try await client.listWorktrees(environmentID: environmentID, repo: repo)
    }

    public func getThreadWorkspaceStatus(threadID: String) async throws -> ThreadWorkspaceStatusSnapshot {
        guard let client = resolveForPenPairing() as? any GoatWorktreeInventoryClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: "getThreadWorkspaceStatus")
        }
        return try await client.getThreadWorkspaceStatus(threadID: threadID)
    }
}
