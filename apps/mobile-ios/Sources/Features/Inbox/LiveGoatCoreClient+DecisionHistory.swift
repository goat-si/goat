import Foundation

/// Lists a machine's decisions for the Decisions screen, kept inside `Sources/Features/Inbox` so there is zero overlap with
/// `Sources/Features/Threads`.
public protocol DecisionHistoryRPCClientCalls: Sendable {
    func listDecisionHistory(
        environmentID: String,
        includeClosed: Bool,
        limit: Int
    ) async throws -> DecisionHistoryPage
}

/// Thread-safe lookup mapping decision history items back to their source `(threadID, machineID)`
/// for tap-to-open-thread navigation without mutating `DecisionHistoryItem` in `Sources/Features/PRs`.
public enum DecisionHistoryThreadLookup {
    public struct ThreadRef: Sendable, Equatable, Hashable {
        public let threadID: String
        public let machineID: String

        public init(threadID: String, machineID: String) {
            self.threadID = threadID
            self.machineID = machineID
        }
    }

    private final class Store: @unchecked Sendable {
        private static let maxEntries = 512
        private let lock = NSLock()
        private var map: [String: ThreadRef] = [:]
        private var order: [String] = []

        func register(environmentID: String, itemID: String, ref: ThreadRef) {
            let key = "\(environmentID)\u{1F}\(itemID)"
            lock.withLock {
                if map[key] == nil {
                    order.append(key)
                }
                map[key] = ref
                if order.count > Self.maxEntries {
                    let evicted = order.removeFirst()
                    map.removeValue(forKey: evicted)
                }
            }
        }

        func lookup(environmentID: String, itemID: String) -> ThreadRef? {
            let key = "\(environmentID)\u{1F}\(itemID)"
            return lock.withLock { map[key] }
        }

        func clear() {
            lock.withLock {
                map.removeAll()
                order.removeAll()
            }
        }
    }

    private static let store = Store()

    public static func register(environmentID: String, itemID: String, threadID: String, machineID: String) {
        let trimmedThread = threadID.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedMachine = machineID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedThread.isEmpty, !trimmedMachine.isEmpty else { return }
        let scopedThread = HostScopedThreadID.parse(trimmedThread) != nil
            ? trimmedThread
            : HostScopedThreadID.format(environmentID: trimmedMachine, threadID: trimmedThread)
        store.register(
            environmentID: environmentID,
            itemID: itemID,
            ref: ThreadRef(threadID: scopedThread, machineID: trimmedMachine)
        )
    }

    /// Resolves the source thread ref for a `DecisionHistoryItem`: checks recorded `from.threadId`
    /// metadata first, then falls back to canonical `decision:<threadId>:<reqId>` /
    /// `pending:<threadId>:<reqId>` prefix parsing (RN `decisionMethod.ts:392-406`).
    public static func resolveThreadRef(
        for item: DecisionHistoryItem,
        fallbackEnvironmentID: String
    ) -> ThreadRef? {
        let envID = item.environmentID?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            ?? fallbackEnvironmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        if !envID.isEmpty, let registered = store.lookup(environmentID: envID, itemID: item.id) {
            return registered
        }
        if !fallbackEnvironmentID.isEmpty,
           fallbackEnvironmentID != envID,
           let registered = store.lookup(environmentID: fallbackEnvironmentID, itemID: item.id) {
            return registered
        }
        guard !envID.isEmpty, let rawThreadID = parsePrefixedThreadID(from: item.id) else {
            return nil
        }
        let scoped = HostScopedThreadID.format(environmentID: envID, threadID: rawThreadID)
        return ThreadRef(threadID: scoped, machineID: envID)
    }

    static func parsePrefixedThreadID(from itemID: String) -> String? {
        let isDecision = itemID.hasPrefix("decision:")
        let isPending = !isDecision && itemID.hasPrefix("pending:")
        guard isDecision || isPending else { return nil }
        let prefixLength = isDecision ? "decision:".count : "pending:".count
        let rest = itemID.dropFirst(prefixLength)
        guard let sep = rest.firstIndex(of: ":"),
              sep > rest.startIndex,
              rest.index(after: sep) < rest.endIndex else {
            return nil
        }
        let rawThread = String(rest[..<sep])
        let decoded = isPending ? (rawThread.removingPercentEncoding ?? rawThread) : rawThread
        return decoded.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
    }

