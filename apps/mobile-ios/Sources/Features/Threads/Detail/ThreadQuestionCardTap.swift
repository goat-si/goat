import SwiftUI

/// What a tap on the open question card does (RN `PendingUserInputCard.tsx:198-202`, keyboardShouldPersistTaps
/// "handled"): a tap that no option, button or field takes closes the keyboard.
enum ThreadQuestionCardTap: Equatable {
    /// The tap landed on a custom answer's input: focus that question's field.
    case focusAnswer(questionID: String)
    case closeKeyboard
}

/// The card's tap targets in its own coordinate space, recorded as the card lays out.
@MainActor
final class ThreadQuestionCardTapTargets {
    nonisolated static let space = "thread-question-card"
    /// Each custom answer's whole input (the padded pill, RN `CustomAnswerInput` is one TextInput) by question id.
    var answerFields: [String: CGRect] = [:]

    init() {}

    /// A tap on a custom answer's pill (its field or the padding around it) focuses that field and never closes the
    /// keyboard; any other tap that reaches the card closes it.
    func resolve(_ location: CGPoint) -> ThreadQuestionCardTap {
        let hit = answerFields.keys.sorted().first { answerFields[$0]?.contains(location) == true }
        return hit.map { .focusAnswer(questionID: $0) } ?? .closeKeyboard
    }
}
