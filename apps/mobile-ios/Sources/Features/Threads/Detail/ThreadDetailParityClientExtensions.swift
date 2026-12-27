import Foundation

/// Canonical thread-scoped host RPC seam for in-thread secret requests (`answer_secret_request`),
/// human handoff actions (`handoff_take_over` / `resolve_request { outcome: "accept" | "cancel" }`),
/// and usage-limit recovery dismissal (`resolve_request { outcome: "cancel" }`).
/// Resolves routing directly from `threadID` (including `goat2-remote:` fleet targets with `machine`
/// forwarding) without requiring the request to have been pre-cached by Priority Inbox (P0-2).
public protocol ThreadDetailParityActionsClient: Sendable {
    func answerThreadSecretRequest(
        threadID: String,
        requestID: String,
        submission: InboxSecretSubmission,
        expectedKind: InboxSecretRequestKind
    ) async throws
    func respondThreadHumanHandoff(
        threadID: String,
        requestID: String,
        response: InboxHandoffResponse
    ) async throws
    func completeHumanHandoff(threadID: String, requestID: String) async throws
    func dismissUsageLimitRecovery(threadID: String, requestID: String) async throws
}

/// Thread-scoped host RPC seam for resolving in-thread requests (`resend`, `approval`, `signin`,
/// `question`, `decision`) and updating composer configuration with explicit `machineID` & remote
/// `machine` routing (without depending on Priority Inbox cache or primary-host fallback).
public protocol ThreadDetailResendActionsClient: Sendable {
    func resolveThreadResendRequest(
        threadID: String,
        machineID: String?,
        requestID: String,
        outcome: ThreadResendOutcome
    ) async throws
    func resolveThreadApprovalRequest(
        threadID: String,
        machineID: String?,
        requestID: String,
        action: InboxDecisionAction
    ) async throws
    func answerThreadQuestionRequest(
        threadID: String,
        machineID: String?,
        requestID: String,
        answers: [String: ThreadUserInputAnswer]
    ) async throws
    func dismissThreadQuestionRequest(
        threadID: String,
        machineID: String?,
        requestID: String
    ) async throws
    func updateThreadComposerConfiguration(
        threadID: String,
        machineID: String?,
        configuration: ComposerConfiguration
    ) async throws -> ComposerConfiguration
}

/// Answers an approval with a decline that carries the person's words (RN `sendApprovalFeedback`,
/// `packages/client-runtime/src/state/threadRequests.ts:64-73`; wire `resolve_request { outcome: "decline", text }`).
public protocol ThreadApprovalFeedbackClient: Sendable {
    func declineThreadApprovalRequest(threadID: String, machineID: String?, requestID: String, feedback: String) async throws
}

/// Takes a handoff over and returns what the host sent for the person to finish it (RN `HandoffOpenResult.human`).
public protocol ThreadHandoffHumanClient: Sendable {
    func openThreadHumanHandoff(threadID: String, requestID: String, fallbackLocation: String) async throws -> InboxHandoffHuman
}

public extension ThreadDetailResendActionsClient {
    func resolveThreadResendRequest(
        threadID: String,
        requestID: String,
        outcome: ThreadResendOutcome
    ) async throws {
        try await resolveThreadResendRequest(
            threadID: threadID,
            machineID: nil,
            requestID: requestID,
            outcome: outcome
        )
    }
}