    static func resetForTesting() {
        store.clear()
    }
}

extension LiveGoatCoreClient: DecisionHistoryRPCClientCalls {
    private struct DecisionHistoryTargetRoute {
        let transportEnvironmentID: String
        let targetMachineID: String
        let targetNodeID: String?
        let hostName: String
        let remoteMachineWire: [String: Any]?
    }

    private func resolveDecisionHistoryRoute(environmentID: String) throws -> DecisionHistoryTargetRoute {
        let trimmed = environmentID.trimmingCharacters(in: .whitespacesAndNewlines)
        let directEnvID = try? resolveEnvironmentID(explicit: trimmed.isEmpty ? nil : trimmed)

        // 1. Direct attached socket on this environment.
        if let envID = directEnvID,
           lock.withLock({ socketIDByEnv[envID] != nil }) {
            let hostName = lock.withLock { pairedMachines[envID]?.displayName }
                ?? frames.hostLabel(for: envID)
                ?? envID
            return DecisionHistoryTargetRoute(
                transportEnvironmentID: envID,
                targetMachineID: envID,
                targetNodeID: lock.withLock { pairedMachines[envID]?.nodeID },
                hostName: hostName,
                remoteMachineWire: nil
            )
        }

        // 2. Relayed fleet peer or 1-hop governor paired machine reachable via a connected Home Hub.
        let requestedID = trimmed.isEmpty ? (directEnvID ?? "") : trimmed
        let pairedMatch: (displayName: String, nodeID: String)? = lock.withLock {
            guard let rec = pairedMachines[requestedID] else { return nil }
            return (rec.displayName, rec.nodeID)
        }
        let connectedEnvs = Set(connectedEnvironmentIDs())
        if !requestedID.isEmpty,
           !connectedEnvs.isEmpty,
           let peer = frames.catalog.liveFleetPeers(connectedTransports: connectedEnvs).first(where: { candidate in
               guard !candidate.isHidden,
                     candidate.isEnabled,
                     candidate.isOnline,
                     connectedEnvs.contains(candidate.transportEnvironmentID) else {
                   return false
               }
               if candidate.nodeID == requestedID { return true }
               if let pairedNode = pairedMatch?.nodeID, !pairedNode.isEmpty, candidate.nodeID == pairedNode {
                   return true
               }
               return false
           }) {
            let label = peer.label.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                ?? pairedMatch?.displayName.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                ?? requestedID
            return DecisionHistoryTargetRoute(
                transportEnvironmentID: peer.transportEnvironmentID,
                targetMachineID: requestedID,
                targetNodeID: peer.nodeID,
                hostName: label,
                remoteMachineWire: ["nodeId": peer.nodeID, "name": label]
            )
        }

        let fallbackEnvID = try resolveEnvironmentID(explicit: trimmed.isEmpty ? nil : trimmed)
        _ = try requireAttachedSocket(for: fallbackEnvID)
        let hostName = lock.withLock { pairedMachines[fallbackEnvID]?.displayName }
            ?? frames.hostLabel(for: fallbackEnvID)
            ?? fallbackEnvID
        return DecisionHistoryTargetRoute(
            transportEnvironmentID: fallbackEnvID,
            targetMachineID: fallbackEnvID,
            targetNodeID: lock.withLock { pairedMachines[fallbackEnvID]?.nodeID },
            hostName: hostName,
            remoteMachineWire: nil
        )
    }

    /// The host's open requests, from the inbox list its connection already keeps. No host answers `decision.list` over a phone's
    /// socket (`ClientFrame`, `crates/goat2-contracts/src/subscribe.rs`), so none is sent, and closed requests stay unknown
    /// here whatever `includeClosed` says.
    public func listDecisionHistory(
        environmentID: String,
        includeClosed: Bool,
        limit: Int
    ) async throws -> DecisionHistoryPage {
        let route = try resolveDecisionHistoryRoute(environmentID: environmentID)
        _ = try requireAttachedSocket(for: route.transportEnvironmentID)
        // The host refuses an inbox over one frame to the subscription made on connect, which does not take parts
        // (`feeds_inbox.rs`). Only a connection without a list asks again; the fixed subscription id replaces itself.
        if frames.threadList.inboxFeed(for: route.transportEnvironmentID) == nil {
            reloadInboxFeed(environmentIDs: [route.transportEnvironmentID])
        }
        return inboxPage(route: route, limit: max(1, min(limit, DecisionHistoryRules.pageLimit)))
    }

