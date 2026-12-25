import Foundation

/// The answers a question request sends, keyed by question id, or nil while a question is still unanswered (RN
/// buildPendingUserInputAnswers and resolvePendingUserInputAnswer, packages/goat2-client/src/shared/userInputDraft.ts
/// :79-207). A typed answer wins; otherwise a multi-select sends every chosen value in option order and a single choice
/// sends its value. Selections hold the values options send (`InboxQuestionOption.answerValue`), so two options that
/// share a label stay distinct. An optional question left blank gets no entry; a required one, free text included, holds the
/// request back until it has an answer.
@MainActor
func inboxAnswerPayload(
    for item: InboxDecisionItem,
    selections: [String: Set<String>],
    customAnswers: [String: String]
) -> [String: ThreadUserInputAnswer]? {
    var payload: [String: ThreadUserInputAnswer] = [:]
    for question in item.questions {
        let key = InboxViewModel.draftKey(itemID: item.id, questionID: question.id)
        let custom = question.allowsCustomAnswer
            ? (customAnswers[key] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            : ""
        if !custom.isEmpty {
            payload[question.id] = .text(custom)
            continue
        }
        let chosen = selections[key] ?? []
        var values: [String] = []
        for option in question.options where chosen.contains(option.answerValue) && !values.contains(option.answerValue) {
            values.append(option.answerValue)
        }
        guard let first = values.first else {
            if !question.required { continue }
            return nil
        }
        payload[question.id] = question.multiSelect ? .choices(values) : .text(first)
    }
    // Nothing answered is nothing to send; the client refuses it too.
    return payload.isEmpty ? nil : payload
}

extension InboxViewModel {
    /// RN togglePendingUserInputOptionSelection (userInputDraft.ts:155-181): a multi-select toggles the option, a
    /// single choice sets it, and either clears the typed answer.
    public func toggleOption(itemID: String, question: InboxQuestion, option: InboxQuestionOption) {
        // RN disables the options while the answer is being sent (PendingUserInputBody.tsx:110-114).
        guard !inFlightItemIDs.contains(itemID) else { return }
        let key = Self.draftKey(itemID: itemID, questionID: question.id)
        var current = questionSelections[key] ?? []
        if question.multiSelect {
            if current.contains(option.answerValue) { current.remove(option.answerValue) } else { current.insert(option.answerValue) }
        } else {
            current = [option.answerValue]
        }
        questionSelections[key] = current
        customAnswers[key] = ""
    }

    /// RN setPendingUserInputCustomAnswer (:109-128): non-blank text replaces the selection.
    public func setCustomAnswer(itemID: String, question: InboxQuestion, text: String) {
        guard question.allowsCustomAnswer, !inFlightItemIDs.contains(itemID) else { return }
        let key = Self.draftKey(itemID: itemID, questionID: question.id)
        customAnswers[key] = text
        if !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            questionSelections[key] = nil
        }
    }

    /// RN isPendingUserInputOptionSelected (:130-145): a typed answer unchecks the options.
    public func isOptionSelected(itemID: String, question: InboxQuestion, option: InboxQuestionOption) -> Bool {
        let key = Self.draftKey(itemID: itemID, questionID: question.id)
        if question.allowsCustomAnswer,
           !(customAnswers[key] ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return false
        }
        return questionSelections[key]?.contains(option.answerValue) == true
    }
}
