import Foundation

/// Live PAR-07 Thread Worktree, Goal & Queue Control RPCs (`GoatThreadOpsControlClientProtocol`).
extension LiveGoatCoreClient: GoatThreadOpsControlClientProtocol {
    private func performThreadControlRPC(
        threadID: String,
        method: String,
        fields: [String: Any]
    ) async throws -> (wireThreadID: String, root: [String: Any]) {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        var payload = fields
        payload["threadId"] = target.wireThreadID
        if let machine = target.remoteMachineWire { payload["machine"] = machine }
        let raw = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: method,
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        return (target.wireThreadID, LiveGoatCoreClientProjections.parseJSONObject(raw) ?? [:])
    }

    public func controlThreadGoal(threadID: String, action: ThreadGoalControlAction) async throws -> ThreadGoalControlResult {
        let (_, root) = try await performThreadControlRPC(threadID: threadID, method: "goal_control", fields: ["action": action.rawValue])
        let resultObj = (root["goalControl"] as? [String: Any]) ?? root
        let cleared = (resultObj["cleared"] as? Bool) ?? (action == .clear)
        let goal = (resultObj["goal"] as? [String: Any]).map { obj in
            ThreadProviderGoalSnapshot(
                objective: (obj["objective"] as? String) ?? "",
                status: (obj["status"] as? String) ?? action.rawValue,
                tokensUsed: LiveGoatCoreClientProjections.uint64Value(obj["tokensUsed"]),
                tokenBudget: LiveGoatCoreClientProjections.uint64Value(obj["tokenBudget"]),
                timeUsedSeconds: LiveGoatCoreClientProjections.uint64Value(obj["timeUsedSeconds"]),
                checks: LiveGoatCoreClientProjections.uint64Value(obj["checks"]),
                lastCheck: obj["lastCheck"] as? String
            )
        }
        return ThreadGoalControlResult(goal: goal, cleared: cleared)
    }

