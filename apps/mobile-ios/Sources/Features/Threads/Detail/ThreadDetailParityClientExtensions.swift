import Foundation

/// Canonical host RPC seam for in-thread human handoff completion (`resolve_request { outcome: "accept" }`)
/// and usage-limit recovery dismissal (`resolve_request { outcome: "cancel" }`), matching RN
/// `handoffMethods.ts:284` and `usageLimitRecovery.mobile.test.ts:18`.
public protocol ThreadDetailParityActionsClient: Sendable {
    func completeHumanHandoff(threadID: String, requestID: String) async throws
    func dismissUsageLimitRecovery(threadID: String, requestID: String) async throws
}

extension LiveGoatCoreClient: ThreadDetailParityActionsClient {
    public func completeHumanHandoff(threadID: String, requestID: String) async throws {
        try await sendThreadResolveRequest(threadID: threadID, requestID: requestID, outcome: "accept")
    }

    public func dismissUsageLimitRecovery(threadID: String, requestID: String) async throws {
        try await sendThreadResolveRequest(threadID: threadID, requestID: requestID, outcome: "cancel")
    }

    private func sendThreadResolveRequest(threadID: String, requestID: String, outcome: String) async throws {
        let trimmedRequestID = requestID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedRequestID.isEmpty else {
            throw GoatCoreError.rpcFailure(message: "Request ID cannot be empty.")
        }
        let target = try resolveReadPageTarget(threadID: threadID, machineID: nil)
        var payload: [String: Any] = [
            "threadId": target.wireThreadID,
            "requestId": trimmedRequestID,
            "outcome": outcome,
        ]
        if let machine = target.remoteMachineWire {
            payload["machine"] = machine
        }
        _ = try await performCanonicalRPC(
            environmentID: target.transportEnvironmentID,
            method: "resolve_request",
            paramsJSON: LiveGoatCoreClientProjections.encodeJSON(payload),
            clientRequestID: UUID().uuidString
        )
    }
}

extension CutoverGatedGoatCoreClient: ThreadDetailParityActionsClient {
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

    public func deleteAttachmentUpload(transportEnvironmentId: String, attachmentId: String) async throws {
        try await ensureCutoverAllowed(operation: "deleting attachment upload")
        guard let target = underlying as? any GoatCoreNewTaskFleetClient else { return }
        try await target.deleteAttachmentUpload(transportEnvironmentId: transportEnvironmentId, attachmentId: attachmentId)
    }
}

extension DeferredLiveGoatCoreClient: ThreadDetailParityActionsClient {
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

    public func deleteAttachmentUpload(transportEnvironmentId: String, attachmentId: String) async throws {
        guard let target = resolveForPenPairing() as? any GoatCoreNewTaskFleetClient else { return }
        try await target.deleteAttachmentUpload(transportEnvironmentId: transportEnvironmentId, attachmentId: attachmentId)
    }
}
