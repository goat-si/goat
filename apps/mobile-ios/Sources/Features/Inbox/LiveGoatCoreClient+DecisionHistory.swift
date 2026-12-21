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
    public func listDecisionHistory(
        environmentID: String,
        includeClosed: Bool,
        limit: Int
    ) async throws -> DecisionHistoryPage {
        let envID = try resolveEnvironmentID(explicit: environmentID.isEmpty ? nil : environmentID)
        _ = try requireAttachedSocket(for: envID)
        let clampedLimit = max(1, min(limit, DecisionHistoryRules.pageLimit))
        let hostName = lock.withLock { pairedMachines[envID]?.displayName }
            ?? frames.hostLabel(for: envID)
            ?? envID

        var params: [String: Any] = ["limit": clampedLimit]
        if !includeClosed {
            params["status"] = "open"
        }

        do {
            let rawJSON = try await performCanonicalRPCWithStructuredError(
                environmentID: envID,
                method: "decision.list",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
                clientRequestID: UUID().uuidString
            )
            return Self.parseDecisionHistoryPage(
                rawJSON: rawJSON,
                environmentID: envID,
                defaultHostName: hostName,
                includeClosed: includeClosed,
                limit: clampedLimit
            )
        } catch {
            // Narrow compatibility fallback ONLY for open-only requests on older GOAT 2 hosts
            // that explicitly reject `decision.list` as an unknown/unsupported method.
            // Closed-history requests and all real RPC/permission/network errors fail closed.
            guard !includeClosed, Self.isUnsupportedDecisionListError(error) else {
                throw Self.unwrapDecisionHistoryError(error)
            }
            return try openOnlyInboxFallbackPage(
                environmentID: envID,
                defaultHostName: hostName,
                limit: clampedLimit
            )
        }
    }

    private func openOnlyInboxFallbackPage(
        environmentID: String,
        defaultHostName: String,
        limit: Int
    ) throws -> DecisionHistoryPage {
        let socketID = try requireAttachedSocket(for: environmentID)
        try? bridge.subscribeTopic(
            socketID: socketID,
            environmentID: environmentID,
            topic: "subscribe_inbox",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(["acceptParts": true]),
            cursor: nil
        )
        let inboxItems = frames.liveInboxItems(environmentID: environmentID)
        let capped = Array(inboxItems.prefix(limit))
        let mapped: [DecisionHistoryItem] = capped.map { item in
            let targetEnv = item.machineID.isEmpty ? environmentID : item.machineID
            DecisionHistoryThreadLookup.register(
                environmentID: environmentID,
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
                host: defaultHostName,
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
            truncated: inboxItems.count > capped.count,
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
            if reason == "unsupported" || reason == "unknown_method" || reason == "method_not_found" {
                return true
            }
            return msg.contains("unknown variant")
                || msg.contains("unknown method")
                || msg.contains("method not found")
                || msg.contains("not supported")
        }
        let desc = error.localizedDescription.lowercased()
        return desc.contains("unknown variant")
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
