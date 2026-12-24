import Foundation

/// Some threads of one read call could not be read.
struct ThreadReadsFailure: Error, LocalizedError {
    let threadIDs: [String]
    let cause: any Error
    var errorDescription: String? { cause.localizedDescription }
}

/// Reads single threads: those of one machine with one `mark_read_many` where its host takes that, otherwise with one
/// `mark_read` each (web: `packages/goat2-client/src/readMarks.ts`).
extension LiveGoatCoreClient {
    struct NotedThreadRead: Sendable {
        let threadID: String
        let target: ThreadReadTarget
        /// The machine that owns the thread, behind the host that carries the command.
        var route: String { target.environmentID + "|" + (target.machine?.nodeID ?? "") }
    }

    /// `MARK_READ_MANY_MAX` in `crates/goat2-contracts/src/limits.rs`.
    private static let readsPerCommand = 500
    /// The host or the machine does not take the batch at all, and marked nothing. The native client hands over a refusal's
    /// code without its reason, so an older machine's remote_outdated arrives as failed_precondition.
    private static let batchRefusals: Set<String> = ["failed_precondition", "remote_outdated", "invalid_request", "bad_frame", "remote_unsupported"]

    func takesReadBatches(_ read: NotedThreadRead) -> Bool {
        frames.threadList.hostStatus(for: read.target.environmentID).markReadMany
            && !lock.withLock { unbatchedReadMarkRoutes.contains(read.route) }
    }

    /// One call for as many threads of one machine as its host takes at once.
    func readBatches(_ reads: [NotedThreadRead]) -> [ThreadReadRequest] {
        var routes: [String] = [], byRoute: [String: [NotedThreadRead]] = [:]
        for read in reads {
            if byRoute[read.route] == nil { routes.append(read.route) }
            byRoute[read.route, default: []].append(read)
        }
        return routes.flatMap { route -> [ThreadReadRequest] in
            let all = byRoute[route] ?? []
            return stride(from: 0, to: all.count, by: Self.readsPerCommand).map { start in
                let chunk = Array(all[start ..< min(start + Self.readsPerCommand, all.count)])
                return ThreadReadRequest(threadIDs: chunk.map(\.threadID)) { [weak self] visitedAt in
                    try await self?.sendReads(chunk, visitedAt: visitedAt)
                }
            }
        }
    }

    private func sendReads(_ reads: [NotedThreadRead], visitedAt: Date?) async throws {
        if reads.count == 1 { return try await sendThreadRead(reads[0].target, visitedAt: visitedAt) }
        guard let refused = try await sendReadBatch(reads) else { return try await sendOneByOne(reads, visitedAt: visitedAt) }
        for read in reads where !refused.contains(read.target.rawThreadID) { noteAcceptedRead(read.target, visitedAt: visitedAt) }
        notifyWorkspaceChanged()
        let failed = reads.filter { refused.contains($0.target.rawThreadID) }.map(\.threadID)
        guard failed.isEmpty else {
            throw ThreadReadsFailure(threadIDs: failed, cause: GoatCoreError.rpcFailure(message: "Some threads could not be marked as read."))
        }
    }

    /// The host's ids of the threads it did not mark, or nil when the batch is not taken there and single marks must be sent.
    private func sendReadBatch(_ reads: [NotedThreadRead]) async throws -> Set<String>? {
        guard let first = reads.first, takesReadBatches(first) else { return nil }
        var params: [String: Any] = ["entries": reads.map { ["threadId": $0.target.rawThreadID, "seq": $0.target.sequence] as [String: Any] }]
        if let machine = first.target.machine { params["machine"] = ["nodeId": machine.nodeID, "name": machine.name] }
        let paramsJSON = LiveGoatCoreClientProjections.encodeJSON(params)
        let answer: String?
        do {
            answer = try await sendRead(
                environmentID: first.target.environmentID, method: "mark_read_many", paramsJSON: paramsJSON,
                key: "many::\(first.route)::\(paramsJSON)", keepsReason: true
            )
        } catch let refusal as LiveStructuredRPCError where Self.batchRefusals.contains(refusal.reason) {
            lock.withLock { _ = unbatchedReadMarkRoutes.insert(first.route) }
            return nil
        }
        // An answer without the per-thread result says nothing about any thread: never taken as marked.
        guard let value = answer.flatMap(LiveGoatCoreClientProjections.parseJSONObject),
              let result = value["markReadMany"] as? [String: Any], let failed = result["failed"] as? [[String: Any]]
        else {
            throw GoatCoreError.rpcFailure(message: "The computer did not say which threads it marked. Try again.")
        }
        return Set(failed.compactMap { $0["threadId"] as? String })
    }

    /// A full outbound queue stops the rest: more calls would only fill it again.
    private func sendOneByOne(_ reads: [NotedThreadRead], visitedAt: Date?) async throws {
        var failed: [String] = [], cause: (any Error)?
        for (index, read) in reads.enumerated() {
            do {
                try await sendThreadRead(read.target, visitedAt: visitedAt)
            } catch {
                failed.append(read.threadID)
                cause = error
                guard GoatCoreError.isTransportBackpressure(error) else { continue }
                failed += reads[(index + 1)...].map(\.threadID)
                break
            }
        }
        if let cause { throw ThreadReadsFailure(threadIDs: failed, cause: cause) }
    }
}
