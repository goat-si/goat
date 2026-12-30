import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

extension LiveGoatCoreClient: InboxRequestLoading {
    private var inboxMemory: InboxClientMemory { .of(frames) }

    func pairedInboxComputers() -> [InboxPairedComputer] {
        lock.withLock {
            pairedMachines.values.map { ($0.environmentID, $0.nodeID, $0.displayName, socketIDByEnv[$0.environmentID] != nil) }
        }
    }

    // MARK: InboxRequestLoading

    func inboxRow(for item: InboxDecisionItem) -> FfiInboxRow? {
        try? frames.currentInboxFleet.find(wanted: InboxAnswerRef(item).wanted)
    }

    func inboxRequestAccess(for item: InboxDecisionItem) -> InboxRequestAccess {
        guard let row = inboxRow(for: item) else { return .complete(item) }
        let host = frames.botSettings.snapshot(for: row.routeEnvironmentId)
        let isConnected = lock.withLock { socketIDByEnv[row.routeEnvironmentId] != nil }
        let canOperate = host.canOperate(connected: isConnected)
        let state: InboxRequestPhase = switch row.readiness {
        case .ready: .ready
        case .needsLoading: .needsLoading
        case .ownerOnly: .ownerOnly
        case .unsupported: .unsupported
        }
        return InboxRequestAccess(
            canOperate: canOperate, isPermissionMissing: isConnected && host.phoneHelloReceived && !canOperate, state: state,
            machineName: row.ownerName ?? frames.hostLabel(for: item.machineID)
        )
    }

    func loadInboxRequest(
        for item: InboxDecisionItem, threadID: String, machineID: String?, keeping: String?, answered: [String]
    ) async throws -> InboxLoadedRequest {
        guard let row = inboxRow(for: item), let listed = frames.inboxMeta(of: row) else { throw InboxRequestLoadError.closed }
        // The thread is read the way the answer goes. A paired computer that is away is reached through the hub that lists it.
        var (threadID, machineID) = (threadID, machineID)
        if let machine = row.routeMachine {
            let remote = inboxEncodeRemoteMachineThreadID(nodeID: machine.nodeId, rawThreadID: row.threadId)
            threadID = HostScopedThreadID.format(environmentID: row.routeEnvironmentId, threadID: remote)
            machineID = row.routeEnvironmentId
        }
        let wanted = FfiInboxListedRequest(requestId: row.requestId, kind: row.facts.kind, words: [item.title, item.summary])
        var detail = try await loadThreadDetail(threadID: threadID, machineID: machineID)
        guard !detail.isMachineOffline else { throw GoatCoreError.environmentOffline(environmentID: item.machineID) }
        let thread = try resolveReadPageTarget(threadID: threadID, machineID: machineID).cacheScopedID

        // A request that waits while other work goes on can lie behind the newest page.
        var pageLimit = ThreadHistoryPageMerger.defaultPageLimit
        for olderPages in 0... {
            try Task.checkCancellation()
            let page = historyPages.cachedParsedPage(scopedThreadID: thread)
            let lines = try JSONSerialization.data(withJSONObject: page?.lines ?? [])
            let open = try inboxOpenRequests(linesJson: String(decoding: lines, as: UTF8.self))
            let match = inboxMatchRequest(listed: wanted, open: open, keeping: keeping, answered: answered)
            if let found = open.first(where: { $0.requestId == match }), found.readiness != .needsLoading {
                guard let request = InboxRequestContent.content(of: found, in: detail)
                    ?? (found.readiness == .ready ? nil : InboxLoadedRequest(requestID: found.requestId, readiness: found.readiness))
                else { break }
                inboxMemory.record(Self.resolution(of: request, opened: found, listed: listed, itemID: item.id))
                return request
            }
            // Where these lines start. The thread on screen can start further back, with lines missing in between.
            guard olderPages < 8, page?.hasMore ?? detail.hasMoreHistory, let before = page?.oldestSeq ?? detail.oldestHistorySeq else { break }
            detail = try await loadOlderThreadHistory(
                threadID: threadID, machineID: machineID, beforeSeq: before, limit: pageLimit
            ).detail
            pageLimit = min(500, pageLimit * 2)
        }
        inboxMemory.forget(itemID: item.id)
        throw InboxRequestLoadError.closed
    }

    /// The listed facts with the thread's own request in them.
    private static func resolution(
        of request: InboxLoadedRequest, opened: FfiInboxOpenRequest, listed: InboxResolutionMeta, itemID: String
    ) -> InboxResolutionMeta {
        let wireKind = LiveGoatCoreClientProjections.parseJSONObject(opened.openedJson)?["kind"] as? String
        let choices = request.decision?.options.map { (id: $0.id, label: $0.label) }
            ?? request.questions.first?.options.map { (id: $0.answerValue, label: $0.label) } ?? []
        return InboxResolutionMeta(
            itemID: itemID, environmentID: listed.environmentID, threadID: listed.threadID, requestID: request.requestID,
            source: opened.kind == .decision ? "decision" : listed.source, requestKind: wireKind ?? listed.requestKind, firstQuestionID: request.questions.first?.id,
            options: choices, remoteMachineNodeID: listed.remoteMachineNodeID, remoteMachineName: listed.remoteMachineName,
            secretRequestKind: request.secret?.requestKind
        )
    }

    // MARK: Sending

    /// Sends an answer. A try whose outcome is unknown keeps its key, so the host carries the same answer out once.
    @discardableResult
    func sendInboxAnswer(environmentID: String, method: String, payload: [String: Any]) async throws -> String? {
        let command = Self.inboxCommand(environmentID: environmentID, method: method, payload: payload)
        do {
            let answer = try await performCanonicalRPCWithStructuredError(
                environmentID: environmentID, method: method, paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
                clientRequestID: inboxMemory.answerKey(for: command)
            )
            inboxMemory.settle(command)
            return answer
        } catch {
            if Self.isDecided(error) { inboxMemory.settle(command) }
            throw (error as? LiveStructuredRPCError).map { InboxAnswerError(message: $0.message, failure: inboxAnswerFailure(reason: $0.reason)) } ?? error
        }
    }

    func inboxAnswerKey(environmentID: String, method: String, payload: [String: Any]) -> String {
        inboxMemory.answerKey(for: Self.inboxCommand(environmentID: environmentID, method: method, payload: payload))
    }

    func settleInboxAnswer(environmentID: String, method: String, payload: [String: Any]) {
        inboxMemory.settle(Self.inboxCommand(environmentID: environmentID, method: method, payload: payload))
    }

    private static func inboxCommand(environmentID: String, method: String, payload: [String: Any]) -> String {
        let json = (try? JSONSerialization.data(withJSONObject: payload, options: [.sortedKeys])).map { String(decoding: $0, as: UTF8.self) }
        return [environmentID, method, json ?? LiveGoatCoreClientProjections.encodeJSON(payload)].joined(separator: "\n")
    }

    /// The host names a reason for every refusal. Some say that the hub cannot tell what became of the answer, and an error
    /// without a reason says that no answer came.
    private static func isDecided(_ error: any Error) -> Bool {
        (error as? LiveStructuredRPCError).map { inboxAnswerFailure(reason: $0.reason) != .unknown } ?? false
    }
}
