import Foundation

/// Build 17 S3-01: Real `decision.list` RPC seam with `includeClosed` support, kept strictly inside
/// `Sources/Features/Inbox` so there is zero overlap with `Sources/Features/Threads`.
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

    public func listDecisionHistory(
        environmentID: String,
        includeClosed: Bool,
        limit: Int
    ) async throws -> DecisionHistoryPage {
        let route = try resolveDecisionHistoryRoute(environmentID: environmentID)
        _ = try requireAttachedSocket(for: route.transportEnvironmentID)
        let clampedLimit = max(1, min(limit, DecisionHistoryRules.pageLimit))

        var params: [String: Any] = ["limit": clampedLimit]
        if !includeClosed {
            params["status"] = "open"
        }
        if let machine = route.remoteMachineWire {
            params["machine"] = machine
            if let nodeID = route.targetNodeID, !nodeID.isEmpty {
                params["host"] = nodeID
            }
        }

        do {
            let rawJSON = try await performCanonicalRPCWithStructuredError(
                environmentID: route.transportEnvironmentID,
                method: "decision.list",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                clientRequestID: UUID().uuidString
            )
            return Self.parseDecisionHistoryPage(
                rawJSON: rawJSON,
                environmentID: route.targetMachineID,
                defaultHostName: route.hostName,
                includeClosed: includeClosed,
                limit: clampedLimit
            )
        } catch {
            // Current GOAT 2 Host WS (`ClientFrame`) rejects `decision.list` with `bad_frame` /
            // `"not a valid client frame"` (RN `decisionMethod.ts:476-515` serves `decision.list`
            // from `subscribe_inbox` snapshots for both open-only and omitted-status queries).
            // Fall back cleanly to the host's live `subscribe_inbox` snapshot on unsupported-frame
            // errors; fail closed for all real RPC / permission / network / offline errors.
            guard Self.isUnsupportedDecisionListError(error) else {
                throw Self.unwrapDecisionHistoryError(error)
            }
            return try inboxSnapshotFallbackPage(
                route: route,
                limit: clampedLimit
            )
        }
    }

    private func inboxSnapshotFallbackPage(
        route: DecisionHistoryTargetRoute,
        limit: Int
    ) throws -> DecisionHistoryPage {
        let socketID = try requireAttachedSocket(for: route.transportEnvironmentID)
        try? bridge.subscribeTopic(
            socketID: socketID,
            environmentID: route.transportEnvironmentID,
            topic: "subscribe_inbox",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["acceptParts": true]),
            cursor: nil
        )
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

    static func parseDecisionHistoryPage(
        rawJSON: String?,
        environmentID: String,
        defaultHostName: String,
        includeClosed: Bool,
        limit: Int
    ) -> DecisionHistoryPage {
        let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) ?? [:]
        let container = (root["result"] as? [String: Any])
            ?? (root["decisionList"] as? [String: Any])
            ?? root
        let rawItems = (container["items"] as? [[String: Any]])
            ?? (container["decisions"] as? [[String: Any]])
            ?? []
        let rawUnavailable = (container["unavailableHosts"] as? [[String: Any]]) ?? []
        let unavailableHosts: [DecisionHistoryUnavailableHost] = rawUnavailable.compactMap { entry in
            guard let host = (entry["host"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty else {
                return nil
            }
            let message = (entry["message"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                ?? (entry["code"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                ?? "Host unavailable"
            return DecisionHistoryUnavailableHost(host: host, message: message)
        }

        var decoded: [DecisionHistoryItem] = []
        var seenCanonicalKeys = Set<String>()
        decoded.reserveCapacity(min(rawItems.count, limit))
        for obj in rawItems {
            guard let item = parseDecisionHistoryItem(
                obj,
                environmentID: environmentID,
                defaultHostName: defaultHostName,
                includeClosed: includeClosed
            ) else {
                continue
            }
            let fromObj = obj["from"] as? [String: Any]
            let machineObj = obj["machine"] as? [String: Any]
            // P1-2: dedup by remote owner (`from.host` / `machine.nodeId`) first so distinct peers
            // relayed by one hub never collide under `from.environmentId`.
            let ownerKey = (fromObj?["host"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                ?? (machineObj?["nodeId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                ?? item.environmentID?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                ?? environmentID
            let canonicalKey = "\(ownerKey)\u{1F}\(item.id)"
            guard seenCanonicalKeys.insert(canonicalKey).inserted else { continue }
            decoded.append(item)
        }

        let capped = Array(decoded.prefix(max(1, limit)))
        let serverTruncated = (container["truncated"] as? Bool) ?? false
        return DecisionHistoryPage(
            items: capped,
            truncated: serverTruncated || decoded.count > capped.count,
            unavailableHosts: unavailableHosts
        )
    }

    private static func parseDecisionHistoryItem(
        _ obj: [String: Any],
        environmentID: String,
        defaultHostName: String,
        includeClosed: Bool
    ) -> DecisionHistoryItem? {
        let rawKind = ((obj["kind"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        // RN `decisionMethod.ts:127`: `usage_limit` is never a decision inbox / history item.
        if rawKind == "usage_limit" { return nil }

        guard let itemID = (obj["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty else {
            return nil
        }
        let status = parseDecisionStatus(obj["status"] as? String)
        if !includeClosed && status != .open {
            return nil
        }

        let fromObj = obj["from"] as? [String: Any]
        let pendingObj = obj["pending"] as? [String: Any]
        let dockObj = obj["dock"] as? [String: Any]
        let machineObj = obj["machine"] as? [String: Any]

        let resolvedEnvID = (fromObj?["environmentId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            ?? (machineObj?["nodeId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            ?? environmentID
        let resolvedHost = (fromObj?["host"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            ?? (machineObj?["name"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            ?? (machineObj?["nodeId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            ?? defaultHostName

        if let rawThreadID = (fromObj?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            ?? (pendingObj?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            ?? (dockObj?["threadId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty {
            DecisionHistoryThreadLookup.register(
                environmentID: environmentID,
                itemID: itemID,
                threadID: rawThreadID,
                machineID: resolvedEnvID
            )
            if resolvedEnvID != environmentID {
                DecisionHistoryThreadLookup.register(
                    environmentID: resolvedEnvID,
                    itemID: itemID,
                    threadID: rawThreadID,
                    machineID: resolvedEnvID
                )
            }
        }

        let title = (obj["title"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            ?? (fromObj?["threadTitle"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            ?? itemID
        let context = (obj["context"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            ?? (obj["summary"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            ?? ""
        let requiredProfile = (obj["requiredProfile"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            ?? "owner"
        let humanRequired = (obj["humanRequired"] as? Bool) ?? false

        let rawQuestions = (pendingObj?["questions"] as? [[String: Any]]) ?? []
        let pendingQuestions: [DecisionHistoryQuestion] = rawQuestions.enumerated().compactMap { index, qObj in
            let qID = (qObj["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty ?? "q-\(index)"
            let qText = (qObj["question"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                ?? (qObj["prompt"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                ?? ""
            guard !qText.isEmpty else { return nil }
            let qOptions: [DecisionHistoryQuestionOption] = ((qObj["options"] as? [[String: Any]]) ?? []).compactMap { opt in
                let label = (opt["label"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                    ?? (opt["value"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                    ?? ""
                guard !label.isEmpty else { return nil }
                return DecisionHistoryQuestionOption(
                    label: label,
                    description: (opt["description"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "",
                    value: (opt["value"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
                )
            }
            return DecisionHistoryQuestion(id: qID, question: qText, options: qOptions)
        }

        let rawOptions = (obj["options"] as? [[String: Any]]) ?? []
        let options: [DecisionHistoryOption] = rawOptions.compactMap { opt in
            let optID = (opt["id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            let label = (opt["label"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty ?? optID ?? ""
            guard !label.isEmpty else { return nil }
            let consequence = (opt["consequence"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            return DecisionHistoryOption(id: optID ?? label, label: label, consequence: consequence)
        }

        let recommendedID = (obj["recommended"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            ?? (obj["recommendedOptionId"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
        let answer = (obj["answer"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
        let answeredBy = (obj["answeredBy"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
        let answeredByLabel = (obj["answeredByLabel"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
        let expiresAt = LiveGoatCoreClientFrames.parseRFC3339Ms(obj["expiresAt"] as? String)
            .map { Date(timeIntervalSince1970: Double($0) / 1000.0) }

        return DecisionHistoryItem(
            id: itemID,
            environmentID: resolvedEnvID,
            host: resolvedHost,
            title: title,
            context: context,
            status: status,
            requiredProfile: requiredProfile,
            humanRequired: humanRequired,
            pendingQuestions: pendingQuestions,
            options: options,
            recommendedOptionID: recommendedID,
            answer: answer,
            answeredBy: answeredBy,
            answeredByLabel: answeredByLabel,
            expiresAt: expiresAt
        )
    }

    private static func parseDecisionStatus(_ raw: String?) -> DecisionHistoryStatus {
        switch (raw ?? "open").trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "answered": return .answered
        case "expired": return .expired
        case "withdrawn": return .withdrawn
        default: return .open
        }
    }

    private static func isUnsupportedDecisionListError(_ error: any Error) -> Bool {
        if let structured = error as? LiveStructuredRPCError {
            let reason = structured.reason.lowercased()
            let msg = structured.message.lowercased()
            if reason == "bad_frame"
                || reason == "unsupported"
                || reason == "unknown_method"
                || reason == "method_not_found"
                || reason == "not_implemented" {
                return true
            }
            return msg.contains("not a valid client frame")
                || msg.contains("unknown variant")
                || msg.contains("unknown method")
                || msg.contains("method not found")
                || msg.contains("not supported")
        }
        let desc = error.localizedDescription.lowercased()
        return desc.contains("not a valid client frame")
            || desc.contains("unknown variant")
            || desc.contains("unknown method")
            || desc.contains("method not found")
    }

    private static func unwrapDecisionHistoryError(_ error: any Error) -> any Error {
        if let structured = error as? LiveStructuredRPCError {
            return GoatCoreError.rpcFailure(message: structured.message)
        }
        return error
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
