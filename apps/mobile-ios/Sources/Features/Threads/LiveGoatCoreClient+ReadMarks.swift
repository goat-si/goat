import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Some threads of one read call could not be read.
struct ThreadReadsFailure: Error, LocalizedError {
    let threadIDs: [String]
    let cause: any Error
    var errorDescription: String? { cause.localizedDescription }
}

/// Sends the reads that wait on this phone. One whose computer is away stays and goes out when it is back.
extension LiveGoatCoreClient {
    /// Keeps reads, shows them, and gives the call that sends them. 'threadIDs' are the caller's names by scoped id.
    func queueReads(_ targets: [ThreadReadTarget], threadIDs: [String: String]) -> ThreadReadRequest {
        let left = Set(frames.waitingReads.note(targets))
        frames.waitingReadsChanged()
        // Said hello, and its status is still on the way or never comes.
        for environmentID in Set(targets.map(\.environmentID)) where frames.fleetPages.hasNegotiatedHello(for: environmentID) {
            guard let socketID = lock.withLock({ socketIDByEnv[environmentID] }), !frames.waitingReads.isReady(environmentID, socketID: socketID) else { continue }
            frames.waitingReads.hostReady(environmentID, socketID: socketID, status: frames.threadList.hostStatus(for: environmentID))
        }
        return ThreadReadRequest(threadIDs: targets.map { threadIDs[$0.scopedID] ?? $0.scopedID }, isWaiting: true) { [weak self] visitedAt in
            guard let self else { return }
            self.frames.waitingReads.setVisit(visitedAt, of: threadIDs.keys)
            // The screen can close meanwhile. The answers must still arrive.
            var refused = await Task { await self.sendWaitingReads() }.value
            for id in left { refused[id] = GoatCoreError.rpcFailure(message: Self.notMarked) }
            self.notifyWorkspaceChanged()
            let mine = refused.filter { threadIDs[$0.key] != nil }
            guard let cause = mine.first?.value else { return }
            throw ThreadReadsFailure(threadIDs: mine.keys.compactMap { threadIDs[$0] }, cause: cause)
        }
    }

    /// Sends what can go out now. Gives the threads that were refused for good.
    @discardableResult
    func sendWaitingReads() async -> [String: any Error] {
        await withTaskGroup(of: [String: any Error].self) { group in
            func start() {
                for command in frames.waitingReads.nextCommands() { group.addTask { await self.send(command) } }
            }
            var refused: [String: any Error] = [:]
            start()
            while let next = await group.next() {
                refused.merge(next) { $1 }
                start()
            }
            return refused
        }
    }

    /// For news from a host. Does nothing when no read waits for it.
    func resumeWaitingReads() {
        guard !frames.waitingReads.isEmpty else { return }
        Task { [weak self] in
            guard let self else { return }
            await self.sendWaitingReads()
            self.notifyWorkspaceChanged()
        }
    }

    private func send(_ command: FfiReadCommand) async -> [String: any Error] {
        var answer: String?, code: String?, cause: any Error = GoatCoreError.rpcFailure(message: Self.notMarked)
        do {
            answer = try await sendRead(
                environmentID: command.hostId, method: command.method, paramsJSON: command.paramsJson,
                key: "\(command.hostId)::\(command.paramsJson)", keepsReason: true
            ) ?? "{}"
        } catch {
            code = (error as? LiveStructuredRPCError)?.reason
            if code != nil { cause = error }
        }
        let outcome = frames.waitingReads.finish(command, answer: answer, errorCode: code, isOnline: frames.isMachineOnline) { read in
            for mark in read {
                noteAcceptedRead(ThreadReadTarget(
                    scopedID: mark.key, environmentID: mark.route.hostId, rawThreadID: mark.threadId, machine: nil, sequence: mark.seq,
                    hostTimeMs: heldReadTarget(scopedID: mark.key)?.hostTimeMs
                ), visitedAt: frames.waitingReads.takeVisit(mark.key))
            }
        }
        frames.waitingReadsChanged()
        return outcome.refused.reduce(into: [:]) { $0[$1.key] = cause }
    }

    private static let notMarked = "Some threads could not be marked as read."
}
