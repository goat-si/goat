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

    public static func applyingOrder(_ orderedIDs: [String], to entries: [OutboxMessageEntry]) -> [OutboxMessageEntry] {
        let byID = Dictionary(entries.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
        var ordered: [OutboxMessageEntry] = []
        ordered.reserveCapacity(entries.count)
        var seen: Set<String> = []
        for id in orderedIDs {
            if let entry = byID[id], seen.insert(id).inserted {
                ordered.append(entry)
            }
        }
        for entry in entries where seen.insert(entry.id).inserted {
            ordered.append(entry)
        }
        return ordered
    }
}

/// Wires the 4 existing `GoatThreadOpsControlClientProtocol` queue & revert RPCs into `ThreadDetailViewModel` (S2-10):
/// `reorderQueuedMessages`, `promoteQueuedToSteer`, `stopHeldTurn`, and `revertThreadCheckpoint`.
@MainActor
extension ThreadDetailViewModel {
    public var canUseThreadOpsControl: Bool {
        client is any GoatThreadOpsControlClientProtocol
    }

    public var canUndoLastCheckpointRevert: Bool {
        lastCheckpointRevertResult?.undoAvailable == true
    }

    @discardableResult
    public func moveQueuedMessageUp(id: String) async -> Bool {
        guard let nextIDs = ThreadQueueControlLogic.reorderedIDs(
            from: outboxEntries.map(\.id),
            movingID: id,
            direction: .up
        ) else { return false }
        return await reorderQueuedMessages(inputIDs: nextIDs)
    }

    @discardableResult
    public func moveQueuedMessageDown(id: String) async -> Bool {
        guard let nextIDs = ThreadQueueControlLogic.reorderedIDs(
            from: outboxEntries.map(\.id),
            movingID: id,
            direction: .down
        ) else { return false }
        return await reorderQueuedMessages(inputIDs: nextIDs)
    }

    @discardableResult
    public func reorderQueuedMessages(inputIDs: [String]) async -> Bool {
        guard !isQueueMutating, !inputIDs.isEmpty else { return false }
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
            let confirmedOrder = snap.queuedInputs.isEmpty ? inputIDs : snap.queuedInputs.map(\.inputID)
            outboxEntries = ThreadQueueControlLogic.applyingOrder(confirmedOrder, to: outboxEntries)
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
        guard !isQueueMutating else { return false }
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
                let remainingIDs = Set(snap.queuedInputs.map(\.inputID))
                outboxEntries = ThreadQueueControlLogic.applyingOrder(
                    snap.queuedInputs.map(\.inputID),
                    to: outboxEntries.filter { remainingIDs.contains($0.id) }
                )
            } else if result.accepted {
                outboxEntries.removeAll { $0.id == id }
            }
            if editingQueuedEntry?.id == id {
                cancelEditingQueuedMessage()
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
        guard let ops = client as? any GoatThreadOpsControlClientProtocol else {
            sessionActionAlert = ComposerAlert(
                title: "Could not revert checkpoint",
                message: "Checkpoint revert is unavailable on this host."
            )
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
            await refreshSilently()
            return result
        } catch {
            sessionActionAlert = ComposerAlert(
                title: "Could not revert checkpoint",
                message: error.localizedDescription
            )
            return nil
        }
    }

    @discardableResult
    public func undoLastCheckpointRevert() async -> ThreadCheckpointRevertResult? {
        guard let last = lastCheckpointRevertResult, last.undoAvailable else { return nil }
        return await revertCheckpoint(turn: nil, restoreFiles: last.restoredFiles, undo: true)
    }
}