    private func inboxPage(route: DecisionHistoryTargetRoute, limit: Int) -> DecisionHistoryPage {
        let matchingItems: [InboxDecisionItem]
        if route.remoteMachineWire != nil {
            matchingItems = frames.liveInboxItems().filter { item in
                item.machineID == route.targetMachineID
                    || (route.targetNodeID.map { !$0.isEmpty && item.machineID == $0 } ?? false)
            }
        } else {
            matchingItems = frames.liveInboxItems(environmentID: route.transportEnvironmentID).filter { item in
                item.machineID.isEmpty
                    || item.machineID == route.targetMachineID
                    || (route.targetNodeID.map { !$0.isEmpty && item.machineID == $0 } ?? false)
            }
        }
        let capped = Array(matchingItems.prefix(limit))
        let mapped: [DecisionHistoryItem] = capped.map { item in
            let targetEnv = item.machineID.isEmpty ? route.targetMachineID : item.machineID
            DecisionHistoryThreadLookup.register(
                environmentID: route.targetMachineID,
                itemID: item.id,
                threadID: item.threadID,
                machineID: targetEnv
            )
            let options = (item.decision?.options ?? []).map {
                DecisionHistoryOption(id: $0.id, label: $0.label, consequence: $0.consequence)
            }
            let questions = item.questions.map { question in
                DecisionHistoryQuestion(
                    id: question.id,
                    question: question.question,
                    options: question.options.map {
                        DecisionHistoryQuestionOption(
                            label: $0.label,
                            description: $0.description ?? "",
                            value: $0.value
                        )
                    }
                )
            }
            return DecisionHistoryItem(
                id: item.id,
                environmentID: targetEnv,
                host: route.hostName,
                title: item.title,
                context: item.summary,
                status: .open,
                requiredProfile: "owner",
                humanRequired: item.kind == .handoff || item.kind == .secret,
                pendingQuestions: questions,
                options: options,
                recommendedOptionID: item.decision?.recommendedOptionID
            )
        }
        return DecisionHistoryPage(
            items: mapped,
            truncated: matchingItems.count > capped.count,
            unavailableHosts: []
        )
    }
}

extension DeferredLiveGoatCoreClient: DecisionHistoryRPCClientCalls {
    public func listDecisionHistory(
        environmentID: String,
        includeClosed: Bool,
        limit: Int
    ) async throws -> DecisionHistoryPage {
        let resolved = resolveForPenPairing()
        if let rpcCalls = resolved as? any DecisionHistoryRPCClientCalls {
            return try await rpcCalls.listDecisionHistory(
                environmentID: environmentID,
                includeClosed: includeClosed,
                limit: limit
            )
        }
        if let legacyCalls = resolved as? any DecisionHistoryClientCalls {
            return try await legacyCalls.decisionHistoryItems(
                environmentID: environmentID,
                includeClosed: includeClosed,
                limit: limit
            )
        }
        throw GoatCoreError.coreBindingNotAttached(operation: "loadDecisions(\(environmentID))")
    }
}

extension CutoverGatedGoatCoreClient: DecisionHistoryRPCClientCalls {
    public func listDecisionHistory(
        environmentID: String,
        includeClosed: Bool,
        limit: Int
    ) async throws -> DecisionHistoryPage {
        try await ensureCutoverAllowed(operation: "loading decisions")
        if let rpcCalls = underlying as? any DecisionHistoryRPCClientCalls {
            return try await rpcCalls.listDecisionHistory(
                environmentID: environmentID,
                includeClosed: includeClosed,
                limit: limit
            )
        }
        if let legacyCalls = underlying as? any DecisionHistoryClientCalls {
            return try await legacyCalls.decisionHistoryItems(
                environmentID: environmentID,
                includeClosed: includeClosed,
                limit: limit
            )
        }
        throw GoatCoreError.coreBindingNotAttached(operation: "loadDecisions(\(environmentID))")
    }
}

private extension String {
    var nonEmpty: String? { isEmpty ? nil : self }
}
