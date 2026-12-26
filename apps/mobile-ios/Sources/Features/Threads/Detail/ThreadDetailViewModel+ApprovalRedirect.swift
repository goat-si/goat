import Foundation

/// What a composed message does when an approval is open (RN `redirectDecline`, `features/threads/redirectDecline.ts`).
enum ThreadApprovalRedirect: Equatable {
    /// No approval holds the message; send it.
    case proceed
    /// The message became the decline's feedback and is not sent again.
    case responded
    /// Nothing may go out; the draft stays.
    case blocked
}

extension ThreadDetailViewModel {
    /// Open approvals a message would replace. One the provider can no longer answer, or the host already closed, holds
    /// nothing back.
    private var redirectableApprovals: [ThreadInlineApprovalCard] {
        ThreadPendingRequests.approvals(in: messages)
            .filter { $0.canRespond && !closedApprovalDecisionIDs.contains($0.decisionID) }
    }

    /// An approval that takes feedback gets the typed text with its decline. Otherwise every open approval is declined
    /// first and the message follows.
    func redirectPendingApprovals(draft: String, attachments: [ComposerAttachmentItem]) async -> ThreadApprovalRedirect {
        // RN reads the first pending approval for feedback, live or not (`redirectDecline.ts:25-26`).
        let first = ThreadPendingRequests.approvals(in: messages)
            .first { !closedApprovalDecisionIDs.contains($0.decisionID) }
        let open = redirectableApprovals
        guard !open.isEmpty else { return .proceed }
        guard !open.contains(where: { isDecisionBusy($0.decisionID) }) else {
            explainHeldSend()
            return .blocked
        }
        sendErrorMessage = nil
        isSending = true
        defer { isSending = false }

        // "yes" or "no" alone is the answer itself, not feedback.
        if let answered = await answerOpenApproval(draft: draft, attachments: attachments) { return answered }

        if let first, first.canRespond, first.supportsFeedback,
           let responder = client as? any ThreadApprovalFeedbackClient {
            let feedback = draft.trimmingCharacters(in: .whitespacesAndNewlines)
            guard attachments.isEmpty else {
                sendErrorMessage = Self.feedbackAttachmentsMessage(locale: GoatL10n.activeLocale)
                return .blocked
            }
            guard composerSecretChips.isEmpty else {
                sendErrorMessage = Self.chipsNeedMessage
                return .blocked
            }
            guard !feedback.isEmpty else { return .blocked }
            let quote = composerQuote
            let answered = await declineForRedirect(first.decisionID) {
                try await responder.declineThreadApprovalRequest(
                    threadID: self.threadID, machineID: self.machineID, requestID: first.decisionID,
                    // Feedback has no field for a quote.
                    feedback: ComposerContextSerializer.prepareForSend(text: quote?.fallbackText(feedback) ?? feedback).text
                )
            }
            guard answered else { return .blocked }
            // Text typed while the answer was on its way is a new draft and stays.
            if draftText == draft { draftText = "" }
            if composerQuote == quote { composerQuote = nil }
            await refreshSilently()
            return .responded
        }

        for approval in open {
            let id = approval.decisionID
            let answered = await declineForRedirect(id) {
                if let scoped = self.client as? any ThreadDetailResendActionsClient {
                    try await scoped.resolveThreadApprovalRequest(
                        threadID: self.threadID, machineID: self.machineID, requestID: id, action: .deny
                    )
                } else {
                    try await self.client.resolveDecision(decisionID: id, action: .deny)
                }
            }
            // One another device or the agent already settled no longer blocks the agent either.
            guard answered || closedApprovalDecisionIDs.contains(id) else { return .blocked }
        }
        // A draft edited meanwhile is not what was sent, and a new approval would block the redirect again.
        guard draftText == draft, stagedAttachments.map(\.id) == attachments.map(\.id), redirectableApprovals.isEmpty else {
            return .blocked
        }
        return .proceed
    }

    /// RN `isApprovalRequestNoLongerOpen`, plus the wording the host's refusal reaches this client with
    /// (`goat2-host-core/src/core/actor/resolve.rs:134`, "request is not open").
    static func isRequestSettledError(_ error: any Error) -> Bool {
        if isApprovalNoLongerOpenError(error) { return true }
        let message = error.englishDescription.lowercased()
        return message.contains("request is not open") || message.contains("no longer pending")
    }

    static func feedbackAttachmentsMessage(locale: Locale) -> String {
        GoatL10n.sourceText("Send approval feedback without attachments or added context.",
                            locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }

    private static func closedApprovalMessage(locale: Locale) -> String {
        GoatL10n.sourceText("This request is no longer open. Send again to post your message.",
                            locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }

    private func declineForRedirect(_ decisionID: String, _ operation: () async throws -> Void) async -> Bool {
        let scopeKey = loadTaskKey
        inFlightDecisionIDs.insert(decisionID)
        ThreadDecisionInFlightBridge.shared.begin(decisionID, scopeKey: scopeKey)
        defer {
            inFlightDecisionIDs.remove(decisionID)
            ThreadDecisionInFlightBridge.shared.end(decisionID, scopeKey: scopeKey)
        }
        do {
            try await operation()
        } catch {
            if Self.isRequestSettledError(error) {
                closedApprovalDecisionIDs.insert(decisionID)
                sendErrorMessage = Self.closedApprovalMessage(locale: GoatL10n.activeLocale)
            } else {
                sendErrorMessage = error.localizedDescription
            }
            return false
        }
        ThreadDecisionInFlightBridge.shared.markAwaitingResolution(decisionID, scopeKey: scopeKey)
        patchInlineApprovalResolution(decisionID: decisionID, label: InboxDecisionAction.deny.resolutionLabel)
        return true
    }
}
