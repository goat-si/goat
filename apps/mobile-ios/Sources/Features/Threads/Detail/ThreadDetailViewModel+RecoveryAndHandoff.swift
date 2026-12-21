import Foundation

/// Action a user can take on an in-thread `HumanHandoffCard` (RN `HumanHandoffCard.tsx:214-255`).
public enum ThreadHumanHandoffAction: String, Sendable, Equatable {
    case review
    case complete
    case decline
    case cancel
}

/// In-thread actions for `SecretRequestCard`, `HumanHandoffCard`, and `UsageLimitRecoveryCard` (S2-13).
@MainActor
extension ThreadDetailViewModel {
    /// Submits a secret value, login, or payment card to the host (`answer_secret_request`) without echoing
    /// secret contents into errors or logs.
    @discardableResult
    public func submitSecretRequest(decisionID: String, submission: InboxSecretSubmission) async -> Bool {
        guard !isDecisionBusy(decisionID) else { return false }
        requestKeyboardDismissal()
        sendErrorMessage = nil
        let scopeKey = loadTaskKey
        inFlightDecisionIDs.insert(decisionID)
        ThreadDecisionInFlightBridge.shared.begin(decisionID, scopeKey: scopeKey)
        defer {
            inFlightDecisionIDs.remove(decisionID)
            ThreadDecisionInFlightBridge.shared.end(decisionID, scopeKey: scopeKey)
        }
        do {
            try await client.answerSecretRequest(decisionID: decisionID, submission: submission)
            patchSecretRequestResolution(decisionID: decisionID, label: submission.declined ? "Declined" : "Saved")
            await refreshSilently()
            return true
        } catch {
            pendingRequestError = ThreadPendingRequestError(
                title: "Could not save secret",
                message: "Check the connection and try again."
            )
            return false
        }
    }

    @discardableResult
    public func declineSecretRequest(decisionID: String) async -> Bool {
        await submitSecretRequest(decisionID: decisionID, submission: InboxSecretSubmission(declined: true))
    }

    /// Drives an in-thread human handoff: `.review` (`handoff_take_over`), `.complete` (`resolve_request accept`),
    /// or `.decline`/`.cancel` (`resolve_request cancel`).
    @discardableResult
    public func respondToHumanHandoff(decisionID: String, action: ThreadHumanHandoffAction) async -> Bool {
        guard !isDecisionBusy(decisionID) else { return false }
        requestKeyboardDismissal()
        sendErrorMessage = nil
        let scopeKey = loadTaskKey
        inFlightDecisionIDs.insert(decisionID)
        ThreadDecisionInFlightBridge.shared.begin(decisionID, scopeKey: scopeKey)
        defer {
            inFlightDecisionIDs.remove(decisionID)
            ThreadDecisionInFlightBridge.shared.end(decisionID, scopeKey: scopeKey)
        }
        do {
            switch action {
            case .review:
                try await client.respondHandoff(decisionID: decisionID, response: .review)
                patchHumanHandoffState(decisionID: decisionID, state: .opened)
            case .complete:
                if let parityClient = client as? any ThreadDetailParityActionsClient {
                    try await parityClient.completeHumanHandoff(threadID: threadID, requestID: decisionID)
                } else {
                    try await client.resolveDecision(decisionID: decisionID, action: .approve)
                }
                patchHumanHandoffState(decisionID: decisionID, state: .completed)
            case .decline:
                try await client.respondHandoff(decisionID: decisionID, response: .decline)
                patchHumanHandoffState(decisionID: decisionID, state: .declined)
            case .cancel:
                try await client.respondHandoff(decisionID: decisionID, response: .cancel)
                patchHumanHandoffState(decisionID: decisionID, state: .cancelled)
            }
            await refreshSilently()
            return true
        } catch {
            pendingRequestError = ThreadPendingRequestError(
                title: "Could not update handoff",
                message: error.localizedDescription
            )
            return false
        }
    }

