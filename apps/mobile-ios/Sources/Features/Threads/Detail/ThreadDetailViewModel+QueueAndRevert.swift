import Foundation

/// Pure queue row controls & reorder math (RN `threadQueueControlPresentation.ts:24-60`).
public enum ThreadQueueControlLogic {
    public enum MoveDirection: Sendable, Equatable {
        case up
        case down
    }

    public struct RowControls: Sendable, Equatable {
        public let canMoveUp: Bool
        public let canMoveDown: Bool
        public let canPromoteToSteer: Bool
        public let canEdit: Bool
        public let canRemove: Bool
    }

    public static func rowControls(
        index: Int,
        count: Int,
        busy: Bool,
        isEditing: Bool,
        canReorder: Bool,
        canPromoteToSteer: Bool
    ) -> RowControls {
        let enabled = !busy
        return RowControls(
            canMoveUp: enabled && canReorder && index > 0,
            canMoveDown: enabled && canReorder && index < count - 1,
            canPromoteToSteer: enabled && canPromoteToSteer && !isEditing,
            canEdit: enabled && !isEditing,
            canRemove: enabled
        )
    }

    public static func reorderedIDs(
        from ids: [String],
        movingID id: String,
        direction: MoveDirection
    ) -> [String]? {
        guard let idx = ids.firstIndex(of: id) else { return nil }
        let target: Int
        switch direction {
        case .up:
            guard idx > 0 else { return nil }
            target = idx - 1
        case .down:
            guard idx < ids.count - 1 else { return nil }
            target = idx + 1
        }
        var next = ids
        next.swapAt(idx, target)
        return next
    }

    public static func applyingOrder(
        _ orderedIDs: [String],
        to inputs: [ThreadQueuedInputSummary]
    ) -> [ThreadQueuedInputSummary] {
        let byID = Dictionary(inputs.map { ($0.inputID, $0) }, uniquingKeysWith: { first, _ in first })
        var ordered: [ThreadQueuedInputSummary] = []
        ordered.reserveCapacity(inputs.count)
        var seen: Set<String> = []
        for id in orderedIDs {
            if let entry = byID[id], seen.insert(id).inserted {
                ordered.append(entry)
            }
        }
        for entry in inputs where seen.insert(entry.inputID).inserted {
            ordered.append(entry)
        }
        return ordered
    }
}

/// Wires the 4 existing `GoatThreadOpsControlClientProtocol` queue & revert RPCs into `ThreadDetailViewModel` (S2-10):
/// `reorderQueuedMessages`, `promoteQueuedToSteer`, `stopHeldTurn`, and `revertThreadCheckpoint`.
/// Host queue RPCs strictly operate on server `hostQueuedInputs` (`inputId`s), never local offline `outbox-*` IDs (P1-8).
@MainActor
extension ThreadDetailViewModel {
    public var canUseThreadOpsControl: Bool {
        client is any GoatThreadOpsControlClientProtocol
    }

    public var canRevertCheckpoint: Bool {
        canUseThreadOpsControl && !isMachineOffline && !isStreamingActive
    }

    public var canUndoLastCheckpointRevert: Bool {
        lastCheckpointRevertResult?.undoAvailable == true && !isMachineOffline
    }

    @discardableResult
    public func moveQueuedMessageUp(id: String) async -> Bool {
        guard let nextIDs = ThreadQueueControlLogic.reorderedIDs(
            from: hostQueuedInputs.map(\.inputID),
            movingID: id,
            direction: .up
        ) else { return false }
        return await reorderQueuedMessages(inputIDs: nextIDs)
    }

    @discardableResult
    public func moveQueuedMessageDown(id: String) async -> Bool {
        guard let nextIDs = ThreadQueueControlLogic.reorderedIDs(
            from: hostQueuedInputs.map(\.inputID),
            movingID: id,
            direction: .down
        ) else { return false }
        return await reorderQueuedMessages(inputIDs: nextIDs)
    }