extension LiveGoatCoreClient: ThreadDetailParityActionsClient, ThreadDetailResendActionsClient {
    public func answerThreadSecretRequest(
        threadID: String,
        requestID: String,
        submission: InboxSecretSubmission,
        expectedKind: InboxSecretRequestKind
    ) async throws {
        let trimmedRequestID = requestID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedRequestID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Request ID cannot be empty.")
        }
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        let answerWire = try Self.encodeThreadSecretRequestAnswer(
            submission: submission,
            expectedKind: expectedKind
        )
        var payload: [String: Any] = [
            "threadId": target.wireThreadID,
            "requestId": trimmedRequestID,
            "answer": answerWire,
        ]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "answer_secret_request",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
    }

    public func respondThreadHumanHandoff(
        threadID: String,
        requestID: String,
        response: InboxHandoffResponse
    ) async throws {
        let trimmedRequestID = requestID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedRequestID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Request ID cannot be empty.")
        }
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        var payload: [String: Any] = [
            "threadId": target.wireThreadID,
            "requestId": trimmedRequestID,
        ]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        switch response {
        case .review:
            _ = try await performCanonicalRPC(
                environmentID: target.transportEnvironmentID,
                method: "handoff_take_over",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
                clientRequestID: UUID().uuidString
            )
        case .complete:
            payload["outcome"] = ThreadApprovalDecision.accept.rawValue
            _ = try await performCanonicalRPC(
                environmentID: target.transportEnvironmentID,
                method: "resolve_request",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
                clientRequestID: UUID().uuidString
            )
        case .decline, .cancel:
            payload["outcome"] = ThreadApprovalDecision.cancel.rawValue
            _ = try await performCanonicalRPC(
                environmentID: target.transportEnvironmentID,
                method: "resolve_request",
                paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
                clientRequestID: UUID().uuidString
            )
        }
    }

    public func completeHumanHandoff(threadID: String, requestID: String) async throws {
        try await sendThreadResolveRequest(threadID: threadID, requestID: requestID, outcome: "accept")
    }

    public func dismissUsageLimitRecovery(threadID: String, requestID: String) async throws {
        try await sendThreadResolveRequest(threadID: threadID, requestID: requestID, outcome: "cancel")
    }

    public func resolveThreadResendRequest(
        threadID: String,
        machineID: String?,
        requestID: String,
        outcome: ThreadResendOutcome
    ) async throws {
        try await sendThreadResolveRequest(
            threadID: threadID,
            machineID: machineID,
            requestID: requestID,
            outcome: outcome.rawValue
        )
    }

    public func resolveThreadApprovalRequest(
        threadID: String,
        machineID: String?,
        requestID: String,
        action: InboxDecisionAction
    ) async throws {
        try await sendThreadResolveRequest(
            threadID: threadID,
            machineID: machineID,
            requestID: requestID,
            outcome: action.providerDecision.rawValue
        )
    }

    public func answerThreadQuestionRequest(
        threadID: String,
        machineID: String?,
        requestID: String,
        answers: [String: ThreadUserInputAnswer]
    ) async throws {
        let trimmedRequestID = requestID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedRequestID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Request ID cannot be empty.")
        }
        guard !answers.isEmpty else {
            throw GoatCoreError.rpcFailure(message: GoatL10n.sourceText("Enter an answer before submitting."))
        }
        let target = try resolveReadPageTarget(threadID: threadID, machineID: machineID)
        var payload: [String: Any] = [
            "threadId": target.wireThreadID,
            "requestId": trimmedRequestID,
        ]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        try Self.populateAnswerRequestPayload(&payload, answers: answers, metaOptions: nil)
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "resolve_request",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
    }

    public func dismissThreadQuestionRequest(
        threadID: String,
        machineID: String?,
        requestID: String
    ) async throws {
        try await sendThreadResolveRequest(
            threadID: threadID,
            machineID: machineID,
            requestID: requestID,
            outcome: ThreadApprovalDecision.cancel.rawValue
        )
    }

    public func updateThreadComposerConfiguration(
        threadID: String,
        machineID: String?,
        configuration: ComposerConfiguration
    ) async throws -> ComposerConfiguration {
        try await updateComposerConfiguration(
            threadID: threadID,
            machineID: machineID,
            configuration: configuration
        )
    }

    private func sendThreadResolveRequest(
        threadID: String,
        machineID: String? = nil,
        requestID: String,
        outcome: String,
        text: String? = nil
    ) async throws {
        let trimmedRequestID = requestID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedRequestID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Request ID cannot be empty.")
        }
        let target = try resolveReadPageTarget(threadID: threadID, machineID: machineID)
        var payload: [String: Any] = [
            "threadId": target.wireThreadID,
            "requestId": trimmedRequestID,
            "outcome": outcome,
        ]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        if let text {
            payload["text"] = text
        }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "resolve_request",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
    }

    static func encodeThreadSecretRequestAnswer(
        submission: InboxSecretSubmission,
        expectedKind: InboxSecretRequestKind
    ) throws -> [String: Any] {
        if submission.declined {
            return ["type": "decline"]
        }
        switch expectedKind {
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
            guard InboxViewModel.cardIsValid(submission.card) else {
                throw GoatCoreError.rpcFailure(message: "Enter valid card details before saving.")
            }
            let normalizedNumber = (submission.card["number"] ?? "")
                .replacingOccurrences(of: " ", with: "")
                .replacingOccurrences(of: "-", with: "")
                .trimmingCharacters(in: .whitespacesAndNewlines)
            return [
                "type": "save_card",
                "number": normalizedNumber,
                "expiryMonth": (submission.card["expiryMonth"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
                "expiryYear": (submission.card["expiryYear"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
                "cvc": (submission.card["cvc"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
                "name": (submission.card["name"] ?? "").trimmingCharacters(in: .whitespacesAndNewlines),
            ]
        case .value:
            let value = submission.value ?? ""
            guard !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                throw GoatCoreError.rpcFailure(message: "Enter a secret value before saving.")
            }
            return ["type": "save", "secret": value]
        }
    }
}

extension LiveGoatCoreClient: ThreadApprovalFeedbackClient, ThreadHandoffHumanClient {
    public func declineThreadApprovalRequest(threadID: String, machineID: String?, requestID: String, feedback: String) async throws {
        try await sendThreadResolveRequest(
            threadID: threadID, machineID: machineID, requestID: requestID,
            outcome: ThreadApprovalDecision.decline.rawValue, text: feedback
        )
    }

    public func openThreadHumanHandoff(threadID: String, requestID: String, fallbackLocation: String) async throws -> InboxHandoffHuman {
        let trimmedRequestID = requestID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedRequestID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Request ID cannot be empty.")
        }
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        var payload: [String: Any] = ["threadId": target.wireThreadID, "requestId": trimmedRequestID]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        let response = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "handoff_take_over",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
        return Self.parseHandoffHuman(rawJSON: response, fallbackLocation: fallbackLocation)
    }
}

extension CutoverGatedGoatCoreClient: ThreadApprovalFeedbackClient, ThreadHandoffHumanClient {
    public func declineThreadApprovalRequest(threadID: String, machineID: String?, requestID: String, feedback: String) async throws {
        try await ensureCutoverAllowed(operation: "declining an approval with feedback")
        guard let target = underlying as? any ThreadApprovalFeedbackClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "declineThreadApprovalRequest")
        }
        try await target.declineThreadApprovalRequest(threadID: threadID, machineID: machineID, requestID: requestID, feedback: feedback)
    }

    public func openThreadHumanHandoff(threadID: String, requestID: String, fallbackLocation: String) async throws -> InboxHandoffHuman {
        try await ensureCutoverAllowed(operation: "taking over a handoff")
        guard let target = underlying as? any ThreadHandoffHumanClient else {
            return try await underlying.openHandoff(decisionID: requestID)
        }
        return try await target.openThreadHumanHandoff(threadID: threadID, requestID: requestID, fallbackLocation: fallbackLocation)
    }
}

extension DeferredLiveGoatCoreClient: ThreadApprovalFeedbackClient, ThreadHandoffHumanClient {
    public func declineThreadApprovalRequest(threadID: String, machineID: String?, requestID: String, feedback: String) async throws {
        guard let target = resolveForPenPairing() as? any ThreadApprovalFeedbackClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "declineThreadApprovalRequest")
        }
        try await target.declineThreadApprovalRequest(threadID: threadID, machineID: machineID, requestID: requestID, feedback: feedback)
    }

    public func openThreadHumanHandoff(threadID: String, requestID: String, fallbackLocation: String) async throws -> InboxHandoffHuman {
        let resolved = resolveForPenPairing()
        guard let target = resolved as? any ThreadHandoffHumanClient else {
            return try await resolved.openHandoff(decisionID: requestID)
        }
        return try await target.openThreadHumanHandoff(threadID: threadID, requestID: requestID, fallbackLocation: fallbackLocation)
    }
}

