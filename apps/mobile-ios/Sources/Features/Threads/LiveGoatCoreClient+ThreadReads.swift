import Foundation

/// Read calls. What the person saw is noted at the tap, and only that is read: news that arrives while the call is on its way
/// stays unread.
extension LiveGoatCoreClient: ThreadReadNotingClient {
    /// Marks a thread read on the host (`ClientFrame::MarkRead`) and advances the local `visitedAt`
    /// watermark ONLY after the host accepts the RPC (clearing both unread and Woke indicators).
    public func markThreadRead(threadID: String, visitedAt: Date?) async throws {
        guard let target = try noteThreadRead(threadID: threadID, held: nil) else { return notifyWorkspaceChanged() }
        try await sendThreadRead(target, visitedAt: visitedAt)
    }

    func noteReads(threadIDs: [String], targets: [String: ThreadReadTarget]) -> [ThreadReadRequest] {
        threadIDs.map { id in
            let noted = Result { try noteThreadRead(threadID: id, held: targets[id]) }
            return ThreadReadRequest(threadIDs: [id]) { [weak self] visitedAt in
                guard let self, let target = try noted.get() else { return }
                try await self.sendThreadRead(target, visitedAt: visitedAt)
            }
        }
    }

    func noteGroupReads(threadID: String, machineID: String) -> [ThreadReadRequest]? {
        let scoped = HostScopedThreadID.format(environmentID: machineID, threadID: HostScopedThreadID.rawThreadID(from: threadID))
        let groups = frames.groupsAndJobs.groups(ownedBy: scoped).filter { frames.fleetPages.supportsZeroIdle(for: $0.environmentID) }
        guard !groups.isEmpty else { return nil }
        let unread = launchedChildren(of: scoped).filter { $0.unreadCount > 0 }
        return groups.filter { $0.group.counts.unread > 0 }.compactMap { held in
            let machineName = held.group.nodeId.map { frames.catalog.fleetPeer(nodeID: $0)?.label ?? $0 }
            guard let params = frames.groupsAndJobs.markReadParams(for: held, machineName: machineName) else { return nil }
            let seen = unread.filter { $0.machineID == held.machineID }.compactMap { heldReadTarget(scopedID: $0.id) }
            return ThreadReadRequest(threadIDs: seen.map(\.scopedID)) { [weak self] visitedAt in
                guard let self else { return }
                try await self.sendRead(environmentID: held.environmentID, method: "mark_group_read", paramsJSON: params, key: "group::\(params)")
                for target in seen { self.noteAcceptedRead(target, visitedAt: visitedAt) }
                self.notifyWorkspaceChanged()
            }
        }
    }

    func markExternalJobRead(environmentID: String, jobID: String, seen: [ThreadReadTarget]) async throws {
        let params = LiveGoatCoreClientProjections.encodeJSON(["jobId": jobID])
        try await sendRead(environmentID: environmentID, method: "external_job_mark_read", paramsJSON: params, key: "job::\(environmentID)::\(jobID)")
        frames.threadList.facts.manualUnread.clear(seen.map(\.scopedID))
        for target in seen { noteAcceptedRead(target, visitedAt: nil) }
        notifyWorkspaceChanged()
    }

    /// The threads the list folds under this one.
    func launchedChildren(of scopedID: String) -> [ThreadSummary] {
        let index = ThreadsViewModel.LiveThreadsLookupIndex(threads: frames.liveThreads())
        return (index.childrenByParentID[scopedID] ?? []).map { index.sourceThreads[$0] }
    }

    // MARK: - Noting

    /// Nil when only this phone marked the thread unread, so the host has nothing to do.
    private func noteThreadRead(threadID: String, held: ThreadReadTarget?) throws -> ThreadReadTarget? {
        // The unread mark lives on this phone, so it goes whatever the host answers.
        let wasMarked = frames.threadList.facts.manualUnread.clear([threadID])
        // A thread that is unread only on this phone leaves the host nothing to do, and an older host could refuse the call.
        if wasMarked, let card = frames.threadList.lifecycleRecord(forScopedID: threadID), !card.unread,
           !frames.threadList.buildThreadListLifecycle(forScopedID: threadID, hasLocalOutboxSend: false, isConnected: true, now: Date()).isWoke {
            return nil
        }
        if let held, frames.threadList.lifecycleRecord(forScopedID: threadID) == nil { return held }
        let target = try resolveThreadListTarget(for: threadID, remoteCapability: \.remoteMarkRead)
        let scoped = HostScopedThreadID.format(
            environmentID: target.remoteMachineNodeID ?? target.transportEnvironmentID, threadID: target.rawThreadID
        )
        frames.threadList.facts.manualUnread.clear([scoped])
        let record = frames.threadList.lifecycleRecord(forScopedID: scoped) ?? frames.threadList.lifecycleRecord(forScopedID: threadID)
        let known = lock.withLock { maxSeqByScopedThread[scoped] ?? maxSeqByScopedThread[threadID] }
        let sequence = max(record?.appliedSeq ?? 0, known ?? 0)
        // RN `commandMethod.ts:1230-1240`. A guessed sequence would also read news the person never saw.
        guard sequence > 0 else {
            throw GoatCoreError.rpcFailure(message: target.remoteMachineWire == nil
                ? "Cannot mark thread read before its latest activity is observed."
                : "Cannot mark remote thread read before its latest activity is observed.")
        }
        return ThreadReadTarget(
            scopedID: scoped, environmentID: target.transportEnvironmentID, rawThreadID: target.rawThreadID,
            machine: target.remoteMachineNodeID.map { .init(nodeID: $0, name: target.remoteMachineWire?["name"] as? String ?? $0) },
            sequence: sequence, hostTimeMs: Self.hostTime(of: record)
        )
    }

