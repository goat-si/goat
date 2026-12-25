import Foundation
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Canonical Priority Inbox RPC helpers for remote `machine` forwarding, secret-request answers
/// (`answer_secret_request`), and human handoff takeover/resolution (`handoff_take_over` / `resolve_request`).
extension LiveGoatCoreClient {
    struct InboxRPCTarget {
        let environmentID: String
        let rawThreadID: String
        let requestID: String
        /// nil for a request that no list has.
        let kind: FfiInboxRequestKind?
        let meta: InboxResolutionMeta?
        let remoteMachineWire: [String: Any]?
    }

    /// Where an answer goes: to the request it names, on the computer that asks, or nowhere.
    func resolveInboxRPCTarget(decisionID: String) throws -> InboxRPCTarget {
        let fleet = frames.currentInboxFleet
        var asked = InboxAnswerRef(decisionID: decisionID)
        let isPlain = asked.decisionID != decisionID, id = asked.wanted.itemId ?? asked.wanted.requestId ?? decisionID
        var loaded = isPlain || asked.loadedRequestID != nil
            ? InboxClientMemory.of(frames).request(itemID: id, requestID: asked.loadedRequestID) : nil
        if isPlain {
            if let read = frames.threadRequestTarget(for: decisionID) {
                // The thread on screen shows this request.
                asked = InboxAnswerRef(
                    environmentID: read.environmentID, threadID: read.threadID, requestID: decisionID, loadedRequestID: decisionID
                )
            } else {
                asked.loadedRequestID = loaded?.requestID
            }
        }
        do {
            let target = try fleet.answerTarget(wanted: asked.wanted, loadedRequestId: asked.loadedRequestID)
            let row = try fleet.find(wanted: asked.wanted)
            if loaded?.requestID != target.requestId { loaded = nil }
            return InboxRPCTarget(
                environmentID: target.environmentId, rawThreadID: target.threadId, requestID: target.requestId, kind: row.facts.kind,
                meta: loaded ?? InboxClientMemory.of(frames).request(itemID: row.itemId, requestID: target.requestId) ?? frames.inboxMeta(of: row),
                remoteMachineWire: target.machine.map { ["nodeId": $0.nodeId, "name": $0.name] }
            )
        } catch FfiInboxAnswerRefusal.NotFound where isPlain {
            return try unlistedInboxTarget(requestID: decisionID, thread: nil)
        } catch FfiInboxAnswerRefusal.NotFound where asked.wanted.itemId == nil {
            // A notification can come before the list. It names the request, its thread and its computer.
            guard let request = asked.wanted.requestId else { throw InboxAnswerError(.NotFound) }
            return try unlistedInboxTarget(requestID: request, thread: asked.wanted)
        } catch let refusal as FfiInboxAnswerRefusal {
            throw InboxAnswerError(refusal)
        }
    }

    /// A request that no list has: its own thread, or a notification, says where it is.
    private func unlistedInboxTarget(requestID: String, thread: FfiInboxRequestRef?) throws -> InboxRPCTarget {
        guard !inboxIsOwnerOnlyRequest(requestId: requestID) else { throw InboxAnswerError(.OwnerOnly) }
        var environmentID: String, threadID: String, machine: [String: Any]?
        if let named = thread?.threadId, let place = thread?.environmentId {
            (environmentID, threadID) = (place, named)
            if let remote = Self.parseRemoteThreadPrefix(named) {
                threadID = remote.rawThreadID
                machine = ["nodeId": remote.nodeID, "name": remote.nodeID]
            }
        } else {
            (environmentID, threadID) = try resolveDecisionTarget(decisionID: requestID)
            // The id alone can lead to another thread than the one a notification names.
            if let named = thread?.threadId, (Self.parseRemoteThreadPrefix(named)?.rawThreadID ?? named) != threadID {
                throw InboxAnswerError(.NotFound)
            }
        }
        if machine == nil,
           let record = frames.threadList.lifecycleRecord(forScopedID: HostScopedThreadID.format(environmentID: environmentID, threadID: threadID)),
           let node = record.remoteMachineNodeID, !node.isEmpty {
            let name = record.remoteMachineName?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            machine = ["nodeId": node, "name": name.isEmpty ? node : name]
        }
        return InboxRPCTarget(
            environmentID: environmentID, rawThreadID: threadID, requestID: requestID, kind: nil, meta: nil, remoteMachineWire: machine
        )
    }

    /// [resolveInboxRPCTarget] for a notification too: it names a request that this phone may know only from a summary, so the
    /// thread is read first. The answer goes to that very request.
    func readyInboxRPCTarget(decisionID: String) async throws -> InboxRPCTarget {
        do {
            return try resolveInboxRPCTarget(decisionID: decisionID)
        } catch let error as InboxAnswerError where error.refusal == .NeedsLoading {
            let asked = InboxAnswerRef(decisionID: decisionID).wanted
            guard let row = try? frames.currentInboxFleet.find(wanted: asked), let request = asked.requestId ?? asked.itemId, request == row.requestId,
                  let item = frames.liveInboxItems(environmentID: row.environmentId).first(where: { $0.id == row.itemId }) else { throw error }
            let route = InboxViewModel.threadRoute(of: item)
            guard let read = try? await loadInboxRequest(
                for: item, threadID: route.threadID, machineID: route.machineID, keeping: nil, answered: []
            ), read.requestID == request else { throw error }
            return try resolveInboxRPCTarget(decisionID: InboxAnswerRef(item, requestID: request, loadedRequestID: request).decisionID)
        }
    }

