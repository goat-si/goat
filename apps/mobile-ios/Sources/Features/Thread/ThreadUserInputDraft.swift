import Foundation

/// What the user has picked or typed for one question (RN `PendingUserInputDraftAnswer`,
/// `packages/goat2-client/src/shared/userInputDraft.ts:11-16`). Attachments are not carried on iOS yet.
public struct ThreadUserInputDraftAnswer: Sendable, Equatable, Hashable {
    public var selectedOptionValues: [String]
    public var customAnswer: String

    public init(selectedOptionValues: [String] = [], customAnswer: String = "") {
        self.selectedOptionValues = selectedOptionValues
        self.customAnswer = customAnswer
    }
}

/// RN's answer rules for pending questions (`userInputDraft.ts:43-205`), ported rule for rule.
public enum ThreadUserInputDraft {
    /// RN `appendAnswerToDraft` (`userInputDraft.ts:20-32`): a trimmed answer joins the draft after a blank line.
    static func appendingAnswer(_ answer: String?, to draft: String) -> String {
        let appended = answer?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !appended.isEmpty else { return draft }
        if draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return appended }
        var head = draft
        while let last = head.last, last.isWhitespace { head.removeLast() }
        return head + "\n\n" + appended
    }

    private static func trimmed(_ value: String) -> String? {
        let text = value.trimmingCharacters(in: .whitespacesAndNewlines)
        return text.isEmpty ? nil : text
    }

    /// An option value stays exact; only an option without a value matches by its trimmed label (`:43-56`).
    static func resolveOptionValue(_ question: ThreadUserInputQuestion, _ value: String) -> String? {
        if question.options.contains(where: { $0.value == value }) { return value }
        guard let label = trimmed(value) else { return nil }
        return question.options.contains(where: { $0.value == nil && $0.label.trimmingCharacters(in: .whitespacesAndNewlines) == label })
            ? label : nil
    }

    /// The draft's selections that name an offered option, deduplicated, in selection order (`:59-75`).
    static func normalizedSelections(_ question: ThreadUserInputQuestion, _ values: [String]) -> [String] {
        var seen = Set<String>()
        return values.compactMap { resolveOptionValue(question, $0) }.filter { seen.insert($0).inserted }
    }

    /// The answer to submit for one question, or nil while it is unanswered (`:78-106`).
    /// A question with an initial answer sends the field exactly as edited, an emptied field as "".
    public static func answer(for question: ThreadUserInputQuestion, draft: ThreadUserInputDraftAnswer?) -> ThreadUserInputAnswer? {
        let custom: String?
        if !question.allowCustomAnswer {
            custom = nil
        } else if question.initialAnswer != nil {
            custom = draft?.customAnswer
        } else {
            custom = draft.flatMap { trimmed($0.customAnswer) }
        }
        if let custom, !custom.isEmpty { return .text(custom) }
        let selections = normalizedSelections(question, draft?.selectedOptionValues ?? [])
        if question.multiSelect { return selections.isEmpty ? custom.map(ThreadUserInputAnswer.text) : .choices(selections) }
        return selections.first.map(ThreadUserInputAnswer.text) ?? custom.map(ThreadUserInputAnswer.text)
    }

    /// Typed text clears the picked options; a question that takes only offered options keeps its draft (`:109-127`).
    public static func settingCustomAnswer(
        _ text: String, for question: ThreadUserInputQuestion, draft: ThreadUserInputDraftAnswer?
    ) -> ThreadUserInputDraftAnswer {
        guard question.allowCustomAnswer else { return draft ?? ThreadUserInputDraftAnswer() }
        let kept = question.initialAnswer == nil && trimmed(text) == nil
            ? normalizedSelections(question, draft?.selectedOptionValues ?? []) : []
        return ThreadUserInputDraftAnswer(selectedOptionValues: kept, customAnswer: text)
    }

    /// Drafts with each untouched question that takes typed text filled with its initial answer
    /// (RN `seedUserInputDraftAnswers`, `userInputDraft.ts:208-220`; `use-selected-thread-requests.ts:245-257`).
    public static func seeded(
        _ questions: [ThreadUserInputQuestion], drafts: [String: ThreadUserInputDraftAnswer]
    ) -> [String: ThreadUserInputDraftAnswer] {
        var result = drafts
        for question in questions where question.allowCustomAnswer && result[question.id] == nil {
            if let initial = question.initialAnswer { result[question.id] = ThreadUserInputDraftAnswer(customAnswer: initial) }
        }
        return result
    }

    /// Typed text hides the option ticks (`:129-145`).
    public static func isSelected(_ optionValue: String, in question: ThreadUserInputQuestion, draft: ThreadUserInputDraftAnswer?) -> Bool {
        if question.allowCustomAnswer, draft.flatMap({ trimmed($0.customAnswer) }) != nil { return false }
        guard let resolved = resolveOptionValue(question, optionValue) else { return false }
        return normalizedSelections(question, draft?.selectedOptionValues ?? []).contains(resolved)
    }

    /// A tap on an option: multi-select toggles it, single choice selects it (a second tap keeps it); both clear
    /// typed text. An unknown option changes nothing (`:148-178`).
    public static func toggling(
        _ optionValue: String, in question: ThreadUserInputQuestion, draft: ThreadUserInputDraftAnswer?
    ) -> ThreadUserInputDraftAnswer {
        guard let resolved = resolveOptionValue(question, optionValue) else { return draft ?? ThreadUserInputDraftAnswer() }
        guard question.multiSelect else { return ThreadUserInputDraftAnswer(selectedOptionValues: [resolved]) }
        let current = normalizedSelections(question, draft?.selectedOptionValues ?? [])
        let next = current.contains(resolved) ? current.filter { $0 != resolved } : current + [resolved]
        return ThreadUserInputDraftAnswer(selectedOptionValues: next)
    }

    /// The answers to submit keyed by question id, or nil while a required question has none. An optional question
    /// left blank gets no entry (`:185-205`).
    public static func answers(
        for questions: [ThreadUserInputQuestion], drafts: [String: ThreadUserInputDraftAnswer]
    ) -> [String: ThreadUserInputAnswer]? {
        var result: [String: ThreadUserInputAnswer] = [:]
        for question in questions {
            guard let answer = answer(for: question, draft: drafts[question.id]) else {
                if !question.required { continue }
                return nil
            }
            result[question.id] = answer
        }
        return result
    }

    /// The answered line a closed request shows: each answer in question order, choices by their labels.
    public static func summary(of answers: [String: ThreadUserInputAnswer], questions: [ThreadUserInputQuestion]) -> String {
        questions.compactMap { question -> String? in
            func label(_ value: String) -> String {
                question.options.first { $0.submitValue == value }?.label ?? value
            }
            switch answers[question.id] {
            case .text(let value)?: return label(value)
            case .choices(let values)?: return values.map(label).joined(separator: ", ")
            case nil: return nil
            }
        }.joined(separator: "; ")
    }
}
