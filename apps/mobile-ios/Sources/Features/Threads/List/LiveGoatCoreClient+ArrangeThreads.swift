import Foundation

/// Puts a pinned thread at any position in one move. `ThreadListActionsClient.moveThread` goes one step from the order
/// the phone has cached, so repeating it for a drag would start each step from an order the host already changed.
public protocol ThreadArrangementClient: Sendable {
    /// `orderedThreadIDs` is the pinned list as the person left it, across machines, with `threadID` at its new place.
    /// `knownKeys` are keys earlier moves wrote that the host may not have reported back yet. Returns the keys written.
    func arrangePinnedThread(threadID: String, orderedThreadIDs: [String], knownKeys: [String: String]) async throws -> [String: String]
}

/// Port of `planPinnedReorder` (`packages/goat2-client/src/shared/threadSort.ts:311-343`).
enum PinnedArrangementPlan {
    struct Assignment: Equatable {
        let threadID: String
        let orderKey: String
    }

    /// `keysByID` has every pinned thread, with nil for one that has no key. Nil when the person's list names a thread
    /// that is no longer pinned. One key between the new neighbours moves the thread. Neighbours without usable keys get
    /// a fresh spread, which leaves the keys of pinned threads the sheet does not list alone.
    static func assignments(moved: String, ordered: [String], keysByID: [String: String?]) -> [Assignment]? {
        guard let index = ordered.firstIndex(of: moved), ordered.allSatisfy({ keysByID[$0] != nil }) else { return nil }
        let shown = Set(ordered)
        let reserved = Set(keysByID.compactMap { id, key in shown.contains(id) ? nil : key })
        let before = index > 0 ? keysByID[ordered[index - 1]] ?? nil : nil
        let after = index + 1 < ordered.count ? keysByID[ordered[index + 1]] ?? nil : nil
        if index == 0 || before != nil, index == ordered.count - 1 || after != nil {
            var key = LiveGoatCoreClient.pinOrderKeyBetween(before: before, after: after)
            while let taken = key, reserved.contains(taken) {
                key = LiveGoatCoreClient.pinOrderKeyBetween(before: taken, after: after)
            }
            if let key { return [Assignment(threadID: moved, orderKey: key)] }
        }
        let keys = LiveGoatCoreClient.generateSpreadPinOrderKeys(count: ordered.count + reserved.count).filter { !reserved.contains($0) }
        return zip(ordered, keys).compactMap { id, key in
            keysByID[id] == .some(key) ? nil : Assignment(threadID: id, orderKey: key)
        }
    }
}

extension LiveGoatCoreClient: ThreadArrangementClient {
    public func arrangePinnedThread(
        threadID: String, orderedThreadIDs: [String], knownKeys: [String: String]
    ) async throws -> [String: String] {
        var keysByID: [String: String?] = [:]
        let live = frames.liveThreads()
        for machineID in Set(live.filter(\.isPinned).map(\.machineID)) {
            for entry in frames.pinnedEntriesInOrder(forMachineID: machineID) {
                keysByID.updateValue(knownKeys[entry.scopedID] ?? entry.pinOrderKey, forKey: entry.scopedID)
            }
        }
        // A computer that has sent nothing since launch is drawn from the last launch, without keys. Its rows are planned
        // around, so they do not block the other computers' threads.
        let liveMachines = Set(live.map(\.machineID))
        let ordered = orderedThreadIDs.filter { id in
            id == threadID || keysByID[id] != nil || HostScopedThreadID.environmentID(from: id).map(liveMachines.contains) != false
        }
        guard let assignments = PinnedArrangementPlan.assignments(moved: threadID, ordered: ordered, keysByID: keysByID) else {
            throw GoatCoreError.rpcFailure(message: ThreadOrganizeCopy.text(
                "The pinned threads changed. Try again.", "고정된 스레드가 바뀌었습니다. 다시 시도하세요."
            ))
        }
        // Every target first: a machine that cannot take its key must not leave the list half rewritten.
        let writes = try assignments.map { assignment in
            (assignment, try resolveThreadListTarget(for: assignment.threadID, remoteCapability: \.remoteMoreThreadCommands))
        }
        for (assignment, target) in writes {
            var params: [String: Any] = ["threadId": target.rawThreadID, "orderKey": assignment.orderKey]
            if let machine = target.remoteMachineWire { params["machine"] = machine }
            _ = try await performCanonicalRPC(
                environmentID: target.transportEnvironmentID, method: "reorder_pinned_thread",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params), clientRequestID: UUID().uuidString
            )
        }
        return Dictionary(assignments.map { ($0.threadID, $0.orderKey) }, uniquingKeysWith: { _, last in last })
    }
}

extension CutoverGatedGoatCoreClient: ThreadArrangementClient {
    public func arrangePinnedThread(
        threadID: String, orderedThreadIDs: [String], knownKeys: [String: String]
    ) async throws -> [String: String] {
        try await gated("arranging threads") { underlying in
            guard let client = underlying as? any ThreadArrangementClient else {
                throw GoatCoreError.coreBindingNotAttached(operation: "arrangePinnedThread")
            }
            return try await client.arrangePinnedThread(threadID: threadID, orderedThreadIDs: orderedThreadIDs, knownKeys: knownKeys)
        }
    }
}

extension DeferredLiveGoatCoreClient: ThreadArrangementClient {
    func arrangePinnedThread(
        threadID: String, orderedThreadIDs: [String], knownKeys: [String: String]
    ) async throws -> [String: String] {
        guard let client = resolveForPenPairing() as? any ThreadArrangementClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "arrangePinnedThread")
        }
        return try await client.arrangePinnedThread(threadID: threadID, orderedThreadIDs: orderedThreadIDs, knownKeys: knownKeys)
    }
}
