import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Path 5 on `LiveGoatCoreClient`:
/// Priority Inbox approvals & questions (`resolve_request` `outcome` + offline approval outbox + RFC3339 snooze).
extension LiveGoatCoreClient {
    private func resolveOfflineApprovalOutboxTarget(
        for target: InboxRPCTarget
    ) -> (environmentID: String, machineWire: [String: Any]?) {
        let scoped = HostScopedThreadID.format(environmentID: target.environmentID, threadID: target.rawThreadID)
        if let rec = frames.threadList.lifecycleRecord(forScopedID: scoped),
           let remoteNode = rec.remoteMachineNodeID,
           !remoteNode.isEmpty {
            let name = (rec.remoteMachineName?.trimmingCharacters(in: .whitespacesAndNewlines))
                .flatMap { $0.isEmpty ? nil : $0 } ?? remoteNode
            return (
                environmentID: rec.transportEnvironmentID,
                machineWire: target.remoteMachineWire ?? ["nodeId": remoteNode, "name": name]
            )
        }
        let isDirectlyPaired = lock.withLock { pairedMachines[target.environmentID] != nil }
        if !isDirectlyPaired, let peer = frames.catalog.fleetPeer(nodeID: target.environmentID) {
            let name = peer.label.trimmingCharacters(in: .whitespacesAndNewlines)
            return (
                environmentID: peer.transportEnvironmentID,
                machineWire: target.remoteMachineWire ?? ["nodeId": peer.nodeID, "name": name.isEmpty ? peer.nodeID : name]
            )
        }
        return (environmentID: target.environmentID, machineWire: target.remoteMachineWire)
    }

    /// False when the computer is away and the outbox has to wait for it. A refusal is an answer, so it is thrown.
    private func hasInboxRoute(environmentID: String, paramsJSON: String) throws -> Bool {
        do {
            _ = try resolveCanonicalRPCRoute(environmentID: environmentID, method: "resolve_request", paramsJSON: paramsJSON)
            return true
        } catch let refusal as LiveStructuredRPCError {
            throw GoatCoreError.rpcFailure(message: refusal.message)
        } catch {
            return false
        }
    }

    public func resolveDecision(decisionID: String, action: InboxDecisionAction) async throws {
        try await resolveDecision(decisionID: decisionID, action: action, queuesOffline: true)
    }

    /// Without `queuesOffline` an answer that cannot go out now is not sent later either.
    func resolveDecision(decisionID: String, action: InboxDecisionAction, queuesOffline: Bool) async throws {
        let target = try await readyInboxRPCTarget(decisionID: decisionID)
        var outcome = action.providerDecision.rawValue
        if let kind = target.kind {
            // The host takes no other outcome for this kind.
            guard let taken = inboxActionCommand(kind: kind, action: action.coreAction)?.outcome else { throw InboxAnswerError(.Unsupported) }
            outcome = taken
        } else if action == .approveAlways {
            throw InboxAnswerError(.Unsupported)
        }
        var payload: [String: Any] = [
            "threadId": target.rawThreadID,
            "requestId": target.requestID,
            "outcome": outcome,
        ]
        if let machine = target.remoteMachineWire { payload["machine"] = machine }
        let command = payload
        let clientRequestID = inboxAnswerKey(environmentID: target.environmentID, method: "resolve_request", payload: command)
        let paramsJSON = LiveGoatCoreClientProjections.encodeJSON(payload)
        if try !hasInboxRoute(environmentID: target.environmentID, paramsJSON: paramsJSON) {
            guard queuesOffline else { throw GoatCoreError.environmentOffline(environmentID: target.environmentID) }
            let offlineTarget = resolveOfflineApprovalOutboxTarget(for: target)
            if payload["machine"] == nil, let machine = offlineTarget.machineWire {
                payload["machine"] = machine
            }
            // The outbox delivers it from here. It takes a key once, so a later answer needs its own.
            defer { settleInboxAnswer(environmentID: target.environmentID, method: "resolve_request", payload: command) }
            let outboxPayloadJSON = LiveGoatCoreClientProjections.encodeJSON(payload)
            _ = try bridge.enqueueOutbox(
                entryID: InboxOutboxEntryID.approval(target.requestID, key: clientRequestID),
                clientRequestID: clientRequestID,
                environmentID: offlineTarget.environmentID,
                scopeID: target.rawThreadID,
                kind: .offlineApproval,
                payloadJSON: outboxPayloadJSON,
                attachmentPaths: []
            )
            return
        }
        try await sendInboxAnswer(environmentID: target.environmentID, method: "resolve_request", payload: payload)
    }