    /// Retries a thread paused on a usage limit via `retry_thread` (`GoatThreadOpsControlClientProtocol`).
    @discardableResult
    public func retryUsageLimit(requestID: String, runID: String?) async -> Bool {
        guard !isDecisionBusy(requestID) else { return false }
        guard let ops = client as? any GoatThreadOpsControlClientProtocol else {
            pendingRequestError = ThreadPendingRequestError(
                title: "Could not retry thread",
                message: "Usage limit retry is unavailable on this host."
            )
            return false
        }
        inFlightDecisionIDs.insert(requestID)
        defer { inFlightDecisionIDs.remove(requestID) }
        do {
            _ = try await ops.retryThread(threadID: threadID, skipSetup: nil, expectedRunID: runID)
            dismissedUsageLimitIDs.insert(requestID)
            patchUsageLimitResolution(requestID: requestID, label: "Retried")
            await refreshSilently()
            return true
        } catch {
            pendingRequestError = ThreadPendingRequestError(
                title: "Could not retry thread",
                message: error.localizedDescription
            )
            return false
        }
    }

    /// Dismisses an open usage-limit recovery request (`resolve_request { outcome: "cancel" }`).
    @discardableResult
    public func dismissUsageLimit(requestID: String) async -> Bool {
        guard !isDecisionBusy(requestID) else { return false }
        inFlightDecisionIDs.insert(requestID)
        defer { inFlightDecisionIDs.remove(requestID) }
        do {
            if let parityClient = client as? any ThreadDetailParityActionsClient {
                try await parityClient.dismissUsageLimitRecovery(threadID: threadID, requestID: requestID)
            }
            dismissedUsageLimitIDs.insert(requestID)
            patchUsageLimitResolution(requestID: requestID, label: "Dismissed")
            await refreshSilently()
            return true
        } catch {
            pendingRequestError = ThreadPendingRequestError(
                title: "Could not dismiss notice",
                message: error.localizedDescription
            )
            return false
        }
    }

    /// Opens the composer model/provider picker so the user can switch model or account after a usage limit.
    public func openModelPickerForUsageLimitRecovery() {
        requestKeyboardDismissal()
        isModelPickerPresented = true
    }

    // MARK: - Optimistic Message Patches

    func patchSecretRequestResolution(decisionID: String, label: String) {
        guard case .loaded(let existing) = loadState else { return }
        let updatedMessages = existing.messages.map { msg -> ThreadMessageItem in
            guard let card = msg.secretRequest, card.decisionID == decisionID else { return msg }
            return msg.replacing(secretRequest: card.resolved(label))
        }
        loadState = .loaded(
            existing.replacing(
                messages: updatedMessages,
                activeModelLabel: existing.activeModelLabel,
                composerConfig: composerConfig,
                outboxEntries: outboxEntries,
                isStreamingActive: existing.isStreamingActive,
                runState: existing.runState
            )
        )
    }

    func patchHumanHandoffState(decisionID: String, state: ThreadHumanHandoffState) {
        guard case .loaded(let existing) = loadState else { return }
        let updatedMessages = existing.messages.map { msg -> ThreadMessageItem in
            guard let card = msg.humanHandoff, card.decisionID == decisionID else { return msg }
            return msg.replacing(humanHandoff: card.withState(state))
        }
        loadState = .loaded(
            existing.replacing(
                messages: updatedMessages,
                activeModelLabel: existing.activeModelLabel,
                composerConfig: composerConfig,
                outboxEntries: outboxEntries,
                isStreamingActive: existing.isStreamingActive,
                runState: existing.runState
            )
        )
    }

    func patchUsageLimitResolution(requestID: String, label: String) {
        guard case .loaded(let existing) = loadState else { return }
        let updatedMessages = existing.messages.map { msg -> ThreadMessageItem in
            guard let card = msg.usageLimitRecovery, card.requestID == requestID else { return msg }
            return msg.replacing(usageLimitRecovery: card.resolved(label))
        }
        loadState = .loaded(
            existing.replacing(
                messages: updatedMessages,
                activeModelLabel: existing.activeModelLabel,
                composerConfig: composerConfig,
                outboxEntries: outboxEntries,
                isStreamingActive: existing.isStreamingActive,
                runState: existing.runState
            )
        )
    }
}
