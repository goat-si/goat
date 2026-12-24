import Foundation

/// Sends read marks: the threads of one machine in one `mark_read_many` where its host takes that, otherwise one
/// `mark_read` each (web: `packages/goat2-client/src/readMarks.ts`).
extension LiveGoatCoreClient {
    /// One thread's read mark, ready to send.
    struct ReadMarkRequest {
        let threadID: String
        let scoped: String
        let target: ThreadListRPCTarget
        let seq: UInt64
        /// The machine that owns the thread, behind the host that carries the command.
        var route: String { target.transportEnvironmentID + "|" + (target.remoteMachineNodeID ?? "") }
    }

    /// `MARK_READ_MANY_MAX` in `crates/goat2-contracts/src/limits.rs`.
    private static let readMarksPerCommand = 500
    /// The host or the machine does not take the batch at all, and marked nothing. The native client hands over a refusal's
    /// code without its reason, so an older machine's remote_outdated arrives as failed_precondition.
    private static let batchRefusals: Set<String> = ["failed_precondition", "remote_outdated", "invalid_request", "bad_frame", "remote_unsupported"]

    /// Marks many threads read; the threads that failed, with their errors.
    public func markThreadsRead(threadIDs: [String], visitedAt: Date?) async -> [String: any Error] {
        var failures: [String: any Error] = [:]
        var routes: [String] = []
        var marksByRoute: [String: [ReadMarkRequest]] = [:]
        for id in threadIDs {
            do {
                guard let mark = try prepareReadMark(threadID: id) else { continue }
                if marksByRoute[mark.route] == nil { routes.append(mark.route) }
                marksByRoute[mark.route, default: []].append(mark)
            } catch {
                failures[id] = error
            }
        }
        for route in routes {
            let marks = marksByRoute[route] ?? []
            for start in stride(from: 0, to: marks.count, by: Self.readMarksPerCommand) {
                let chunk = Array(marks[start ..< min(start + Self.readMarksPerCommand, marks.count)])
                let failed: [String: any Error]
                if let answers = await sendReadMarkBatch(chunk, visitedAt: visitedAt) {
                    failed = answers
                } else {
                    failed = await markThreadsReadOneByOne(threadIDs: chunk.map(\.threadID), visitedAt: visitedAt)
                }
                failures.merge(failed) { first, _ in first }
            }
        }
        return failures
    }

