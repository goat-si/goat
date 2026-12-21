import Foundation

/// Inline approval and question decisions in the thread feed.
extension ThreadDetailViewModel {
    public func resolveInlineApproval(decisionID: String, action: InboxDecisionAction) async {
        guard !isDecisionBusy(decisionID) else { return }
        requestKeyboardDismissal()
        sendErrorMessage = nil
        // Fail closed if approval metadata is missing or already resolved.
        guard let matchingApproval = messages.compactMap(\.inlineApproval).first(where: { $0.decisionID == decisionID }),
              matchingApproval.resolutionLabel == nil else {
            sendErrorMessage = "Cannot resolve unknown or already-resolved approval \(decisionID)."
            return
        }

        let scopeKey = loadTaskKey
        inFlightDecisionIDs.insert(decisionID)
        ThreadDecisionInFlightBridge.shared.begin(decisionID, scopeKey: scopeKey)
        defer {
            inFlightDecisionIDs.remove(decisionID)
            ThreadDecisionInFlightBridge.shared.end(decisionID, scopeKey: scopeKey)
        }

        // No biometric prompt here: RN's pending approval card sends the decision directly
        // (use-selected-thread-requests.ts:335-362); RN uses biometrics only in the QR approval sheet.
        do {
            if let scopedClient = client as? any ThreadDetailResendActionsClient {
                try await scopedClient.resolveThreadApprovalRequest(
                    threadID: threadID,
                    machineID: machineID,
                    requestID: decisionID,
                    action: action
                )
            } else {
                try await client.resolveDecision(decisionID: decisionID, action: action)
            }
            ThreadDecisionInFlightBridge.shared.markAwaitingResolution(decisionID, scopeKey: scopeKey)
            patchInlineApprovalResolution(
                decisionID: decisionID,
                label: action.resolutionLabel
            )
            await refreshSilently()
        } catch {
            if Self.isApprovalNoLongerOpenError(error) {
                closedApprovalDecisionIDs.insert(decisionID)
            } else {
                sendErrorMessage = error.localizedDescription
            }
        }
    }

    /// RN `isApprovalRequestNoLongerOpen` (`PendingApprovalCard.tsx:166`, `REQUEST_NO_LONGER_OPEN = "request_not_found"`):
    /// detects host refusal when another device or the agent already settled the request.
    static func isApprovalNoLongerOpenError(_ error: any Error) -> Bool {
        let message = error.localizedDescription.lowercased()
        return message.contains("request_not_found")
            || message.contains("no longer open")
            || message.contains("already resolved")
            || message.contains("request_not_open")
            || message.contains("not_pending")
    }

    public func answerInlineAsk(decisionID: String, answer: String) async {
        guard !isDecisionBusy(decisionID) else { return }
        let trimmed = answer.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        requestKeyboardDismissal()
        sendErrorMessage = nil

        // Fail closed if ask metadata is missing or already answered.
        guard let matchingAsk = messages.compactMap(\.askRequest).first(where: { $0.decisionID == decisionID }),
              matchingAsk.answeredText == nil else {
            sendErrorMessage = "Cannot answer unknown or already-answered question \(decisionID)."
            return
        }

        let scopeKey = loadTaskKey
        inFlightDecisionIDs.insert(decisionID)
        ThreadDecisionInFlightBridge.shared.begin(decisionID, scopeKey: scopeKey)
        defer {
            inFlightDecisionIDs.remove(decisionID)
            ThreadDecisionInFlightBridge.shared.end(decisionID, scopeKey: scopeKey)
        }

        do {
            if let scopedClient = client as? any ThreadDetailResendActionsClient {
                let qID = matchingAsk.questions.first?.id ?? decisionID
                let wireAnswers = Self.normalizedQuestionAnswers([qID: .text(trimmed)], for: matchingAsk)
                try await scopedClient.answerThreadQuestionRequest(
                    threadID: threadID,
                    machineID: machineID,
                    requestID: decisionID,
                    answers: wireAnswers
                )
            } else {
                try await client.answerDecision(decisionID: decisionID, answer: trimmed)
            }
            inlineAskDrafts.removeValue(forKey: decisionID)
            patchInlineAskAnswer(decisionID: decisionID, answer: trimmed)
            await refreshSilently()
        } catch {
            sendErrorMessage = error.localizedDescription
        }
    }

    func patchInlineApprovalResolution(decisionID: String, label: String) {
        guard case .loaded(let existing) = loadState else { return }
        let updatedMessages = existing.messages.map { msg -> ThreadMessageItem in
            guard let approval = msg.inlineApproval, approval.decisionID == decisionID else { return msg }
            return msg.replacing(
                inlineApproval: ThreadInlineApprovalCard(
                    decisionID: approval.decisionID,
                    title: approval.title,
                    summary: approval.summary,
                    requiresBiometricApproval: approval.requiresBiometricApproval,
                    resolutionLabel: label,
                    options: approval.options,
                    canRespond: approval.canRespond
                )
            )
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

    func patchInlineAskAnswer(decisionID: String, answer: String) {
        guard case .loaded(let existing) = loadState else { return }
        let updatedMessages = existing.messages.map { msg -> ThreadMessageItem in
            guard let ask = msg.askRequest, ask.decisionID == decisionID else { return msg }
            return msg.replacing(askRequest: ask.answered(answer))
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