    public func answerDecision(decisionID: String, answer: String) async throws {
        let trimmed = answer.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Enter an answer before submitting."))
        }
        let target = try await readyInboxRPCTarget(decisionID: decisionID)
        let meta = target.meta
        let matchedOption = meta?.options.first(where: {
            $0.id.caseInsensitiveCompare(trimmed) == .orderedSame
                || $0.label.caseInsensitiveCompare(trimmed) == .orderedSame
        })?.id
        var payload: [String: Any] = [
            "threadId": target.rawThreadID,
            "requestId": target.requestID,
        ]
        if let machine = target.remoteMachineWire { payload["machine"] = machine }
        if meta?.requestKind == "resend" {
            let lower = (matchedOption ?? trimmed).lowercased()
            switch lower {
            case "resend": payload["outcome"] = "resend"
            case "dropped", "drop": payload["outcome"] = "dropped"
            default:
                throw GoatCoreError.rpcFailure(message: "Resend answer requires 'resend' or 'dropped'.")
            }
        } else if meta?.source == "decision", let matchedOption {
            payload["text"] = trimmed
            payload["outcome"] = "decided"
            payload["optionId"] = matchedOption
        } else {
            payload["text"] = trimmed
            payload["outcome"] = "answered"
            if let qID = meta?.firstQuestionID, !qID.isEmpty {
                payload["answers"] = [qID: trimmed]
            }
        }
        try await sendInboxAnswer(environmentID: target.environmentID, method: "resolve_request", payload: payload)
    }

    public func answerDecision(decisionID: String, answers: [String: ThreadUserInputAnswer]) async throws {
        guard !answers.isEmpty else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Enter an answer before submitting."))
        }
        let target = try await readyInboxRPCTarget(decisionID: decisionID)
        var payload: [String: Any] = [
            "threadId": target.rawThreadID,
            "requestId": target.requestID,
        ]
        if let machine = target.remoteMachineWire { payload["machine"] = machine }
        try Self.populateAnswerRequestPayload(&payload, answers: answers, metaOptions: target.meta?.options)
        try await sendInboxAnswer(environmentID: target.environmentID, method: "resolve_request", payload: payload)
    }

    static func populateAnswerRequestPayload(
        _ payload: inout [String: Any],
        answers: [String: ThreadUserInputAnswer],
        metaOptions: [(id: String, label: String)]?
    ) throws {
        if answers.count == 1, let (questionID, value) = answers.first, questionID == "goat2:resend" {
            let single = singleAnswerValue(value).lowercased()
            let outcome: String
            switch single {
            case "resend": outcome = "resend"
            case "dropped", "drop": outcome = "dropped"
            default:
                throw GoatCoreError.rpcFailure(message: "Resend answer requires 'resend' or 'dropped'.")
            }
            payload["outcome"] = outcome
        } else if answers.count == 1, let (questionID, value) = answers.first, questionID == "goat2:decision:text" {
            let text = singleAnswerValue(value)
            guard !text.isEmpty else {
                throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Decision answer cannot be empty."))
            }
            payload["outcome"] = "answered"
            payload["text"] = text
        } else if answers.count == 1, let (questionID, value) = answers.first, questionID == "goat2:decision" {
            let raw = singleAnswerValue(value)
            guard !raw.isEmpty else {
                throw GoatCoreError.rpcFailure(message: "Decision answer requires a non-empty optionId.")
            }
            if let metaOptions, !metaOptions.isEmpty {
                if let matched = metaOptions.first(where: {
                    $0.id == raw || $0.id.caseInsensitiveCompare(raw) == .orderedSame
                        || $0.label.caseInsensitiveCompare(raw) == .orderedSame
                }) {
                    payload["outcome"] = "decided"
                    payload["optionId"] = matched.id
                } else {
                    payload["outcome"] = "answered"
                    payload["text"] = raw
                }
            } else {
                payload["outcome"] = "decided"
                payload["optionId"] = raw
            }
        } else {
            var wireAnswers: [String: Any] = [:]
            for (questionID, answer) in answers {
                switch answer {
                case .text(let value):
                    wireAnswers[questionID] = value
                case .choices(let values):
                    wireAnswers[questionID] = values
                }
            }
            payload["outcome"] = "answered"
            payload["answers"] = wireAnswers
        }
    }

    public func dismissDecisionQuestion(decisionID: String) async throws {
        let target = try await readyInboxRPCTarget(decisionID: decisionID)
        var payload: [String: Any] = [
            "threadId": target.rawThreadID,
            "requestId": target.requestID,
            "outcome": ThreadApprovalDecision.cancel.rawValue,
        ]
        if let machine = target.remoteMachineWire { payload["machine"] = machine }
        let command = payload
        let clientRequestID = inboxAnswerKey(environmentID: target.environmentID, method: "resolve_request", payload: command)
        let paramsJSON = LiveGoatCoreClientProjections.encodeJSON(payload)
        if try !hasInboxRoute(environmentID: target.environmentID, paramsJSON: paramsJSON) {
            let offlineTarget = resolveOfflineApprovalOutboxTarget(for: target)
            if payload["machine"] == nil, let machine = offlineTarget.machineWire {
                payload["machine"] = machine
            }
            // The outbox delivers it from here. It takes a key once, so a later answer needs its own.
            defer { settleInboxAnswer(environmentID: target.environmentID, method: "resolve_request", payload: command) }
            let outboxPayloadJSON = LiveGoatCoreClientProjections.encodeJSON(payload)
            _ = try bridge.enqueueOutbox(
                entryID: InboxOutboxEntryID.dismissal(target.requestID, key: clientRequestID),
                clientRequestID: clientRequestID,
                environmentID: offlineTarget.environmentID,
                scopeID: target.rawThreadID,
                kind: .offlineApproval,
                payloadJSON: outboxPayloadJSON,
                attachmentPaths: []
            )
            return
        }
        try await sendInboxAnswer(environmentID: target.environmentID, method: "resolve_request", payload: payload)
    }

    private static func singleAnswerValue(_ answer: ThreadUserInputAnswer) -> String {
        switch answer {
        case .text(let value):
            return value.trimmingCharacters(in: .whitespacesAndNewlines)
        case .choices(let values):
            return values.count == 1 ? values[0].trimmingCharacters(in: .whitespacesAndNewlines) : ""
        }
    }

    public func snoozeInboxItem(itemID: String, durationLabel: String) async throws {
        let (envID, rawThreadID) = try resolveDecisionTarget(decisionID: itemID)
        let scoped = HostScopedThreadID.format(environmentID: envID, threadID: rawThreadID)
        let target = try resolveThreadListTarget(for: scoped, remoteCapability: \.remoteThreadCommands)
        var params: [String: Any] = [
            "threadId": target.rawThreadID,
            "snoozedUntil": LiveGoatCoreClientProjections.snoozedUntilRFC3339(durationLabel: durationLabel),
        ]
        if let machine = target.remoteMachineWire { params["machine"] = machine }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "snooze_thread",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(params),
            clientRequestID: UUID().uuidString
        )
    }

    public func unsnoozeInboxItem(itemID: String) async throws {
        let (envID, rawThreadID) = try resolveDecisionTarget(decisionID: itemID)
        let scoped = HostScopedThreadID.format(environmentID: envID, threadID: rawThreadID)
        try await unsnoozeThread(threadID: scoped)
    }

    public func markInboxItemRead(itemID: String) async throws {
        let (envID, rawThreadID) = try resolveDecisionTarget(decisionID: itemID)
        let scoped = HostScopedThreadID.format(environmentID: envID, threadID: rawThreadID)
        try await markThreadRead(threadID: scoped, visitedAt: nil)
    }

    public func markAllInboxRead() async throws {
        var targetScopedIDs: [String] = []
        var seen = Set<String>()
        let cachedItems = (try? bridge.listActivityItems(environmentID: nil)) ?? []
        for item in cachedItems where item.unread {
            let scoped = HostScopedThreadID.format(environmentID: item.environmentID, threadID: item.threadID)
            if seen.insert(scoped).inserted { targetScopedIDs.append(scoped) }
        }
        let now = Date()
        for summary in frames.liveThreads() {
            let rec = frames.threadList.lifecycleRecord(forScopedID: summary.id)
            // Skip threads with open asks (matches RN `selectPriorityClear`, threadListPriority.ts:256-287).
            if (rec?.openAsks ?? 0) > 0 { continue }
            let life = frames.threadList.buildThreadListLifecycle(
                forScopedID: summary.id,
                hasLocalOutboxSend: false,
                isConnected: true,
                now: now
            )
            if (summary.unreadCount > 0 || life.isWoke), seen.insert(summary.id).inserted {
                targetScopedIDs.append(summary.id)
            }
        }
        try await markAllThreadsRead(threadIDs: targetScopedIDs, visitedAt: nil)
    }
}
