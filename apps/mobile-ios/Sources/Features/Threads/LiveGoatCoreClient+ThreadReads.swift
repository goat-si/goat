import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Read calls. They end where the cards and counts on screen end: news that was not drawn yet, or arrives while the call is on
/// its way, stays unread.
extension LiveGoatCoreClient: ThreadReadNotingClient {
    /// Marks a thread read on the host (`ClientFrame::MarkRead`) and advances the local `visitedAt`
    /// watermark ONLY after the host accepts the RPC (clearing both unread and Woke indicators).
    public func markThreadRead(threadID: String, visitedAt: Date?) async throws {
        guard let target = try noteThreadRead(threadID: threadID, shown: 0, held: nil) else { return notifyWorkspaceChanged() }
        try await sendThreadRead(target, visitedAt: visitedAt)
    }

    func noteReads(threadIDs: [String], sequences: [String: UInt64], targets: [String: ThreadReadTarget]) -> [ThreadReadRequest] {
        var requests: [ThreadReadRequest] = [], batched: [NotedThreadRead] = []
        for id in threadIDs {
            let noted = Result { try noteThreadRead(threadID: id, shown: sequences[id] ?? 0, held: targets[id]) }
            if case .success(let target?) = noted {
                let read = NotedThreadRead(threadID: id, target: target)
                if takesReadBatches(read) {
                    batched.append(read)
                    continue
                }
            }
            requests.append(ThreadReadRequest(threadIDs: [id]) { [weak self] visitedAt in
                guard let self, let target = try noted.get() else { return }
                try await self.sendThreadRead(target, visitedAt: visitedAt)
            })
        }
        return requests + readBatches(batched)
    }

    func noteGroupReads(_ plan: ThreadGroupReadPlan) -> [ThreadReadRequest] {
        plan.groups.filter { $0.group.counts.unread > 0 }.map { shown in
            let machineName = shown.group.nodeId.map { frames.catalog.fleetPeer(nodeID: $0)?.label ?? $0 }
            let params = markGroupReadParamsJson(shown: shown.group, machineName: machineName)
            let covered = plan.children.filter { $0.machineID == shown.machineID }
            let seen = covered.compactMap { child -> ThreadReadTarget? in
                guard child.sequence > 0, var target = child.target ?? heldReadTarget(scopedID: child.id) else { return nil }
                target.sequence = child.sequence
                return target
            }
            return ThreadReadRequest(threadIDs: covered.map(\.id)) { [weak self] visitedAt in
                guard let self else { return }
                // Without a hello on this connection the host may not know the call.
                guard self.frames.fleetPages.supportsZeroIdle(for: shown.environmentID) else {
                    throw GoatCoreError.environmentOffline(environmentID: shown.environmentID)
                }
                try await self.sendRead(environmentID: shown.environmentID, method: "mark_group_read", paramsJSON: params, key: "group::\(params)")
                for target in seen { self.noteAcceptedRead(target, visitedAt: visitedAt) }
                self.notifyWorkspaceChanged()
            }
        }
    }

    func markExternalJobRead(environmentID: String, jobID: String, seen: [ThreadReadTarget]) async throws -> [JobReadFailure] {
        let params = LiveGoatCoreClientProjections.encodeJSON(["jobId": jobID])
        let answer = try await sendRead(
            environmentID: environmentID, method: "external_job_mark_read", paramsJSON: params, key: "job::\(environmentID)::\(jobID)"
        )
        // Threads on other machines can fail one by one.
        let failed = jobReadFailures(answer, environmentID: environmentID), unread = Set(failed.map(\.threadID))
        let read = seen.filter { !unread.contains($0.scopedID) }
        frames.threadList.facts.manualUnread.clear(read.map(\.scopedID))
        for target in read { noteAcceptedRead(target, visitedAt: nil) }
        notifyWorkspaceChanged()
        return failed
    }

