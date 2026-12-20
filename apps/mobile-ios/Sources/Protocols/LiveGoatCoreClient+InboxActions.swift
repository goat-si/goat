import Foundation

/// Canonical Priority Inbox RPC helpers for remote `machine` forwarding, secret-request answers
/// (`answer_secret_request`), and human handoff takeover/resolution (`handoff_take_over` / `resolve_request`).
extension LiveGoatCoreClient {
    struct InboxRPCTarget {
        let environmentID: String
        let rawThreadID: String
        let requestID: String
        let meta: InboxResolutionMeta?
        let remoteMachineWire: [String: Any]?
    }

    func resolveInboxRPCTarget(decisionID: String) throws -> InboxRPCTarget {
        let meta = frames.inboxResolutionMeta(for: decisionID)
        let (envID, rawThreadID) = try resolveDecisionTarget(decisionID: decisionID)
        let requestID = meta?.requestID ?? decisionID
        var remoteMachineWire = meta?.remoteMachineWire
        if remoteMachineWire == nil {
            let scoped = HostScopedThreadID.format(environmentID: envID, threadID: rawThreadID)
            if let rec = frames.threadList.lifecycleRecord(forScopedID: scoped),
               let remoteNode = rec.remoteMachineNodeID,
               !remoteNode.isEmpty {
                let remoteName = (rec.remoteMachineName?.trimmingCharacters(in: .whitespacesAndNewlines))
                    .flatMap { $0.isEmpty ? nil : $0 } ?? remoteNode
                remoteMachineWire = ["nodeId": remoteNode, "name": remoteName]
            }
        }
        return InboxRPCTarget(
            environmentID: envID,
            rawThreadID: rawThreadID,
            requestID: requestID,
            meta: meta,
            remoteMachineWire: remoteMachineWire
        )
    }

    public func answerSecretRequest(decisionID: String, submission: InboxSecretSubmission) async throws {
        let target = try resolveInboxRPCTarget(decisionID: decisionID)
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
        _ = try await performCanonicalRPC(
            environmentID: target.environmentID,
            method: "answer_secret_request",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
    }

    public func respondHandoff(decisionID: String, response: InboxHandoffResponse) async throws {
        let target = try resolveInboxRPCTarget(decisionID: decisionID)
        var payload: [String: Any] = [
            "threadId": target.rawThreadID,
            "requestId": target.requestID,
        ]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        switch response {
        case .review:
            _ = try await performCanonicalRPC(
                environmentID: target.environmentID,
                method: "handoff_take_over",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
                clientRequestID: UUID().uuidString
            )
        case .decline:
            payload["outcome"] = ThreadApprovalDecision.decline.rawValue
            _ = try await performCanonicalRPC(
                environmentID: target.environmentID,
                method: "resolve_request",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
                clientRequestID: UUID().uuidString
            )
        case .cancel:
            payload["outcome"] = ThreadApprovalDecision.cancel.rawValue
            _ = try await performCanonicalRPC(
                environmentID: target.environmentID,
                method: "resolve_request",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
                clientRequestID: UUID().uuidString
            )
        }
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
