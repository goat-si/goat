import Foundation

/// Demo answers for pending questions with several questions or multi-select (TICKET-10).
extension PreviewGoatCoreClient {
    private func openAsk(_ decisionID: String) -> ThreadAskRequestCard? {
        messagesByThreadID.values.joined().compactMap(\.askRequest)
            .first { $0.decisionID == decisionID && $0.answeredText == nil }
    }

    public func answerDecision(decisionID: String, answers: [String: ThreadUserInputAnswer]) async throws {
        try checkForcedError()
        try lock.withLock {
            guard let ask = openAsk(decisionID) else {
                throw GoatCoreError.rpcFailure(message: "Decision \(decisionID) is no longer pending.")
            }
            for question in ask.questions where question.required && answers[question.id] == nil {
                throw GoatCoreError.rpcFailure(message: "Answer \"\(question.header.isEmpty ? question.question : question.header)\" before submitting.")
            }
            for (questionID, answer) in answers {
                guard let question = ask.questions.first(where: { $0.id == questionID }) else {
                    throw GoatCoreError.rpcFailure(message: "Question \(questionID) is not part of \(decisionID).")
                }
                let offered = Set(question.options.map(\.submitValue))
                switch answer {
                case .choices(let values):
                    guard question.multiSelect, !values.isEmpty, values.allSatisfy(offered.contains) else {
                        throw GoatCoreError.rpcFailure(message: "Question \(questionID) does not take those choices.")
                    }
                case .text(let value):
                    guard question.allowCustomAnswer || offered.contains(value) else {
                        throw GoatCoreError.rpcFailure(message: "Question \(questionID) takes only its offered options.")
                    }
                }
            }
            snapshot = copySnapshot(inboxItems: snapshot.inboxItems.filter { $0.id != decisionID })
            markInlineAskAnswered(decisionID: decisionID, answer: ThreadUserInputDraft.summary(of: answers, questions: ask.questions))
        }
    }

    public func dismissDecisionQuestion(decisionID: String) async throws {
        try checkForcedError()
        try lock.withLock {
            guard let ask = openAsk(decisionID), ask.dismissible else {
                throw GoatCoreError.rpcFailure(message: "Decision \(decisionID) cannot be dismissed.")
            }
            snapshot = copySnapshot(inboxItems: snapshot.inboxItems.filter { $0.id != decisionID })
            markInlineAskAnswered(decisionID: decisionID, answer: "Dismissed")
        }
    }
}
