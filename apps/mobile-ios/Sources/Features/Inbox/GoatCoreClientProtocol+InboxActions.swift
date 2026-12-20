import Foundation

/// Canonical host RPC seam for Priority Inbox secret-request answers (`answer_secret_request`)
/// and human handoff actions (`handoff_take_over` / `resolve_request`).
public protocol GoatCoreInboxActionsClient: Sendable {
    func answerSecretRequest(decisionID: String, submission: InboxSecretSubmission) async throws
    func respondHandoff(decisionID: String, response: InboxHandoffResponse) async throws
}

public extension GoatCoreInboxActionsClient {
    func answerSecretRequest(decisionID: String, submission: InboxSecretSubmission) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "answerSecretRequest(\(decisionID))")
    }

    func respondHandoff(decisionID: String, response: InboxHandoffResponse) async throws {
        throw GoatCoreError.coreBindingNotAttached(operation: "respondHandoff(\(decisionID))")
    }
}

extension CutoverGatedGoatCoreClient {
    public func answerSecretRequest(decisionID: String, submission: InboxSecretSubmission) async throws {
        try await ensureCutoverAllowed(operation: "answering secret request")
        try await underlying.answerSecretRequest(decisionID: decisionID, submission: submission)
    }

    public func respondHandoff(decisionID: String, response: InboxHandoffResponse) async throws {
        try await ensureCutoverAllowed(operation: "responding to handoff")
        try await underlying.respondHandoff(decisionID: decisionID, response: response)
    }
}

extension DeferredLiveGoatCoreClient {
    func answerSecretRequest(decisionID: String, submission: InboxSecretSubmission) async throws {
        try await resolveForPenPairing().answerSecretRequest(decisionID: decisionID, submission: submission)
    }

    func respondHandoff(decisionID: String, response: InboxHandoffResponse) async throws {
        try await resolveForPenPairing().respondHandoff(decisionID: decisionID, response: response)
    }
}
