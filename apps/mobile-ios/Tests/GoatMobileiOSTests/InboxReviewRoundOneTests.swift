import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Review round 1 fixes for the Inbox tab.
@MainActor
final class InboxReviewRoundOneTests: XCTestCase {
    private func question(_ id: String, questionID: String) -> InboxDecisionItem {
        InboxDecisionItem(
            id: id, threadID: "thr-" + id, kind: .userInput, title: "Pick", summary: "", requiresBiometricApproval: false, machineID: "mac-studio",
            questions: [InboxQuestion(id: questionID, header: "Layout", question: "Pick one",
                                      options: [InboxQuestionOption(label: "A"), InboxQuestionOption(label: "B")])]
        )
    }

    private func secret(_ id: String, kind: InboxSecretRequestKind) -> InboxDecisionItem {
        InboxDecisionItem(
            id: id, threadID: "thr-" + id, kind: .secret, title: "token", summary: "", requiresBiometricApproval: false, machineID: "mac-studio",
            secret: InboxSecretRequest(label: "token", reason: "", requestKind: kind)
        )
    }

    /// Two requests that reuse a question id keep separate drafts (PendingUserInputBody.tsx:123-125).
    func testQuestionDraftsAreScopedPerRequest() async {
        let model = InboxViewModel(scheduler: ManualInboxUndoScheduler())
        let first = question("q1", questionID: "layout")
        let second = question("q2", questionID: "layout")
        model.questionSelections[InboxViewModel.draftKey(itemID: first.id, questionID: "layout")] = ["A"]
        var sent: [String: [String: ThreadUserInputAnswer]] = [:]
        var routes = InboxRoutes.workspaceDefault(WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview))
        routes.answerUserInput = { itemID, answers in sent[itemID] = answers }

        let secondSent = await model.submitAnswers(item: second, routes: routes)
        XCTAssertFalse(secondSent, "The second request has no answer of its own")
        XCTAssertNil(sent["q2"])

        let firstSent = await model.submitAnswers(item: first, routes: routes)
        XCTAssertTrue(firstSent)
        XCTAssertEqual(sent["q1"], ["layout": .text("A")])
        XCTAssertNil(model.questionSelections[InboxViewModel.draftKey(itemID: first.id, questionID: "layout")],
                     "A sent answer clears its draft")
    }

    /// Save securely stays off until the reply is complete, and a sent reply clears every field.
    func testSecretSaveValidationAndClearOnSend() async {
        let model = InboxViewModel(scheduler: ManualInboxUndoScheduler())
        let value = secret("s1", kind: .value)
        let login = secret("s2", kind: .login)
        XCTAssertFalse(model.canSaveSecret(value))
        model.secretValues[value.id] = "   "
        XCTAssertFalse(model.canSaveSecret(value))
        model.secretValues[value.id] = "npm_abc"
        XCTAssertTrue(model.canSaveSecret(value))
        model.secretUsernames[login.id] = "jun"
        XCTAssertFalse(model.canSaveSecret(login), "A login needs a password too")
        model.secretPasswords[login.id] = "pw"
        XCTAssertTrue(model.canSaveSecret(login))

        var routes = InboxRoutes.workspaceDefault(WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview))
        routes.answerSecretRequest = { _, _ in }
        let sent = await model.submitSecret(item: value, routes: routes, declined: false)
        XCTAssertTrue(sent)
        XCTAssertNil(model.secretValues[value.id])
    }
}