extension CutoverGatedGoatCoreClient: ThreadDetailParityActionsClient, ThreadDetailResendActionsClient {
    public func answerThreadSecretRequest(
        threadID: String,
        requestID: String,
        submission: InboxSecretSubmission,
        expectedKind: InboxSecretRequestKind
    ) async throws {
        try await ensureCutoverAllowed(operation: "answering secret request")
        guard let target = underlying as? any ThreadDetailParityActionsClient else {
            try await underlying.answerSecretRequest(decisionID: requestID, submission: submission)
            return
        }
        try await target.answerThreadSecretRequest(
            threadID: threadID,
            requestID: requestID,
            submission: submission,
            expectedKind: expectedKind
        )
    }

    public func respondThreadHumanHandoff(
        threadID: String,
        requestID: String,
        response: InboxHandoffResponse
    ) async throws {
        try await ensureCutoverAllowed(operation: "responding to handoff")
        guard let target = underlying as? any ThreadDetailParityActionsClient else {
            try await underlying.respondHandoff(decisionID: requestID, response: response)
            return
        }
        try await target.respondThreadHumanHandoff(threadID: threadID, requestID: requestID, response: response)
    }

    public func completeHumanHandoff(threadID: String, requestID: String) async throws {
        try await ensureCutoverAllowed(operation: "completing human handoff")
        guard let target = underlying as? any ThreadDetailParityActionsClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "completeHumanHandoff")
        }
        try await target.completeHumanHandoff(threadID: threadID, requestID: requestID)
    }

    public func dismissUsageLimitRecovery(threadID: String, requestID: String) async throws {
        try await ensureCutoverAllowed(operation: "dismissing usage limit recovery")
        guard let target = underlying as? any ThreadDetailParityActionsClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "dismissUsageLimitRecovery")
        }
        try await target.dismissUsageLimitRecovery(threadID: threadID, requestID: requestID)
    }

    public func resolveThreadResendRequest(
        threadID: String,
        machineID: String?,
        requestID: String,
        outcome: ThreadResendOutcome
    ) async throws {
        try await ensureCutoverAllowed(operation: "resolving unconfirmed message")
        guard let target = underlying as? any ThreadDetailResendActionsClient else {
            try await underlying.answerDecision(
                decisionID: requestID,
                answers: ["goat2:resend": .text(outcome.rawValue)]
            )
            return
        }
        try await target.resolveThreadResendRequest(
            threadID: threadID, machineID: machineID, requestID: requestID, outcome: outcome
        )
    }

    public func resolveThreadApprovalRequest(
        threadID: String,
        machineID: String?,
        requestID: String,
        action: InboxDecisionAction
    ) async throws {
        try await ensureCutoverAllowed(operation: "resolving thread approval")
        guard let target = underlying as? any ThreadDetailResendActionsClient else {
            try await underlying.resolveDecision(decisionID: requestID, action: action)
            return
        }
        try await target.resolveThreadApprovalRequest(
            threadID: threadID, machineID: machineID, requestID: requestID, action: action
        )
    }

    public func answerThreadQuestionRequest(
        threadID: String,
        machineID: String?,
        requestID: String,
        answers: [String: ThreadUserInputAnswer]
    ) async throws {
        try await ensureCutoverAllowed(operation: "answering thread question")
        guard let target = underlying as? any ThreadDetailResendActionsClient else {
            try await underlying.answerDecision(decisionID: requestID, answers: answers)
            return
        }
        try await target.answerThreadQuestionRequest(
            threadID: threadID, machineID: machineID, requestID: requestID, answers: answers
        )
    }

    public func dismissThreadQuestionRequest(
        threadID: String,
        machineID: String?,
        requestID: String
    ) async throws {
        try await ensureCutoverAllowed(operation: "dismissing thread question")
        guard let target = underlying as? any ThreadDetailResendActionsClient else {
            try await underlying.dismissDecisionQuestion(decisionID: requestID)
            return
        }
        try await target.dismissThreadQuestionRequest(
            threadID: threadID, machineID: machineID, requestID: requestID
        )
    }

    public func updateThreadComposerConfiguration(
        threadID: String,
        machineID: String?,
        configuration: ComposerConfiguration
    ) async throws -> ComposerConfiguration {
        try await ensureCutoverAllowed(operation: "updating composer configuration")
        guard let target = underlying as? any ThreadDetailResendActionsClient else {
            return try await underlying.updateComposerConfiguration(threadID: threadID, configuration: configuration)
        }
        return try await target.updateThreadComposerConfiguration(
            threadID: threadID, machineID: machineID, configuration: configuration
        )
    }

    public func deleteAttachmentUpload(transportEnvironmentId: String, attachmentId: String) async throws {
        try await ensureCutoverAllowed(operation: "deleting attachment upload")
        guard let target = underlying as? any GoatCoreNewTaskFleetClient else { return }
        try await target.deleteAttachmentUpload(transportEnvironmentId: transportEnvironmentId, attachmentId: attachmentId)
    }
}