    public func answerSecretRequest(decisionID: String, submission: InboxSecretSubmission) async throws {
        let target = try await readyInboxRPCTarget(decisionID: decisionID)
        let answerWire = try Self.encodeSecretRequestAnswer(
            submission: submission,
            expectedKind: target.meta?.secretRequestKind
        )
        var payload: [String: Any] = [
            "threadId": target.rawThreadID,
            "requestId": target.requestID,
            "answer": answerWire,
        ]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        try await sendInboxAnswer(environmentID: target.environmentID, method: "answer_secret_request", payload: payload)
    }

    public func openHandoff(decisionID: String) async throws -> InboxHandoffHuman {
        let target = try await readyInboxRPCTarget(decisionID: decisionID)
        var payload: [String: Any] = [
            "threadId": target.rawThreadID,
            "requestId": target.requestID,
        ]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        let rawJSON = try await sendInboxAnswer(environmentID: target.environmentID, method: "handoff_take_over", payload: payload)
        let fallbackLocation = frames
            .liveInboxItems(environmentID: target.environmentID)
            .first(where: { $0.id == target.meta?.itemID || $0.id == decisionID })?
            .handoff?.location
            ?? InboxHandoffHuman.defaultLocation
        return Self.parseHandoffHuman(rawJSON: rawJSON, fallbackLocation: fallbackLocation)
    }

    public func respondHandoff(decisionID: String, response: InboxHandoffResponse) async throws {
        let target = try await readyInboxRPCTarget(decisionID: decisionID)
        var payload: [String: Any] = [
            "threadId": target.rawThreadID,
            "requestId": target.requestID,
        ]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        switch response {
        case .review:
            try await sendInboxAnswer(environmentID: target.environmentID, method: "handoff_take_over", payload: payload)
        case .complete:
            // Canonical host (`crates/goat2-host-core/src/core/actor/resolve.rs:227-229`) and RN
            // (`packages/client-runtime/src/goat2/handoffMethods.ts:255-261`): completing a handoff
            // resolves the open request with `outcome: "accept"`.
            payload["outcome"] = ThreadApprovalDecision.accept.rawValue
            try await sendInboxAnswer(environmentID: target.environmentID, method: "resolve_request", payload: payload)
        case .decline, .cancel:
            // Canonical host (`crates/goat2-host-core/src/core/actor/resolve.rs:227-229`) accepts only
            // `accept` or `cancel` for `RequestKind::Handoff` (never `decline`).
            payload["outcome"] = ThreadApprovalDecision.cancel.rawValue
            try await sendInboxAnswer(environmentID: target.environmentID, method: "resolve_request", payload: payload)
        }
    }

    static func parseHandoffHuman(rawJSON: String?, fallbackLocation: String) -> InboxHandoffHuman {
        let root = LiveGoatCoreClientProjections.parseJSONObject(rawJSON) ?? [:]
        let takeOver = (root["handoffTakeOver"] as? [String: Any])
            ?? (root["handoff_take_over"] as? [String: Any])
            ?? (root["result"] as? [String: Any])
            ?? root
        let human = (takeOver["human"] as? [String: Any])
            ?? (root["human"] as? [String: Any])
            ?? takeOver
        let location = (human["location"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let resolvedLocation = (location?.isEmpty == false) ? location! : fallbackLocation
        return InboxHandoffHuman(
            location: resolvedLocation,
            fingerprint: human["fingerprint"] as? String,
            url: human["url"] as? String,
            userCode: (human["userCode"] as? String) ?? (human["user_code"] as? String),
            command: human["command"] as? String
        )
    }

    private static func encodeSecretRequestAnswer(
        submission: InboxSecretSubmission,
        expectedKind: InboxSecretRequestKind?
    ) throws -> [String: Any] {
        if submission.declined {
            return ["type": "decline"]
        }
        let kind: InboxSecretRequestKind
        if let expectedKind {
            kind = expectedKind
        } else if !submission.card.isEmpty {
            kind = .card
        } else if (submission.username?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false)
            || (submission.password?.isEmpty == false) {
            kind = .login
        } else {
            kind = .value
        }

        switch kind {
        case .login:
            let username = (submission.username ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            let password = submission.password ?? ""
            guard !username.isEmpty, !password.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                throw GoatCoreError.rpcFailure(message: "Enter both username and password before saving.")
            }
            var out: [String: Any] = [
                "type": "save_login",
                "username": username,
                "password": password,
            ]
            if let key = submission.authenticatorKey?.trimmingCharacters(in: .whitespacesAndNewlines), !key.isEmpty {
                out["authenticatorSetupKey"] = key
            }
            return out

        case .card:
            let card = submission.card
            guard InboxViewModel.cardIsValid(card) else {
                throw GoatCoreError.rpcFailure(message: "Enter valid card details before saving.")
            }
            let normalizedNumber = (card["number"] ?? "")
                .replacingOccurrences(of: " ", with: "")
                .replacingOccurrences(of: "-", with: "")
                .trimmingCharacters(in: .whitespacesAndNewlines)
            return [
                "type": "save_card",
                "number": normalizedNumber,
                "expiryMonth": (card["expiryMonth"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
                "expiryYear": (card["expiryYear"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
                "cvc": (card["cvc"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
                "name": (card["name"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
            ]

        case .value:
            let secret = (submission.value ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            guard !secret.isEmpty else {
                throw GoatCoreError.rpcFailure(message: "Enter a secret value before saving.")
            }
            return [
                "type": "save",
                "secret": secret,
            ]
        }
    }
}