    private func heldReadTarget(scopedID: String) -> ThreadReadTarget? {
        guard let record = frames.threadList.lifecycleRecord(forScopedID: scopedID), record.appliedSeq > 0 else { return nil }
        return Self.readTarget(record, scopedID: scopedID)
    }

    static func readTarget(_ record: LiveThreadCardLifecycleRecord, scopedID: String) -> ThreadReadTarget {
        ThreadReadTarget(
            scopedID: scopedID, environmentID: record.transportEnvironmentID, rawThreadID: record.rawThreadID,
            machine: record.remoteMachineNodeID.map { .init(nodeID: $0, name: record.remoteMachineName ?? $0) },
            sequence: record.appliedSeq, hostTimeMs: hostTime(of: record)
        )
    }

    /// Host timestamps, so a device clock that is off does not hide later news.
    private static func hostTime(of record: LiveThreadCardLifecycleRecord?) -> Int64? {
        [record?.wokeAtMs, record?.updatedAtMs].compactMap { $0 }.filter { $0 > 0 }.max()
    }

    // MARK: - Sending

    private func sendThreadRead(_ target: ThreadReadTarget, visitedAt: Date?) async throws {
        var params: [String: Any] = ["threadId": target.rawThreadID, "seq": target.sequence]
        if let machine = target.machine { params["machine"] = ["nodeId": machine.nodeID, "name": machine.name] }
        try await sendRead(
            environmentID: target.environmentID, method: "mark_read", paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            key: "\(target.scopedID)::\(target.sequence)"
        )
        noteAcceptedRead(target, visitedAt: visitedAt)
        notifyWorkspaceChanged()
    }

    /// A thread with newer activity than the person saw stays unread.
    private func noteAcceptedRead(_ target: ThreadReadTarget, visitedAt: Date?) {
        if let current = frames.threadList.lifecycleRecord(forScopedID: target.scopedID), current.appliedSeq > target.sequence { return }
        let visitedMs = visitedAt.map { Int64($0.timeIntervalSince1970 * 1000.0) } ?? target.hostTimeMs
            ?? Int64(Date().timeIntervalSince1970 * 1000.0)
        frames.markCardLocallyRead(scopedID: target.scopedID, visitedAtMs: visitedMs)
    }

    /// Joins calls with the same key and briefly backs off on transient Pen outbound queue backpressure, so rapid
    /// focus/Priority actions never flood the queue. A refusal of the host is never sent again.
    private func sendRead(environmentID: String, method: String, paramsJSON: String, key: String) async throws {
        let task: Task<Void, any Error> = lock.withLock {
            if let existing = inFlightMarkReadTasks[key] { return existing }
            let retryDelays = markReadBackpressureRetryDelaysNs
            let created = Task { [weak self] in
                guard let self else { return }
                defer { self.lock.withLock { _ = self.inFlightMarkReadTasks.removeValue(forKey: key) } }
                var attempt = 0
                while true {
                    do {
                        _ = try await self.performCanonicalRPC(
                            environmentID: environmentID, method: method, paramsJSON: paramsJSON, clientRequestID: UUID().uuidString
                        )
                        return
                    } catch {
                        guard GoatCoreError.isTransportBackpressure(error) else { throw error }
                        guard attempt < retryDelays.count else { throw GoatCoreError.transportBackpressure }
                        let delayNs = retryDelays[attempt]
                        attempt += 1
                        if delayNs > 0 { try await Task.sleep(nanoseconds: delayNs) }
                        try Task.checkCancellation()
                    }
                }
            }
            inFlightMarkReadTasks[key] = created
            return created
        }
        try await task.value
    }
}
