import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Parity pass 4: Inbox actions whose host call does not exist yet are not shown (P4S3-06..08).
@MainActor
final class InboxUnavailableActionsTests: XCTestCase {
    private var routes: InboxRoutes {
        InboxRoutes.workspaceDefault(WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview))
    }

    private func source(_ name: String) throws -> String {
        let url = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Inbox/" + name)
        return try String(contentsOf: url, encoding: .utf8)
    }

    /// P4S3-06: the answer controls follow the answer call. The app's routes now provide it
    /// (answerDecision(decisionID:answers:), #6551); routes without it show no controls and send nothing.
    func testQuestionAnswerControlsNeedTheAnswerCall() async throws {
        XCTAssertNotNil(routes.answerUserInput)
        let body = try source("InboxRowBodies.swift")
        XCTAssertTrue(body.contains("let canAnswer = routes.answerUserInput != nil"))
        var withoutCall = routes
        withoutCall.answerUserInput = nil
        let model = InboxViewModel(scheduler: ManualInboxUndoScheduler())
        let question = InboxDecisionItem(
            id: "q1", threadID: "t", kind: .userInput, title: "Pick", summary: "", sourceLabel: "m", ageLabel: "now",
            requiresBiometricApproval: false, machineID: "m",
            questions: [InboxQuestion(id: "a", header: "H", question: "Q", options: [InboxQuestionOption(label: "A")])]
        )
        model.questionSelections[InboxViewModel.draftKey(itemID: "q1", questionID: "a")] = ["A"]
        let sent = await model.submitAnswers(item: question, routes: withoutCall)
        XCTAssertFalse(sent)
        XCTAssertNil(model.itemErrors["q1"], "Nothing to send is not an error the person caused")
    }

    /// P4S3-07: no secret answer call yet, so no fields, Save securely or Decline.
    func testSecretFormNeedsTheSecretAnswerCall() async throws {
        XCTAssertNil(routes.answerSecretRequest)
        XCTAssertTrue(try source("InboxRowBodies.swift").contains("if routes.answerSecretRequest != nil {"))
        let model = InboxViewModel(scheduler: ManualInboxUndoScheduler())
        let secret = InboxDecisionItem(
            id: "s1", threadID: "t", kind: .secret, title: "token", summary: "", sourceLabel: "m", ageLabel: "now",
            requiresBiometricApproval: false, machineID: "m",
            secret: InboxSecretRequest(label: "token", reason: "", requestKind: .value)
        )
        model.secretValues["s1"] = "npm_abc"
        let sent = await model.submitSecret(item: secret, routes: routes, declined: false)
        XCTAssertFalse(sent)
    }

    /// P4S3-08: no handoff response call yet, so no Review request, Decline or Cancel request (and no
    /// "confirm below" hint pointing at them).
    func testHandoffActionsNeedTheHandoffCall() async throws {
        XCTAssertNil(routes.respondHandoff)
        XCTAssertTrue(try source("InboxRowBodies.swift").contains("if routes.respondHandoff != nil {"))
        let model = InboxViewModel(scheduler: ManualInboxUndoScheduler())
        let handoff = InboxDecisionItem(
            id: "h1", threadID: "t", kind: .handoff, title: "probe", summary: "", sourceLabel: "m", ageLabel: "now",
            requiresBiometricApproval: false, machineID: "m"
        )
        let sent = await model.respondHandoff(item: handoff, response: .review, routes: routes)
        XCTAssertFalse(sent)
    }
}