    public func controlThreadPersistence(
        threadID: String,
        action: ThreadPersistenceControlAction,
        expectedRunID: String
    ) async throws -> ThreadPersistenceControlResult {
        let trimmedRunID = expectedRunID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedRunID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Expected run ID cannot be empty for persistence_control.")
        }
        let (wireID, root) = try await performThreadControlRPC(
            threadID: threadID, method: "persistence_control",
            fields: ["action": action.rawValue, "expectedRunId": trimmedRunID]
        )
        return ThreadPersistenceControlResult(
            threadID: (root["threadId"] as? String) ?? wireID,
            runID: (root["runId"] as? String) ?? trimmedRunID,
            accepted: (root["accepted"] as? Bool) ?? true,
            deduped: (root["deduped"] as? Bool) ?? false
        )
    }

    public func mergeBackThread(
        threadID: String,
        targetThreadID: String,
        runID: String? = nil
    ) async throws -> ThreadMergeBackResult {
        let trimmedTarget = Self.unwrapWireThreadID(targetThreadID)
        guard !trimmedTarget.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Target thread ID cannot be empty for merge_back.")
        }
        var fields: [String: Any] = ["targetThreadId": trimmedTarget]
        if let runID = runID?.trimmingCharacters(in: .whitespacesAndNewlines), !runID.isEmpty { fields["runId"] = runID }
        let (wireID, root) = try await performThreadControlRPC(threadID: threadID, method: "merge_back", fields: fields)
        return ThreadMergeBackResult(
            threadID: (root["threadId"] as? String) ?? wireID,
            targetThreadID: trimmedTarget,
            runID: (root["runId"] as? String) ?? runID,
            accepted: (root["accepted"] as? Bool) ?? true,
            deduped: (root["deduped"] as? Bool) ?? false
        )
    }

    public func restoreThreadWorkspace(threadID: String, mode: ThreadWorkspaceRestoreMode) async throws -> ThreadWorkspaceRestoreResult {
        let (wireID, root) = try await performThreadControlRPC(
            threadID: threadID, method: "restore_thread_workspace", fields: ["mode": mode.rawValue]
        )
        let restoreObj = (root["threadWorkspaceRestore"] as? [String: Any]) ?? root
        return ThreadWorkspaceRestoreResult(
            threadID: (restoreObj["threadId"] as? String) ?? wireID,
            worktreePath: (restoreObj["worktreePath"] as? String) ?? "",
            branch: (restoreObj["branch"] as? String) ?? "",
            headSHA: (restoreObj["headSha"] as? String) ?? "",
            restoredFrom: (restoreObj["restoredFrom"] as? String) ?? mode.rawValue,
            setupScript: (restoreObj["setupScript"] as? String) ?? "none",
            startedFrom: restoreObj["startedFrom"] as? String
        )
    }

    public func changeThreadWorkspace(
        threadID: String,
        strategy: ThreadWorkspaceStrategy,
        expectedWorktreePath: ThreadWorkspaceExpectation = .omit,
        expectedBranch: ThreadWorkspaceExpectation = .omit
    ) async throws -> ThreadWorkspaceChangeResult {
        var fields: [String: Any] = ["workspaceStrategy": try strategy.wireObject()]
        switch expectedWorktreePath {
        case .omit: break
        case .expectNull: fields["expectedWorktreePath"] = NSNull()
        case .expectValue(let value): fields["expectedWorktreePath"] = value
        }
        switch expectedBranch {
        case .omit: break
        case .expectNull: fields["expectedBranch"] = NSNull()
        case .expectValue(let value): fields["expectedBranch"] = value
        }
        let (wireID, root) = try await performThreadControlRPC(
            threadID: threadID, method: "change_thread_workspace", fields: fields
        )
        return ThreadWorkspaceChangeResult(
            threadID: (root["threadId"] as? String) ?? wireID,
            accepted: (root["accepted"] as? Bool) ?? true,
            deduped: (root["deduped"] as? Bool) ?? false
        )
    }

    public func reorderQueuedMessages(
        threadID: String,
        inputIDs: [String],
        expectedQueueRevision: UInt64? = nil
    ) async throws -> ThreadQueueStateSnapshot {
        var fields: [String: Any] = ["inputIds": inputIDs]
        if let expectedQueueRevision { fields["expectedQueueRevision"] = expectedQueueRevision }
        let (wireID, root) = try await performThreadControlRPC(threadID: threadID, method: "reorder_queued", fields: fields)
        return Self.parseQueueStateSnapshot(from: (root["queueState"] as? [String: Any]) ?? root, fallbackThreadID: wireID)
    }

    public func promoteQueuedToSteer(threadID: String, inputID: String) async throws -> ThreadPromoteToSteerResult {
        let trimmedInput = inputID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedInput.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Queued input ID cannot be empty for promote_to_steer.")
        }
        let (wireID, root) = try await performThreadControlRPC(
            threadID: threadID, method: "promote_to_steer", fields: ["inputId": trimmedInput]
        )
        let queueState = (root["queueState"] as? [String: Any]).map {
            Self.parseQueueStateSnapshot(from: $0, fallbackThreadID: wireID)
        }
        return ThreadPromoteToSteerResult(
            threadID: (root["threadId"] as? String) ?? wireID,
            inputID: (root["inputId"] as? String) ?? trimmedInput,
            accepted: (root["accepted"] as? Bool) ?? true,
            queueState: queueState
        )
    }

    public func stopHeldTurn(threadID: String, nativeTurnID: String) async throws -> ThreadStopHeldTurnOutcome {
        let trimmedTurnID = nativeTurnID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedTurnID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Native turn ID cannot be empty for stop_held_turn.")
        }
        let (_, root) = try await performThreadControlRPC(
            threadID: threadID, method: "stop_held_turn", fields: ["nativeTurnId": trimmedTurnID]
        )
        let rawOutcome = ((root["stopHeldTurnOutcome"] as? String) ?? (root["outcome"] as? String) ?? "none").lowercased()
        return ThreadStopHeldTurnOutcome(rawValue: rawOutcome) ?? .none
    }

    public func revertThreadCheckpoint(
        threadID: String,
        turn: Int? = nil,
        restoreFiles: Bool,
        undo: Bool? = nil
    ) async throws -> ThreadCheckpointRevertResult {
        var fields: [String: Any] = ["restoreFiles": restoreFiles]
        if let turn {
            guard turn >= 0 else { throw GoatCoreError.rpcFailure(message: "Checkpoint turn must be non-negative.") }
            fields["turn"] = turn
        }
        if let undo { fields["undo"] = undo }
        let (wireID, root) = try await performThreadControlRPC(threadID: threadID, method: "revert_checkpoint", fields: fields)
        let revObj = (root["checkpointRevert"] as? [String: Any]) ?? root
        return ThreadCheckpointRevertResult(
            threadID: (revObj["threadId"] as? String) ?? wireID,
            revertedToTurn: LiveGoatCoreClientProjections.uint64Value(revObj["revertedToTurn"]).map(Int.init) ?? turn,
            restoredFiles: (revObj["restoredFiles"] as? Bool) ?? restoreFiles,
            restoredCommit: revObj["restoredCommit"] as? String,
            undoAvailable: (revObj["undoAvailable"] as? Bool) ?? false
        )
    }

    public func approveWorktreeScript(
        threadID: String,
        expectedRunID: String,
        expectedDigest: String
    ) async throws -> ThreadApproveWorktreeScriptResult {
        let trimmedRunID = expectedRunID.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedDigest = expectedDigest.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !trimmedRunID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Expected run ID cannot be empty for approve_worktree_script.")
        }
        guard trimmedDigest.count == 64,
              trimmedDigest.unicodeScalars.allSatisfy({ ("0"..."9").contains($0) || ("a"..."f").contains($0) }) else {
            throw GoatCoreError.rpcFailure(message: "Expected digest must be a 64-character lowercase SHA-256 hex string.")
        }
        let (wireID, root) = try await performThreadControlRPC(
            threadID: threadID, method: "approve_worktree_script",
            fields: ["expectedRunId": trimmedRunID, "expectedDigest": trimmedDigest]
        )
        return ThreadApproveWorktreeScriptResult(
            threadID: (root["threadId"] as? String) ?? wireID,
            runID: (root["runId"] as? String) ?? trimmedRunID,
            accepted: (root["accepted"] as? Bool) ?? true,
            deduped: (root["deduped"] as? Bool) ?? false
        )
    }

    public func resyncThreadItem(environmentID: String?, subID: String, itemID: String) async throws {
        let trimmedSub = subID.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedItem = itemID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedSub.isEmpty, !trimmedItem.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "resync_item requires non-empty subId and itemId.")
        }
        let envID = try resolveEnvironmentID(explicit: environmentID?.isEmpty == false ? environmentID : nil)
        let socketID = try requireAttachedSocket(for: envID)
        let frame: [String: Any] = ["type": "resync_item", "subId": trimmedSub, "itemId": trimmedItem]
        try bridge.sendRawText(socketID: socketID, text: LiveGoatCoreClientProjections.encodeJSON(frame))
    }

    public func retryThread(
        threadID: String,
        skipSetup: Bool? = nil,
        expectedRunID: String? = nil
    ) async throws -> ThreadRetryResult {
        var fields: [String: Any] = [:]
        if let skipSetup { fields["skipSetup"] = skipSetup }
        if let expectedRunID = expectedRunID?.trimmingCharacters(in: .whitespacesAndNewlines), !expectedRunID.isEmpty {
            fields["expectedRunId"] = expectedRunID
        }
        let (wireID, root) = try await performThreadControlRPC(threadID: threadID, method: "retry_thread", fields: fields)
        return ThreadRetryResult(
            threadID: (root["threadId"] as? String) ?? wireID,
            runID: (root["runId"] as? String) ?? expectedRunID,
            accepted: (root["accepted"] as? Bool) ?? true,
            deduped: (root["deduped"] as? Bool) ?? false
        )
    }

    private static func parseQueueStateSnapshot(from obj: [String: Any], fallbackThreadID: String) -> ThreadQueueStateSnapshot {
        let inputs: [ThreadQueuedInputSummary] = ((obj["queuedInputs"] as? [[String: Any]]) ?? []).compactMap { item in
            guard let id = item["inputId"] as? String, !id.isEmpty else { return nil }
            return ThreadQueuedInputSummary(
                inputID: id, text: (item["text"] as? String) ?? "", mode: (item["mode"] as? String) ?? "followup"
            )
        }
        return ThreadQueueStateSnapshot(
            threadID: (obj["threadId"] as? String) ?? fallbackThreadID,
            queueRevision: LiveGoatCoreClientProjections.uint64Value(obj["queueRevision"]) ?? 0,
            held: (obj["held"] as? Bool) ?? false,
            queuedInputs: inputs
        )
    }
}

