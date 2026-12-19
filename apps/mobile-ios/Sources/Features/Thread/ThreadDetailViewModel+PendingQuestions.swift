import Foundation

/// A failed answer or dismissal on a pending question card.
public struct ThreadPendingRequestError: Identifiable, Sendable, Equatable {
    public let id = UUID()
    public let title: String
    public let message: String
}

/// Pending question cards: answer every question at once, or dismiss the request (TICKET-10;
/// RN `apps/mobile/src/state/use-selected-thread-requests.ts:360-525`).
extension ThreadDetailViewModel {
    /// True while this screen or another screen on the same thread is answering the request
    /// (`ThreadDecisionInFlightBridge` spans the view models of one machine and thread).
    public func isDecisionBusy(_ decisionID: String) -> Bool {
        inFlightDecisionIDs.contains(decisionID)
            || ThreadDecisionInFlightBridge.shared.isDecisionInFlight(decisionID, scopeKey: loadTaskKey)
            || ThreadDecisionInFlightBridge.shared.isAwaitingResolution(decisionID, scopeKey: loadTaskKey)
    }

    /// Unlocks answered requests once a loaded thread no longer lists them as open.
    func releaseResolvedDecisions() {
        let open = Set(ThreadPendingRequests.approvals(in: messages).map(\.decisionID))
            .union(ThreadPendingRequests.questions(in: messages).map(\.decisionID))
        ThreadDecisionInFlightBridge.shared.releaseResolved(scopeKey: loadTaskKey, stillOpen: open)
    }

    private func openQuestion(_ decisionID: String) -> ThreadAskRequestCard? {
        messages.compactMap(\.askRequest).first { $0.decisionID == decisionID && $0.answeredText == nil }
    }

    /// Sends every answer in one call. A failure keeps the request open and raises "Could not send answer"
    /// (RN `use-selected-thread-requests.ts:461-484`). Returns whether the host took the answer.
    @discardableResult
    public func answerPendingQuestion(decisionID: String, answers: [String: ThreadUserInputAnswer]) async -> Bool {
        guard !isDecisionBusy(decisionID), let ask = openQuestion(decisionID), ask.canRespond else { return false }
        // Every required question needs its answer; an optional one may be left out (RN `buildPendingUserInputAnswers`).
        guard ask.questions.allSatisfy({ !$0.required || answers[$0.id] != nil }) else { return false }
        return await runDecision(decisionID) {
            try await self.client.answerDecision(decisionID: decisionID, answers: answers)
            self.pendingQuestionDrafts.removeValue(forKey: decisionID)
            self.patchInlineAskAnswer(decisionID: decisionID, answer: ThreadUserInputDraft.summary(of: answers, questions: ask.questions))
        } failed: { error in
            ThreadPendingRequestError(title: "Could not send answer", message: error.localizedDescription)
        }
    }

    /// "Dismiss without answering" (RN `onDismissUserInput`, `use-selected-thread-requests.ts:497-523`).
    @discardableResult
    public func dismissPendingQuestion(decisionID: String) async -> Bool {
        guard !isDecisionBusy(decisionID), let ask = openQuestion(decisionID), ask.dismissible else { return false }
        return await runDecision(decisionID) {
            try await self.client.dismissDecisionQuestion(decisionID: decisionID)
            self.pendingQuestionDrafts.removeValue(forKey: decisionID)
            self.patchInlineAskAnswer(decisionID: decisionID, answer: "Dismissed")
        } failed: { error in
            ThreadPendingRequestError(title: "Could not dismiss the question", message: error.localizedDescription)
        }
    }

    private func runDecision(
        _ decisionID: String,
        _ operation: () async throws -> Void,
        failed: (any Error) -> ThreadPendingRequestError
    ) async -> Bool {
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
            pendingRequestError = failed(error)
            return false
        }
        ThreadDecisionInFlightBridge.shared.markAwaitingResolution(decisionID, scopeKey: scopeKey)
        await refreshSilently()
        return true
    }
}