    @discardableResult
    public func reorderQueuedMessages(inputIDs: [String]) async -> Bool {
        guard !isQueueMutating, !inputIDs.isEmpty else { return false }
        // Never send local offline `outbox-*` IDs to host `reorder_queued` (P1-8).
        guard inputIDs.allSatisfy({ !$0.hasPrefix("outbox-") }) else { return false }
        guard let ops = client as? any GoatThreadOpsControlClientProtocol else {
            sessionActionAlert = ComposerAlert(
                title: "Could not reorder queue",
                message: "Queue reordering is unavailable on this host."
            )
            return false
        }
        isQueueMutating = true
        defer { isQueueMutating = false }
        do {
            let snap = try await ops.reorderQueuedMessages(
                threadID: threadID,
                inputIDs: inputIDs,
                expectedQueueRevision: queueRevision
            )
            queueRevision = snap.queueRevision
            if !snap.queuedInputs.isEmpty {
                hostQueuedInputs = snap.queuedInputs
            } else {
                hostQueuedInputs = ThreadQueueControlLogic.applyingOrder(inputIDs, to: hostQueuedInputs)
            }
            return true
        } catch {
            sessionActionAlert = ComposerAlert(
                title: "Could not reorder queue",
                message: error.localizedDescription
            )
            return false
        }
    }

    @discardableResult
    public func promoteQueuedMessageToSteer(id: String) async -> Bool {
        guard !isQueueMutating, !id.isEmpty, !id.hasPrefix("outbox-") else { return false }
        guard let ops = client as? any GoatThreadOpsControlClientProtocol else {
            sessionActionAlert = ComposerAlert(
                title: "Could not steer queued message",
                message: "Promoting queued messages is unavailable on this host."
            )
            return false
        }
        isQueueMutating = true
        inFlightOutboxIDs.insert(id)
        defer {
            isQueueMutating = false
            inFlightOutboxIDs.remove(id)
        }
        do {
            let result = try await ops.promoteQueuedToSteer(threadID: threadID, inputID: id)
            if let snap = result.queueState {
                queueRevision = snap.queueRevision
                hostQueuedInputs = snap.queuedInputs
            } else if result.accepted {
                hostQueuedInputs.removeAll { $0.inputID == id }
            }
            await refreshSilently()
            return result.accepted
        } catch {
            sessionActionAlert = ComposerAlert(
                title: "Could not steer queued message",
                message: error.localizedDescription
            )
            return false
        }
    }

    @discardableResult
    public func stopHeldTurn(nativeTurnID: String) async -> ThreadStopHeldTurnOutcome? {
        let trimmed = nativeTurnID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !isStoppingRun else { return nil }
        guard let ops = client as? any GoatThreadOpsControlClientProtocol else {
            sessionActionAlert = ComposerAlert(
                title: "Could not stop the Codex turn",
                message: "Stopping held turns is unavailable on this host."
            )
            return nil
        }
        isStoppingRun = true
        defer { isStoppingRun = false }
        do {
            let outcome = try await ops.stopHeldTurn(threadID: threadID, nativeTurnID: trimmed)
            heldNativeTurnID = nil
            switch outcome {
            case .stopping:
                sessionActionAlert = ComposerAlert(
                    title: "Codex is stopping the turn",
                    message: "Your message starts once it ends."
                )
            case .none:
                sessionActionAlert = ComposerAlert(
                    title: "That Codex turn no longer holds this thread",
                    message: ""
                )
            case .stopped:
                break
            }
            await refreshSilently()
            return outcome
        } catch {
            sessionActionAlert = ComposerAlert(
                title: "Could not stop the Codex turn",
                message: error.localizedDescription
            )
            return nil
        }
    }

    @discardableResult
    public func revertCheckpoint(
        turn: Int?,
        restoreFiles: Bool,
        undo: Bool? = false
    ) async -> ThreadCheckpointRevertResult? {
        guard !isRevertingCheckpoint else { return nil }
        lastCheckpointRevertError = nil
        guard let ops = client as? any GoatThreadOpsControlClientProtocol else {
            let message = "Checkpoint revert is unavailable on this host."
            lastCheckpointRevertError = message
            sessionActionAlert = ComposerAlert(title: "Could not revert checkpoint", message: message)
            return nil
        }
        isRevertingCheckpoint = true
        defer { isRevertingCheckpoint = false }
        do {
            let result = try await ops.revertThreadCheckpoint(
                threadID: threadID,
                turn: turn,
                restoreFiles: restoreFiles,
                undo: undo
            )
            lastCheckpointRevertResult = result
            lastCheckpointRevertError = nil
            await refreshSilently()
            return result
        } catch {
            let message = error.localizedDescription
            lastCheckpointRevertError = message
            if !isCheckpointRevertSheetPresented {
                sessionActionAlert = ComposerAlert(title: "Could not revert checkpoint", message: message)
            }
            return nil
        }
    }

    @discardableResult
    public func undoLastCheckpointRevert() async -> ThreadCheckpointRevertResult? {
        guard let last = lastCheckpointRevertResult, last.undoAvailable else { return nil }
        return await revertCheckpoint(turn: nil, restoreFiles: last.restoredFiles, undo: true)
    }
}