extension CutoverGatedGoatCoreClient: GoatThreadOpsControlClientProtocol {
    private func forwardOps<T: Sendable>(_ label: String, _ op: String, _ call: @Sendable (any GoatThreadOpsControlClientProtocol) async throws -> T) async throws -> T {
        try await gated(label) { underlying in
            guard let ops = underlying as? any GoatThreadOpsControlClientProtocol else {
                throw GoatCoreError.coreBindingNotAttached(operation: op)
            }
            return try await call(ops)
        }
    }
    public func controlThreadGoal(threadID: String, action: ThreadGoalControlAction) async throws -> ThreadGoalControlResult {
        try await forwardOps("updating thread goal", "controlThreadGoal") { try await $0.controlThreadGoal(threadID: threadID, action: action) }
    }
    public func controlThreadPersistence(threadID: String, action: ThreadPersistenceControlAction, expectedRunID: String) async throws -> ThreadPersistenceControlResult {
        try await forwardOps("updating thread persistence", "controlThreadPersistence") { try await $0.controlThreadPersistence(threadID: threadID, action: action, expectedRunID: expectedRunID) }
    }
    public func mergeBackThread(threadID: String, targetThreadID: String, runID: String?) async throws -> ThreadMergeBackResult {
        try await forwardOps("merging thread back", "mergeBackThread") { try await $0.mergeBackThread(threadID: threadID, targetThreadID: targetThreadID, runID: runID) }
    }
    public func restoreThreadWorkspace(threadID: String, mode: ThreadWorkspaceRestoreMode) async throws -> ThreadWorkspaceRestoreResult {
        try await forwardOps("restoring thread workspace", "restoreThreadWorkspace") { try await $0.restoreThreadWorkspace(threadID: threadID, mode: mode) }
    }
    public func changeThreadWorkspace(threadID: String, strategy: ThreadWorkspaceStrategy, expectedWorktreePath: ThreadWorkspaceExpectation, expectedBranch: ThreadWorkspaceExpectation) async throws -> ThreadWorkspaceChangeResult {
        try await forwardOps("changing thread workspace", "changeThreadWorkspace") {
            try await $0.changeThreadWorkspace(threadID: threadID, strategy: strategy, expectedWorktreePath: expectedWorktreePath, expectedBranch: expectedBranch)
        }
    }
    public func reorderQueuedMessages(threadID: String, inputIDs: [String], expectedQueueRevision: UInt64?) async throws -> ThreadQueueStateSnapshot {
        try await forwardOps("reordering queued messages", "reorderQueuedMessages") { try await $0.reorderQueuedMessages(threadID: threadID, inputIDs: inputIDs, expectedQueueRevision: expectedQueueRevision) }
    }
    public func promoteQueuedToSteer(threadID: String, inputID: String) async throws -> ThreadPromoteToSteerResult {
        try await forwardOps("promoting queued message", "promoteQueuedToSteer") { try await $0.promoteQueuedToSteer(threadID: threadID, inputID: inputID) }
    }
    public func stopHeldTurn(threadID: String, nativeTurnID: String) async throws -> ThreadStopHeldTurnOutcome {
        try await forwardOps("stopping held turn", "stopHeldTurn") { try await $0.stopHeldTurn(threadID: threadID, nativeTurnID: nativeTurnID) }
    }
    public func revertThreadCheckpoint(threadID: String, turn: Int?, restoreFiles: Bool, undo: Bool?) async throws -> ThreadCheckpointRevertResult {
        try await forwardOps("reverting thread checkpoint", "revertThreadCheckpoint") { try await $0.revertThreadCheckpoint(threadID: threadID, turn: turn, restoreFiles: restoreFiles, undo: undo) }
    }
    public func approveWorktreeScript(threadID: String, expectedRunID: String, expectedDigest: String) async throws -> ThreadApproveWorktreeScriptResult {
        try await forwardOps("approving worktree script", "approveWorktreeScript") { try await $0.approveWorktreeScript(threadID: threadID, expectedRunID: expectedRunID, expectedDigest: expectedDigest) }
    }
    public func resyncThreadItem(environmentID: String?, subID: String, itemID: String) async throws {
        try await forwardOps("resyncing thread item", "resyncThreadItem") { try await $0.resyncThreadItem(environmentID: environmentID, subID: subID, itemID: itemID) }
    }
    public func retryThread(threadID: String, skipSetup: Bool?, expectedRunID: String?) async throws -> ThreadRetryResult {
        try await forwardOps("retrying thread", "retryThread") { try await $0.retryThread(threadID: threadID, skipSetup: skipSetup, expectedRunID: expectedRunID) }
    }
}

