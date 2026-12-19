import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Review round 1 (P1): the Inbox answer draft follows RN's draft rules (userInputDraft.ts:109-181).
@MainActor
final class InboxAnswerDraftTests: XCTestCase {
    private let twins = [InboxQuestionOption(label: "Same", value: "first"), InboxQuestionOption(label: "Same", value: "second")]

    private func ask(_ question: InboxQuestion) -> InboxDecisionItem {
        InboxDecisionItem(
            id: "ask-1", threadID: "t", kind: .userInput, title: "Pick", summary: "", sourceLabel: "m", ageLabel: "now",
            requiresBiometricApproval: false, machineID: "m", questions: [question]
        )
    }

    private func payload(_ model: InboxViewModel, _ item: InboxDecisionItem) -> [String: ThreadUserInputAnswer]? {
        inboxAnswerPayload(for: item, selections: model.questionSelections, customAnswers: model.customAnswers)
    }

    /// Tapping an option clears the typed answer, so what is checked is what is sent.
    func testTappingAnOptionClearsTheTypedAnswer() {
        let question = InboxQuestion(id: "q", question: "Q", options: [InboxQuestionOption(label: "A"), InboxQuestionOption(label: "B")],
                                     allowsCustomAnswer: true)
        let item = ask(question)
        let model = InboxViewModel(scheduler: ManualInboxUndoScheduler())
        model.setCustomAnswer(itemID: item.id, question: question, text: "my own")
        model.toggleOption(itemID: item.id, question: question, option: question.options[1])
        XCTAssertEqual(payload(model, item), ["q": .text("B")])
        XCTAssertTrue(model.isOptionSelected(itemID: item.id, question: question, option: question.options[1]))
    }

    /// Typing a non-blank answer clears the selection; blank text keeps it.
    func testTypingClearsTheSelection() {
        let question = InboxQuestion(id: "q", question: "Q", options: [InboxQuestionOption(label: "A")], allowsCustomAnswer: true)
        let item = ask(question)
        let model = InboxViewModel(scheduler: ManualInboxUndoScheduler())
        model.toggleOption(itemID: item.id, question: question, option: question.options[0])
        model.setCustomAnswer(itemID: item.id, question: question, text: "  ")
        XCTAssertTrue(model.isOptionSelected(itemID: item.id, question: question, option: question.options[0]))
        model.setCustomAnswer(itemID: item.id, question: question, text: "typed")
        XCTAssertFalse(model.isOptionSelected(itemID: item.id, question: question, option: question.options[0]))
        XCTAssertEqual(payload(model, item), ["q": .text("typed")])
    }

    /// Options are told apart by the value they send, not their label.
    func testOptionsWithTheSameLabelStayDistinct() {
        let single = InboxQuestion(id: "q", question: "Q", options: twins)
        let item = ask(single)
        let model = InboxViewModel(scheduler: ManualInboxUndoScheduler())
        model.toggleOption(itemID: item.id, question: single, option: twins[1])
        XCTAssertEqual(payload(model, item), ["q": .text("second")])
        XCTAssertFalse(model.isOptionSelected(itemID: item.id, question: single, option: twins[0]))

        let multi = InboxQuestion(id: "m", question: "M", options: twins, multiSelect: true)
        let multiItem = ask(multi)
        model.toggleOption(itemID: multiItem.id, question: multi, option: twins[1])
        XCTAssertEqual(payload(model, multiItem), ["m": .choices(["second"])])
    }

    /// A single choice stays chosen when tapped again (RN sets it, it does not toggle it off).
    func testSingleChoiceStaysChosenOnASecondTap() {
        let question = InboxQuestion(id: "q", question: "Q", options: [InboxQuestionOption(label: "A")])
        let item = ask(question)
        let model = InboxViewModel(scheduler: ManualInboxUndoScheduler())
        model.toggleOption(itemID: item.id, question: question, option: question.options[0])
        model.toggleOption(itemID: item.id, question: question, option: question.options[0])
        XCTAssertEqual(payload(model, item), ["q": .text("A")])
    }
}