    private func jobReadFailures(_ answer: String?, environmentID: String) -> [JobReadFailure] {
        let action = answer.flatMap(LiveGoatCoreClientProjections.parseJSONObject)?["externalJobAction"] as? [String: Any]
        return (action?["failed"] as? [[String: Any]] ?? []).compactMap { failure in
            guard let threadID = LiveHostCatalogStore.nonEmpty(failure["threadId"]) else { return nil }
            let nodeID = LiveHostCatalogStore.nonEmpty((failure["machine"] as? [String: Any])?["nodeId"])
            let machineID = nodeID.map { frames.catalog.transportEnvironmentID(forLocalNodeID: $0) ?? $0 } ?? environmentID
            return JobReadFailure(
                threadID: HostScopedThreadID.format(environmentID: machineID, threadID: threadID),
                message: LiveHostCatalogStore.nonEmpty(failure["message"]) ?? ThreadOrganizeCopy.tryAgain
            )
        }
    }

    // MARK: - Noting

    /// Nil when only this phone marked the thread unread, so the host has nothing to do.
    /// `shown` is where the card on screen ended, or zero.
    private func noteThreadRead(threadID: String, shown: UInt64, held: ThreadReadTarget?) throws -> ThreadReadTarget? {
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
        let sequence = shown > 0 ? shown : max(newestSequence(ofScopedID: scoped), newestSequence(ofScopedID: threadID))
        // RN `commandMethod.ts:1230-1240`. A guessed sequence would also read news the person never saw.
        guard sequence > 0 else {
            throw GoatCoreError.rpcFailure(message: target.remoteMachineWire == nil
                ? GoatL10n.sourceText("Cannot mark thread read before its latest activity is observed.")
                : GoatL10n.sourceText("Cannot mark remote thread read before its latest activity is observed."))
        }
        return ThreadReadTarget(
            scopedID: scoped, environmentID: target.transportEnvironmentID, rawThreadID: target.rawThreadID,
            machine: target.remoteMachineNodeID.map { .init(nodeID: $0, name: target.remoteMachineWire?["name"] as? String ?? $0) },
            sequence: sequence, hostTimeMs: Self.hostTime(of: record)
        )
    }

    /// The newest sequence that arrived for the thread, or zero.
    private func newestSequence(ofScopedID scopedID: String) -> UInt64 {
        max(frames.threadList.lifecycleRecord(forScopedID: scopedID)?.appliedSeq ?? 0, lock.withLock { maxSeqByScopedThread[scopedID] ?? 0 })
    }

    func heldReadTarget(scopedID: String) -> ThreadReadTarget? {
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

    func sendThreadRead(_ target: ThreadReadTarget, visitedAt: Date?) async throws {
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
    func noteAcceptedRead(_ target: ThreadReadTarget, visitedAt: Date?) {
        guard newestSequence(ofScopedID: target.scopedID) <= target.sequence else { return }
        let visitedMs = visitedAt.map { Int64(saturating: $0.timeIntervalSince1970 * 1000.0) } ?? target.hostTimeMs
            ?? Int64(Date().timeIntervalSince1970 * 1000.0)
        frames.markCardLocallyRead(scopedID: target.scopedID, visitedAtMs: visitedMs)
    }

    /// Joins calls with the same key and briefly backs off on transient Pen outbound queue backpressure, so rapid
    /// focus/Priority actions never flood the queue. A refusal of the host is never sent again.
    /// `keepsReason` throws a refusal as `LiveStructuredRPCError`.
    @discardableResult
    func sendRead(environmentID: String, method: String, paramsJSON: String, key: String, keepsReason: Bool = false) async throws -> String? {
        let task: Task<String?, any Error> = lock.withLock {
            if let existing = inFlightMarkReadTasks[key] { return existing }
            let retryDelays = markReadBackpressureRetryDelaysNs
            let created = Task { [weak self] in
                guard let self else { return String?.none }
                defer { self.lock.withLock { _ = self.inFlightMarkReadTasks.removeValue(forKey: key) } }
                var attempt = 0
                while true {
                    do {
                        let requestID = UUID().uuidString
                        if keepsReason {
                            return try await self.performCanonicalRPCWithStructuredError(
                                environmentID: environmentID, method: method, paramsJSON: paramsJSON, clientRequestID: requestID
                            )
                        }
                        return try await self.performCanonicalRPC(
                            environmentID: environmentID, method: method, paramsJSON: paramsJSON, clientRequestID: requestID
                        )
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
        return try await task.value
    }
}