extension DeferredLiveGoatCoreClient: ThreadDetailParityActionsClient, ThreadDetailResendActionsClient {
    public func answerThreadSecretRequest(
        threadID: String,
        requestID: String,
        submission: InboxSecretSubmission,
        expectedKind: InboxSecretRequestKind
    ) async throws {
        let resolved = resolveForPenPairing()
        guard let target = resolved as? any ThreadDetailParityActionsClient else {
            try await resolved.answerSecretRequest(decisionID: requestID, submission: submission)
            return
        }
        try await target.answerThreadSecretRequest(
            threadID: threadID,
            requestID: requestID,
            submission: submission,
            expectedKind: expectedKind
        )
    }

    public func respondThreadHumanHandoff(
        threadID: String,
        requestID: String,
        response: InboxHandoffResponse
    ) async throws {
        let resolved = resolveForPenPairing()
        guard let target = resolved as? any ThreadDetailParityActionsClient else {
            try await resolved.respondHandoff(decisionID: requestID, response: response)
            return
        }
        try await target.respondThreadHumanHandoff(threadID: threadID, requestID: requestID, response: response)
    }

    public func completeHumanHandoff(threadID: String, requestID: String) async throws {
        guard let target = resolveForPenPairing() as? any ThreadDetailParityActionsClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "completeHumanHandoff")
        }
        try await target.completeHumanHandoff(threadID: threadID, requestID: requestID)
    }

    public func dismissUsageLimitRecovery(threadID: String, requestID: String) async throws {
        guard let target = resolveForPenPairing() as? any ThreadDetailParityActionsClient else {
            throw GoatCoreError.coreBindingNotAttached(operation: "dismissUsageLimitRecovery")
        }
        try await target.dismissUsageLimitRecovery(threadID: threadID, requestID: requestID)
    }

    public func resolveThreadResendRequest(
        threadID: String,
        machineID: String?,
        requestID: String,
        outcome: ThreadResendOutcome
    ) async throws {
        let resolved = resolveForPenPairing()
        guard let target = resolved as? any ThreadDetailResendActionsClient else {
            try await resolved.answerDecision(
                decisionID: requestID,
                answers: ["goat2:resend": .text(outcome.rawValue)]
            )
            return
        }
        try await target.resolveThreadResendRequest(
            threadID: threadID, machineID: machineID, requestID: requestID, outcome: outcome
        )
    }

    public func resolveThreadApprovalRequest(
        threadID: String,
        machineID: String?,
        requestID: String,
        action: InboxDecisionAction
    ) async throws {
        let resolved = resolveForPenPairing()
        guard let target = resolved as? any ThreadDetailResendActionsClient else {
            try await resolved.resolveDecision(decisionID: requestID, action: action)
            return
        }
        try await target.resolveThreadApprovalRequest(
            threadID: threadID, machineID: machineID, requestID: requestID, action: action
        )
    }

    public func answerThreadQuestionRequest(
        threadID: String,
        machineID: String?,
        requestID: String,
        answers: [String: ThreadUserInputAnswer]
    ) async throws {
        let resolved = resolveForPenPairing()
        guard let target = resolved as? any ThreadDetailResendActionsClient else {
            try await resolved.answerDecision(decisionID: requestID, answers: answers)
            return
        }
        try await target.answerThreadQuestionRequest(
            threadID: threadID, machineID: machineID, requestID: requestID, answers: answers
        )
    }

    public func dismissThreadQuestionRequest(
        threadID: String,
        machineID: String?,
        requestID: String
    ) async throws {
        let resolved = resolveForPenPairing()
        guard let target = resolved as? any ThreadDetailResendActionsClient else {
            try await resolved.dismissDecisionQuestion(decisionID: requestID)
            return
        }
        try await target.dismissThreadQuestionRequest(
            threadID: threadID, machineID: machineID, requestID: requestID
        )
    }

    public func updateThreadComposerConfiguration(
        threadID: String,
        machineID: String?,
        configuration: ComposerConfiguration
    ) async throws -> ComposerConfiguration {
        let resolved = resolveForPenPairing()
        guard let target = resolved as? any ThreadDetailResendActionsClient else {
            return try await resolved.updateComposerConfiguration(threadID: threadID, configuration: configuration)
        }
        return try await target.updateThreadComposerConfiguration(
            threadID: threadID, machineID: machineID, configuration: configuration
        )
    }

    public func deleteAttachmentUpload(transportEnvironmentId: String, attachmentId: String) async throws {
        guard let target = resolveForPenPairing() as? any GoatCoreNewTaskFleetClient else { return }
        try await target.deleteAttachmentUpload(transportEnvironmentId: transportEnvironmentId, attachmentId: attachmentId)
    }
}
