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
        // A request on a saved page may have been settled since; it takes no answer until the machine confirms it.
        !opening.requestsConfirmed
            || inFlightDecisionIDs.contains(decisionID)
            || ThreadDecisionInFlightBridge.shared.isDecisionInFlight(decisionID, scopeKey: loadTaskKey)
            || ThreadDecisionInFlightBridge.shared.isAwaitingResolution(decisionID, scopeKey: loadTaskKey)
    }

    /// Unlocks answered requests once a loaded thread no longer lists them as open, and drops their drafts (RN prunes the
    /// drafts of resolved requests, `use-selected-thread-requests.ts:94-108`). A request that closed without an answer
    /// (Stop, a timeout) first returns its typed answers to the thread's draft (`user-input-drafts.ts:115-160`). RN knows
    /// that from the request's status; the native model knows only that an answer from this phone was accepted or that the
    /// host reports an answer, so a request answered on another device whose answer the client does not report also returns
    /// its typed text, which keeps it rather than losing it. While this phone is still sending an answer or a dismissal,
    /// its drafts stay until the call settles: accepted, they go; failed, the next update returns the text.
    func releaseResolvedDecisions() {
        let openQuestions = Set(ThreadPendingRequests.questions(in: messages).map(\.decisionID))
        let open = Set(ThreadPendingRequests.approvals(in: messages).map(\.decisionID)).union(openQuestions)
        let sending = { (decisionID: String) in
            self.inFlightDecisionIDs.contains(decisionID)
                || ThreadDecisionInFlightBridge.shared.isDecisionInFlight(decisionID, scopeKey: self.loadTaskKey)
        }
        let closedDrafts = pendingQuestionDrafts.filter { !openQuestions.contains($0.key) && !sending($0.key) }
        for (decisionID, drafts) in closedDrafts.sorted(by: { $0.key < $1.key }) {
            let ask = messages.compactMap(\.askRequest).first { $0.decisionID == decisionID }
            let answered = ask?.answeredText != nil
                || ThreadDecisionInFlightBridge.shared.isAwaitingResolution(decisionID, scopeKey: loadTaskKey)
            guard !answered else { continue }
            let order = ask?.questions.map(\.id) ?? drafts.keys.sorted()
            for questionID in order {
                draftText = ThreadUserInputDraft.appendingAnswer(drafts[questionID]?.customAnswer, to: draftText)
            }
        }
        ThreadDecisionInFlightBridge.shared.releaseResolved(scopeKey: loadTaskKey, stillOpen: open)
        if !closedDrafts.isEmpty {
            pendingQuestionDrafts = pendingQuestionDrafts.filter { closedDrafts[$0.key] == nil }
        }
    }

    private func openQuestion(_ decisionID: String) -> ThreadAskRequestCard? {
        messages.compactMap(\.askRequest).first { $0.decisionID == decisionID && $0.answeredText == nil }
    }

    /// Sends every answer in one call. A failure keeps the request open and raises "Could not send answer"
    /// (RN `use-selected-thread-requests.ts:461-484`). An accepted answer keeps its drafts, so the locked card shows what
    /// was sent until the host's update drops the request (`:471-473`); nothing closes it locally. Returns whether the host
    /// took the answer.
    @discardableResult
    public func answerPendingQuestion(decisionID: String, answers: [String: ThreadUserInputAnswer]) async -> Bool {
        guard !isDecisionBusy(decisionID), let ask = openQuestion(decisionID), ask.canRespond else { return false }
        // Every required question needs its answer; an optional one may be left out (RN `buildPendingUserInputAnswers`).
        guard ask.questions.allSatisfy({ !$0.required || answers[$0.id] != nil }) else { return false }
        guard await agreesToAIData(in: SecretAnswerText.scope(decisionID, in: "thread")) else { return false }
        requestKeyboardDismissal()
        let wireAnswers = Self.normalizedQuestionAnswers(answers, for: ask)
        return await runDecision(decisionID) {
            if let scopedClient = self.client as? any ThreadDetailResendActionsClient {
                try await scopedClient.answerThreadQuestionRequest(
                    threadID: self.threadID,
                    machineID: self.machineID,
                    requestID: decisionID,
                    answers: wireAnswers
                )
            } else {
                try await self.client.answerDecision(decisionID: decisionID, answers: wireAnswers)
            }
        } failed: { error in
            ThreadPendingRequestError(title: GoatL10n.sourceText("Could not send answer"), message: error.localizedDescription)
        }
    }

    /// Distinguishes an offered `RequestKind::Decision` option pick (`"goat2:decision"` -> `outcome: "decided"`)
    /// from typed free text (`"goat2:decision:text"` -> `outcome: "answered", text:` with no `optionId`/`answers`).
    static func normalizedQuestionAnswers(
        _ answers: [String: ThreadUserInputAnswer],
        for ask: ThreadAskRequestCard
    ) -> [String: ThreadUserInputAnswer] {
        guard answers.count == 1,
              ask.questions.count == 1,
              ask.questions[0].id == "goat2:decision",
              let rawAnswer = answers["goat2:decision"] else {
            return answers
        }
        let submitted: String
        switch rawAnswer {
        case .text(let value):
            submitted = value.trimmingCharacters(in: .whitespacesAndNewlines)
        case .choices(let values):
            submitted = values.count == 1 ? values[0].trimmingCharacters(in: .whitespacesAndNewlines) : ""
        }
        let offeredValues = Set(ask.questions[0].options.map(\.submitValue))
        if offeredValues.contains(submitted) {
            return ["goat2:decision": .text(submitted)]
        }
        return ["goat2:decision:text": .text(submitted)]
    }

    /// "Dismiss without answering" (RN `onDismissUserInput`, `use-selected-thread-requests.ts:497-523`).
    @discardableResult
    public func dismissPendingQuestion(decisionID: String) async -> Bool {
        guard !isDecisionBusy(decisionID), let ask = openQuestion(decisionID), ask.dismissible else { return false }
        requestKeyboardDismissal()
        return await runDecision(decisionID) {
            if let scopedClient = self.client as? any ThreadDetailResendActionsClient {
                try await scopedClient.dismissThreadQuestionRequest(
                    threadID: self.threadID,
                    machineID: self.machineID,
                    requestID: decisionID
                )
            } else {
                try await self.client.dismissDecisionQuestion(decisionID: decisionID)
            }
            self.pendingQuestionDrafts.removeValue(forKey: decisionID)
            self.patchInlineAskAnswer(decisionID: decisionID, answer: "Dismissed")
        } failed: { error in
            ThreadPendingRequestError(title: GoatL10n.sourceText("Could not dismiss the question"), message: error.localizedDescription)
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
