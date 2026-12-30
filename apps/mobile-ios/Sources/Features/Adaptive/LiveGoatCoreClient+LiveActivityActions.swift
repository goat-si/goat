import Foundation

/// The computer is asked again after a tap on the Live Activity: the card, and what this phone remembers, can be old.
extension LiveGoatCoreClient: LiveActivityActionServing {
    private static var pollInterval: Duration { .milliseconds(100) }

    func liveActivityRunID(environmentID: String, threadID: String) -> String? {
        guard lock.withLock({ pairedMachines[environmentID] != nil }) else { return nil }
        return frames.botSettings.runtimeStore.activeRunID(environmentID: environmentID, rawThreadID: threadID)
    }

    func hidesInboxRequests(environmentID: String) -> Bool { !frames.inboxFeedGaps(environmentID: environmentID).isEmpty }

    func isAttached(environmentID: String) -> Bool { (try? requireAttachedSocket(for: environmentID)) != nil }

    func performLiveActivityAction(_ action: LiveActivityAction, willSend: @Sendable () throws -> Void) async throws {
        switch action {
        case .answer(let environmentID, let threadID, let shown, let approve):
            try await connectForLiveActivity(environmentID)
            let items = try await freshInboxItems(environmentID: environmentID)
            guard !hidesInboxRequests(environmentID: environmentID),
                  let found = LiveActivityApprovalPolicy.approval(in: items, environmentID: environmentID, threadID: threadID),
                  found.approval == shown
            else { throw LiveActivityActionRefusal() }
            try willSend()
            try await resolveDecision(
                decisionID: InboxAnswerRef(found.item).decisionID, action: approve ? .approve : .deny, queuesOffline: false
            )
        case .stop(let environmentID, let threadID, let runID):
            try await connectForLiveActivity(environmentID)
            guard try await currentRunID(environmentID: environmentID, threadID: threadID) == runID else { throw LiveActivityActionRefusal() }
            try willSend()
            // The command names no run. A turn that starts right now would be stopped instead.
            try await interruptThreadTurn(environmentID: environmentID, threadID: threadID)
        }
    }

    /// Dials the computer itself. In the background, and for a computer that is not the home one, no other call does that.
    private func connectForLiveActivity(_ environmentID: String) async throws {
        retryMachineHydrationIfNeeded()
        guard await provesKeptSocket(environmentID: environmentID, budget: .seconds(7)) else {
            try Task.checkCancellation()
            throw GoatCoreError.environmentOffline(environmentID: environmentID)
        }
        guard !isAttached(environmentID: environmentID) else { return }
        let (record, isDialing) = lock.withLock { (pairedMachines[environmentID], pendingSocketIDByEnv[environmentID] != nil) }
        guard let record else { throw LiveActivityActionRefusal() }
        if !isDialing { try connectMachineSocket(record, demand: .explicitDirect) }
        while !isAttached(environmentID: environmentID) { try await Task.sleep(for: Self.pollInterval) }
    }

    /// The computer's whole Inbox, asked for just now. A list that was already on its way does not count.
    private func freshInboxItems(environmentID: String) async throws -> [InboxDecisionItem] {
        let subID = InboxClientMemory.freshListPrefix + UUID().uuidString, memory = InboxClientMemory.of(frames)
        func send(_ frame: [String: Any]) throws {
            try bridge.sendRawText(socketID: requireAttachedSocket(for: environmentID), text: LiveGoatCoreClientProjections.encodeJSON(frame))
        }
        try send(["type": "subscribe_inbox", "subId": subID, "acceptParts": true])
        defer { try? send(["type": "unsubscribe", "subId": subID]) }
        while !memory.takeFreshList(subID) { try await Task.sleep(for: Self.pollInterval) }
        return frames.liveInboxItems(environmentID: environmentID)
    }

    private func currentRunID(environmentID: String, threadID: String) async throws -> String? {
        let target = try resolveReadPageTarget(threadID: threadID, machineID: environmentID)
        var before = UInt64(LiveGoatCoreClientProjections.maxSafeWireInteger)
        while true {
            let json = try await performCanonicalRPC(
                environmentID: target.transportEnvironmentID, method: "read_page",
                paramsJSON: buildReadPageParamsJSON(target: target, before: before, limit: ThreadHistoryPageMerger.defaultPageLimit)
            )
            let root = LiveGoatCoreClientProjections.parseJSONObject(json) ?? [:]
            let page = root["page"] as? [String: Any] ?? root
            let lines = page["lines"] as? [[String: Any]] ?? []
            if lines.contains(where: { Self.runBoundaries.contains($0["type"] as? String ?? "") }) { return Self.activeRunID(in: lines) }
            // A long run started before this page and has not finished in it. A late item of an earlier run can stand between
            // its lines, and then only the start of the run tells them apart.
            let runs = Set(lines.compactMap { ($0["runId"] ?? ($0["item"] as? [String: Any])?["runId"]) as? String })
            if runs.count == 1 { return runs.first }
            guard let oldest = lines.compactMap({ ($0["seq"] as? NSNumber)?.uint64Value }).min(), oldest > 1, oldest < before else { return nil }
            before = oldest
        }
    }

    private static var runBoundaries: Set<String> { ["run.started", "run.finished", "checkpoint"] }
}
