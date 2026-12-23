import Foundation

extension LiveGoatCoreClient: InboxRequestLoading {
    private var inboxMemory: InboxClientMemory { .of(frames) }

    func preferredInboxOrigin(itemID: String) -> InboxRelayOriginRecord? {
        let connected = Set(connectedEnvironmentIDs())
        return InboxRelayOriginRegistry.preferredLiveOrigin(for: itemID, on: frames, connectedTransports: connected.isEmpty ? nil : connected)
    }

    /// The computer that asks, when this phone is paired with it (`#6417` owning-host routing).
    func inboxOwnerEnvironment(origin: InboxRelayOriginRecord?, meta: InboxResolutionMeta?) -> String? {
        if let owner = origin?.canonicalOwnerID.trimmingCharacters(in: .whitespacesAndNewlines), !owner.isEmpty {
            return lock.withLock { pairedMachines.values.first { $0.nodeID == owner }?.environmentID } ?? owner
        }
        guard let node = meta?.remoteMachineNodeID?.trimmingCharacters(in: .whitespacesAndNewlines), !node.isEmpty else { return nil }
        return frames.catalog.transportEnvironmentID(forLocalNodeID: node)
            ?? lock.withLock { pairedMachines.values.first { $0.nodeID == node }?.environmentID }
    }

    // MARK: InboxRequestLoading

    func inboxRequestAccess(for item: InboxDecisionItem) -> InboxRequestAccess {
        let origin = preferredInboxOrigin(itemID: item.id), meta = frames.inboxResolutionMeta(for: item.id)
        guard origin != nil || meta != nil else { return .complete(item) }
        let owner = inboxOwnerEnvironment(origin: origin, meta: meta).flatMap { env in lock.withLock { socketIDByEnv[env] != nil } ? env : nil }
        let carrier = owner ?? origin?.transportEnvironmentID ?? meta?.environmentID ?? item.machineID
        let isConnected = lock.withLock { socketIDByEnv[carrier] != nil }
        let host = frames.botSettings.snapshot(for: carrier)
        let canOperate = host.canOperate(connected: isConnected)
        let requestID = [meta?.requestID, origin?.requestID].lazy.compactMap { $0 }.first { !$0.isEmpty }
        let state: InboxRequestState = if origin?.isOwnerOnly == true || requestID.map(InboxRequestMatcher.isOwnerOnly) == true {
            .ownerOnly
        } else {
            item.canOperate ? .ready : .needsLoading
        }
        return InboxRequestAccess(
            canOperate: canOperate, isPermissionMissing: isConnected && host.phoneHelloReceived && !canOperate, state: state,
            machineName: origin?.remoteMachineName ?? meta?.remoteMachineName ?? frames.hostLabel(for: item.machineID)
        )
    }

    func loadInboxRequest(
        for item: InboxDecisionItem, threadID: String, machineID: String?, keeping: String?, answered: Set<String>
    ) async throws -> InboxLoadedRequest {
        guard let listed = frames.inboxResolutionMeta(for: item.id) else { throw InboxRequestLoadError.closed }
        var detail = try await loadThreadDetail(threadID: threadID, machineID: machineID)
        guard !detail.isMachineOffline else { throw GoatCoreError.environmentOffline(environmentID: item.machineID) }
        let thread = try resolveReadPageTarget(threadID: threadID, machineID: machineID).cacheScopedID
        let exact = listed.requestID.isEmpty ? nil : listed.requestID

        // A request that waits while other work goes on can lie behind the newest page.
        for olderPages in 0... {
            try Task.checkCancellation()
            let open = InboxRequestMatcher.openRequests(in: historyPages.cachedParsedPage(scopedThreadID: thread)?.lines ?? [])
                .filter { !answered.contains($0.id) }
            if let match = InboxRequestMatcher.match(requestID: exact, kind: listed.requestKind, title: item.title, keeping: keeping, in: open) {
                guard let request = InboxRequestMatcher.content(of: match, in: detail) else { break }
                inboxMemory.record(Self.resolution(of: request, kind: match.kind, listed: listed))
                return request
            }
            guard olderPages < 3, detail.hasMoreHistory, let before = detail.oldestHistorySeq else { break }
            detail = try await loadOlderThreadHistory(
                threadID: threadID, machineID: machineID, beforeSeq: before, limit: ThreadHistoryPageMerger.defaultPageLimit
            ).detail
        }
        inboxMemory.forget(itemID: item.id)
        throw InboxRequestLoadError.closed
    }

    /// The listed facts with the thread's own request in them.
    private static func resolution(of request: InboxLoadedRequest, kind: String, listed: InboxResolutionMeta) -> InboxResolutionMeta {
        let choices = request.decision?.options.map { (id: $0.id, label: $0.label) }
            ?? request.questions.first?.options.map { (id: $0.answerValue, label: $0.label) } ?? []
        return InboxResolutionMeta(
            itemID: listed.itemID, environmentID: listed.environmentID, threadID: listed.threadID, requestID: request.requestID,
            source: kind == "decision" ? "decision" : listed.source, requestKind: kind, firstQuestionID: request.questions.first?.id,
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
            throw (error as? LiveStructuredRPCError).map { GoatCoreError.rpcFailure(message: $0.message) } ?? error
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

    /// The host names a reason for every refusal. These reasons say that the hub cannot tell what became of the answer, and an
    /// error without a reason says that no answer came.
    private static func isDecided(_ error: any Error) -> Bool {
        guard let refusal = error as? LiveStructuredRPCError else { return false }
        return !["peer_unreachable", "remote_unreachable", "unknown_outcome", "outcome_unknown", "no_answer", "timeout", "timed_out"]
            .contains(refusal.reason.lowercased())
    }
}