extension DeferredLiveGoatCoreClient: GoatThreadOpsControlClientProtocol {
    private func opsClient(_ op: String) throws -> any GoatThreadOpsControlClientProtocol {
        guard let ops = resolveForPenPairing() as? any GoatThreadOpsControlClientProtocol else {
            throw GoatCoreError.coreBindingNotAttached(operation: op)
        }
        return ops
    }
    func controlThreadGoal(threadID: String, action: ThreadGoalControlAction) async throws -> ThreadGoalControlResult {
        try await opsClient("controlThreadGoal").controlThreadGoal(threadID: threadID, action: action)
    }
    func controlThreadPersistence(threadID: String, action: ThreadPersistenceControlAction, expectedRunID: String) async throws -> ThreadPersistenceControlResult {
        try await opsClient("controlThreadPersistence").controlThreadPersistence(threadID: threadID, action: action, expectedRunID: expectedRunID)
    }
    func mergeBackThread(threadID: String, targetThreadID: String, runID: String?) async throws -> ThreadMergeBackResult {
        try await opsClient("mergeBackThread").mergeBackThread(threadID: threadID, targetThreadID: targetThreadID, runID: runID)
    }
    func restoreThreadWorkspace(threadID: String, mode: ThreadWorkspaceRestoreMode) async throws -> ThreadWorkspaceRestoreResult {
        try await opsClient("restoreThreadWorkspace").restoreThreadWorkspace(threadID: threadID, mode: mode)
    }
    func changeThreadWorkspace(threadID: String, strategy: ThreadWorkspaceStrategy, expectedWorktreePath: ThreadWorkspaceExpectation, expectedBranch: ThreadWorkspaceExpectation) async throws -> ThreadWorkspaceChangeResult {
        try await opsClient("changeThreadWorkspace").changeThreadWorkspace(
            threadID: threadID, strategy: strategy, expectedWorktreePath: expectedWorktreePath, expectedBranch: expectedBranch
        )
    }
    func reorderQueuedMessages(threadID: String, inputIDs: [String], expectedQueueRevision: UInt64?) async throws -> ThreadQueueStateSnapshot {
        try await opsClient("reorderQueuedMessages").reorderQueuedMessages(threadID: threadID, inputIDs: inputIDs, expectedQueueRevision: expectedQueueRevision)
    }
    func promoteQueuedToSteer(threadID: String, inputID: String) async throws -> ThreadPromoteToSteerResult {
        try await opsClient("promoteQueuedToSteer").promoteQueuedToSteer(threadID: threadID, inputID: inputID)
    }
    func stopHeldTurn(threadID: String, nativeTurnID: String) async throws -> ThreadStopHeldTurnOutcome {
        try await opsClient("stopHeldTurn").stopHeldTurn(threadID: threadID, nativeTurnID: nativeTurnID)
    }
    func revertThreadCheckpoint(threadID: String, turn: Int?, restoreFiles: Bool, undo: Bool?) async throws -> ThreadCheckpointRevertResult {
        try await opsClient("revertThreadCheckpoint").revertThreadCheckpoint(threadID: threadID, turn: turn, restoreFiles: restoreFiles, undo: undo)
    }
    func approveWorktreeScript(threadID: String, expectedRunID: String, expectedDigest: String) async throws -> ThreadApproveWorktreeScriptResult {
        try await opsClient("approveWorktreeScript").approveWorktreeScript(threadID: threadID, expectedRunID: expectedRunID, expectedDigest: expectedDigest)
    }
    func resyncThreadItem(environmentID: String?, subID: String, itemID: String) async throws {
        try await opsClient("resyncThreadItem").resyncThreadItem(environmentID: environmentID, subID: subID, itemID: itemID)
    }
    func retryThread(threadID: String, skipSetup: Bool?, expectedRunID: String?) async throws -> ThreadRetryResult {
        try await opsClient("retryThread").retryThread(threadID: threadID, skipSetup: skipSetup, expectedRunID: expectedRunID)
    }
}
