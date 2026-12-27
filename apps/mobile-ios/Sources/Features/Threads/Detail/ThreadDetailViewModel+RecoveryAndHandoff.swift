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
    /// Submits a secret value, login, or payment card to the host (`answer_secret_request`) via thread-scoped
    /// routing (P0-2) without echoing secret contents into errors or logs.
    @discardableResult
    public func submitSecretRequest(decisionID: String, submission: InboxSecretSubmission) async -> Bool {
        guard !isDecisionBusy(decisionID) else { return false }
        let expectedKind = messages.compactMap(\.secretRequest).first(where: { $0.decisionID == decisionID })?.requestKind ?? .value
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
            if let parityClient = client as? any ThreadDetailParityActionsClient {
                try await parityClient.answerThreadSecretRequest(
                    threadID: actionThreadID,
                    requestID: decisionID,
                    submission: submission,
                    expectedKind: expectedKind
                )
            } else {
                try await client.answerSecretRequest(decisionID: decisionID, submission: submission)
            }
            patchSecretRequestResolution(decisionID: decisionID, label: submission.declined ? "Declined" : "Saved")
            await refreshSilently()
            return true
        } catch {
            // Never echo raw error strings that could include secret input values.
            pendingRequestError = ThreadPendingRequestError(
                title: GoatL10n.sourceText("Could not save secret"),
                message: GoatL10n.sourceText("Check the connection and try again.")
            )
            return false
        }
    }

    @discardableResult
    public func declineSecretRequest(decisionID: String) async -> Bool {
        await submitSecretRequest(decisionID: decisionID, submission: InboxSecretSubmission(declined: true))
    }

    /// Drives an in-thread human handoff: `.review` (`handoff_take_over`), `.complete` (`resolve_request accept`),
    /// or `.decline`/`.cancel` (`resolve_request cancel`), persisting local `.opened` state across refreshes (P1-2).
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
                if let opener = client as? any ThreadHandoffHumanClient {
                    let location = messages.compactMap(\.humanHandoff).first { $0.decisionID == decisionID }?.location
                    let human = try await opener.openThreadHumanHandoff(
                        threadID: actionThreadID, requestID: decisionID,
                        fallbackLocation: location ?? InboxHandoffHuman.defaultLocation
                    )
                    setHandoffHuman(human, decisionID: decisionID)
                } else if let parityClient = client as? any ThreadDetailParityActionsClient {
                    try await parityClient.respondThreadHumanHandoff(
                        threadID: actionThreadID, requestID: decisionID, response: .review
                    )
                } else {
                    try await client.respondHandoff(decisionID: decisionID, response: .review)
                }
                openedHumanHandoffIDs.insert(decisionID)
                patchHumanHandoffState(decisionID: decisionID, state: .opened)
            case .complete:
                if let parityClient = client as? any ThreadDetailParityActionsClient {
                    try await parityClient.completeHumanHandoff(threadID: actionThreadID, requestID: decisionID)
                } else {
                    try await client.resolveDecision(decisionID: decisionID, action: .approve)
                }
                openedHumanHandoffIDs.remove(decisionID)
                setHandoffHuman(nil, decisionID: decisionID)
                patchHumanHandoffState(decisionID: decisionID, state: .completed)
            case .decline:
                if let parityClient = client as? any ThreadDetailParityActionsClient {
                    try await parityClient.respondThreadHumanHandoff(
                        threadID: actionThreadID, requestID: decisionID, response: .decline
                    )
                } else {
                    try await client.respondHandoff(decisionID: decisionID, response: .decline)
                }
                openedHumanHandoffIDs.remove(decisionID)
                setHandoffHuman(nil, decisionID: decisionID)
                patchHumanHandoffState(decisionID: decisionID, state: .declined)
            case .cancel:
                if let parityClient = client as? any ThreadDetailParityActionsClient {
                    try await parityClient.respondThreadHumanHandoff(
                        threadID: actionThreadID, requestID: decisionID, response: .cancel
                    )
                } else {
                    try await client.respondHandoff(decisionID: decisionID, response: .cancel)
                }
                openedHumanHandoffIDs.remove(decisionID)
                setHandoffHuman(nil, decisionID: decisionID)
                patchHumanHandoffState(decisionID: decisionID, state: .cancelled)
            }
            await refreshSilently()
            return true
        } catch {
            pendingRequestError = ThreadPendingRequestError(
                title: GoatL10n.sourceText("Could not update handoff"),
                message: error.localizedDescription
            )
            return false
        }
    }

    /// Retries a thread paused on a usage limit via `retry_thread` (`GoatThreadOpsControlClientProtocol`).
    @discardableResult
    public func retryUsageLimit(cardID: String, runID: String?) async -> Bool {
        guard !isDecisionBusy(cardID) else { return false }
        guard let ops = client as? any GoatThreadOpsControlClientProtocol else {
            pendingRequestError = ThreadPendingRequestError(
                title: GoatL10n.sourceText("Could not retry thread"),
                message: GoatL10n.sourceText("Usage limit retry is unavailable on this host.")
            )
            return false
        }
        inFlightDecisionIDs.insert(cardID)
        defer { inFlightDecisionIDs.remove(cardID) }
        do {
            _ = try await ops.retryThread(threadID: actionThreadID, skipSetup: nil, expectedRunID: runID)
            dismissedUsageLimitIDs.insert(cardID)
            patchUsageLimitResolution(cardID: cardID, label: "Retried")
            await refreshSilently()
            return true
        } catch {
            pendingRequestError = ThreadPendingRequestError(
                title: GoatL10n.sourceText("Could not retry thread"),
                message: error.localizedDescription
            )
            return false
        }
    }

    /// Dismisses a usage-limit recovery card: sends `resolve_request { outcome: "cancel" }` when the host
    /// still holds an open `requestID`, or hides locally for a post-failure withdrawn recovery (`requestID == nil`).
    @discardableResult
    public func dismissUsageLimit(card: ThreadUsageLimitRecoveryCard) async -> Bool {
        guard !isDecisionBusy(card.id) else { return false }
        inFlightDecisionIDs.insert(card.id)
        defer { inFlightDecisionIDs.remove(card.id) }
        do {
            if let requestID = card.requestID,
               let parityClient = client as? any ThreadDetailParityActionsClient {
                try await parityClient.dismissUsageLimitRecovery(threadID: actionThreadID, requestID: requestID)
            }
            dismissedUsageLimitIDs.insert(card.id)
            patchUsageLimitResolution(cardID: card.id, label: "Dismissed")
            if card.requestID != nil {
                await refreshSilently()
            }
            return true
        } catch {
            pendingRequestError = ThreadPendingRequestError(
                title: GoatL10n.sourceText("Could not dismiss notice"),
                message: error.localizedDescription
            )
            return false
        }
    }

    /// Convenience overload for callers with a host `requestID`.
    @discardableResult
    public func dismissUsageLimit(requestID: String) async -> Bool {
        let card = messages.compactMap(\.usageLimitRecovery).first(where: { $0.requestID == requestID })
            ?? ThreadUsageLimitRecoveryCard(requestID: requestID, summary: "")
        return await dismissUsageLimit(card: card)
    }

    /// Opens the composer model/provider picker so the user can switch model or account after a usage limit.
    public func openModelPickerForUsageLimitRecovery() {
        requestKeyboardDismissal()
        isModelPickerPresented = true
    }

    /// Resolves an open unconfirmed-message `RequestKind::Resend` hold via `resolve_request`
    /// (`outcome: "resend"` or `"dropped"`), optimistically clears the card + any stale provider-switch
    /// blocker error banner, and refreshes the thread silently.
    @discardableResult
    public func resolveResendRequest(
        requestID: String,
        outcome: ThreadResendOutcome
    ) async -> Bool {
        let trimmed = requestID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, !isDecisionBusy(trimmed) else { return false }
        requestKeyboardDismissal()
        let scopeKey = loadTaskKey
        inFlightDecisionIDs.insert(trimmed)
        ThreadDecisionInFlightBridge.shared.begin(trimmed, scopeKey: scopeKey)
        defer {
            inFlightDecisionIDs.remove(trimmed)
            ThreadDecisionInFlightBridge.shared.end(trimmed, scopeKey: scopeKey)
        }
        do {
            if let resendClient = client as? any ThreadDetailResendActionsClient {
                try await resendClient.resolveThreadResendRequest(
                    threadID: threadID,
                    machineID: machineID,
                    requestID: trimmed,
                    outcome: outcome
                )
            } else {
                try await client.answerDecision(
                    decisionID: trimmed,
                    answers: ["goat2:resend": .text(outcome.rawValue)]
                )
            }
            resolvedResendRequestIDs.insert(trimmed)
            openResendRequests.removeAll { $0.requestID == trimmed }
            sendErrorMessage = nil
            await refreshSilently()
            return true
        } catch {
            pendingRequestError = ThreadPendingRequestError(
                title: outcome == .resend ? GoatL10n.sourceText("Could not resend message") : GoatL10n.sourceText("Could not drop message"),
                message: error.localizedDescription
            )
            return false
        }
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

    func patchUsageLimitResolution(cardID: String, label: String) {
        guard case .loaded(let existing) = loadState else { return }
        let updatedMessages = existing.messages.map { msg -> ThreadMessageItem in
            guard let card = msg.usageLimitRecovery, card.id == cardID else { return msg }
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