    /// The threads the batch did not mark, or nil when it is not taken there and single marks must be sent.
    private func sendReadMarkBatch(_ marks: [ReadMarkRequest], visitedAt: Date?) async -> [String: any Error]? {
        guard marks.count > 1, let first = marks.first,
              frames.threadList.hostStatus(for: first.target.transportEnvironmentID).markReadMany,
              !lock.withLock({ unbatchedReadMarkRoutes.contains(first.route) })
        else { return nil }
        var params: [String: Any] = ["entries": marks.map { ["threadId": $0.target.rawThreadID, "seq": $0.seq] as [String: Any] }]
        if let machine = first.target.remoteMachineWire { params["machine"] = machine }
        func all(_ error: any Error) -> [String: any Error] {
            Dictionary(marks.map { ($0.threadID, error) }, uniquingKeysWith: { first, _ in first })
        }
        let raw: String?
        do {
            raw = try await sendReadMarkBatchCommand(
                environmentID: first.target.transportEnvironmentID,
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params)
            )
        } catch let refusal as LiveStructuredRPCError where Self.batchRefusals.contains(refusal.reason) {
            lock.withLock { _ = unbatchedReadMarkRoutes.insert(first.route) }
            return nil
        } catch {
            return all(error)
        }
        // An answer without the per-thread result says nothing about any thread: never taken as marked.
        guard let value = raw.flatMap(LiveGoatCoreClientProjections.parseJSONObject),
              let result = value["markReadMany"] as? [String: Any], let failed = result["failed"] as? [[String: Any]]
        else {
            return all(GoatCoreError.rpcFailure(message: "The computer did not say which threads it marked. Try again."))
        }
        let failedIDs = Set(failed.compactMap { $0["threadId"] as? String })
        var failures: [String: any Error] = [:]
        for mark in marks {
            if failedIDs.contains(mark.target.rawThreadID) {
                failures[mark.threadID] = GoatCoreError.rpcFailure(message: "Some threads could not be marked as read.")
            } else {
                finishReadMark(mark, visitedAt: visitedAt)
            }
        }
        return failures
    }

    /// Sends one batch, and again after a short wait while the outbound queue is full, like a single mark.
    private func sendReadMarkBatchCommand(environmentID: String, paramsJSON: String) async throws -> String? {
        for delay in markReadBackpressureRetryDelaysNs {
            do {
                return try await performReadMarkBatch(environmentID: environmentID, paramsJSON: paramsJSON)
            } catch let error where GoatCoreError.isTransportBackpressure(error) {
                try await Task.sleep(nanoseconds: delay)
            }
        }
        return try await performReadMarkBatch(environmentID: environmentID, paramsJSON: paramsJSON)
    }

    private func performReadMarkBatch(environmentID: String, paramsJSON: String) async throws -> String? {
        try await performCanonicalRPCWithStructuredError(
            environmentID: environmentID, method: "mark_read_many", paramsJSON: paramsJSON, clientRequestID: UUID().uuidString
        )
    }

    /// Clears this phone's own unread mark and works out what to send; nil when the host has nothing to do.
    func prepareReadMark(threadID: String) throws -> ReadMarkRequest? {
        // The unread mark lives on this phone, so it goes whatever the host answers.
        let wasMarked = frames.threadList.facts.manualUnread.clear([threadID])
        // A thread that is unread only on this phone leaves the host nothing to do, and an older host could refuse the call.
        if wasMarked, let card = frames.threadList.lifecycleRecord(forScopedID: threadID), !card.unread,
           !frames.threadList.buildThreadListLifecycle(forScopedID: threadID, hasLocalOutboxSend: false, isConnected: true, now: Date()).isWoke {
            notifyWorkspaceChanged()
            return nil
        }
        let target = try resolveThreadListTarget(for: threadID, remoteCapability: \.remoteMarkRead)
        let scoped = HostScopedThreadID.format(
            environmentID: target.remoteMachineNodeID ?? target.transportEnvironmentID,
            threadID: target.rawThreadID
        )
        frames.threadList.facts.manualUnread.clear([scoped])
        let cardSeq = frames.threadList.lifecycleRecord(forScopedID: scoped)?.appliedSeq
            ?? frames.threadList.lifecycleRecord(forScopedID: threadID)?.appliedSeq
        let cachedMaxSeq = lock.withLock { maxSeqByScopedThread[scoped] ?? maxSeqByScopedThread[threadID] }
        let observedSeq = max(cardSeq ?? 0, cachedMaxSeq ?? 0)

        let wireSeq: UInt64
        if target.remoteMachineWire != nil {
            // Matches RN `commandMethod.ts:1230-1240`: remote mark_read requires an observed sequence.
            guard observedSeq > 0 else {
                throw GoatCoreError.rpcFailure(
                    message: "Cannot mark remote thread read before its latest activity is observed."
                )
            }
            wireSeq = observedSeq
        } else {
            wireSeq = observedSeq > 0 ? observedSeq : UInt64(LiveGoatCoreClientProjections.maxSafeWireInteger)
        }
        return ReadMarkRequest(threadID: threadID, scoped: scoped, target: target, seq: wireSeq)
    }

    /// The host took the mark: advances the local `visitedAt` watermark.
    func finishReadMark(_ mark: ReadMarkRequest, visitedAt: Date?) {
        let rec = frames.threadList.lifecycleRecord(forScopedID: mark.scoped)
            ?? frames.threadList.lifecycleRecord(forScopedID: mark.threadID)
        let effectiveVisitedMs: Int64
        if let visitedAt {
            effectiveVisitedMs = Int64(visitedAt.timeIntervalSince1970 * 1000.0)
        } else {
            // Prefer host timestamps (`wokeAt`, `updatedAt`) to avoid device clock-skew suppression.
            let hostTimes = [rec?.wokeAtMs, rec?.updatedAtMs].compactMap { $0 }.filter { $0 > 0 }
            effectiveVisitedMs = hostTimes.max() ?? Int64(Date().timeIntervalSince1970 * 1000.0)
        }
        frames.markCardLocallyRead(scopedID: mark.scoped, visitedAtMs: effectiveVisitedMs)
        notifyWorkspaceChanged()
    }
}
