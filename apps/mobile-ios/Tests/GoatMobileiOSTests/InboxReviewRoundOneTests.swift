import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Review round 1 fixes for the Inbox tab.
@MainActor
final class InboxReviewRoundOneTests: XCTestCase {
    private func question(_ id: String, questionID: String) -> InboxDecisionItem {
        InboxDecisionItem(
            id: id, threadID: "thr-" + id, kind: .userInput, title: "Pick", summary: "", sourceLabel: "mac-studio",
            ageLabel: "now", requiresBiometricApproval: false, machineID: "mac-studio",
            questions: [InboxQuestion(id: questionID, header: "Layout", question: "Pick one",
                                      options: [InboxQuestionOption(label: "A"), InboxQuestionOption(label: "B")])]
        )
    }

    private func secret(_ id: String, kind: InboxSecretRequestKind) -> InboxDecisionItem {
        InboxDecisionItem(
            id: id, threadID: "thr-" + id, kind: .secret, title: "token", summary: "", sourceLabel: "mac-studio",
            ageLabel: "now", requiresBiometricApproval: false, machineID: "mac-studio",
            secret: InboxSecretRequest(label: "token", reason: "", requestKind: kind)
        )
    }

    /// Two requests that reuse a question id keep separate drafts (PendingUserInputBody.tsx:123-125).
    func testQuestionDraftsAreScopedPerRequest() async {
        let model = InboxViewModel(scheduler: ManualInboxUndoScheduler())
        let first = question("q1", questionID: "layout")
        let second = question("q2", questionID: "layout")
        model.questionSelections[InboxViewModel.draftKey(itemID: first.id, questionID: "layout")] = ["A"]
        var sent: [String: [InboxUserInputAnswer]] = [:]
        var routes = InboxRoutes.workspaceDefault(WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview))
        routes.answerUserInput = { itemID, answers in sent[itemID] = answers }

        let secondSent = await model.submitAnswers(item: second, routes: routes)
        XCTAssertFalse(secondSent, "The second request has no answer of its own")
        XCTAssertNil(sent["q2"])

        let firstSent = await model.submitAnswers(item: first, routes: routes)
        XCTAssertTrue(firstSent)
        XCTAssertEqual(sent["q1"]?.first?.selectedLabels, ["A"])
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

    /// Focus walks the whole queue: with two requests, total is 2 and Next shows even when a filter
    /// matches only one (InboxTabScreen.tsx:1086-1088,1209-1215).
    func testFocusCountsTheWholeQueue() {
        let model = InboxViewModel(scheduler: ManualInboxUndoScheduler())
        let queue = [question("q1", questionID: "a"), secret("s1", kind: .value)]
        model.kindFilter = .userInput
        let focus = model.focusedItem(in: queue)
        XCTAssertEqual(focus?.total, 2)
        XCTAssertEqual(focus?.position, 1)
        XCTAssertTrue(inboxFocusShowsNext(position: focus?.position ?? 0, queueCount: focus?.total ?? 0))
        model.advanceFocus(in: queue)
        XCTAssertEqual(model.focusedItem(in: queue)?.item.id, "s1")
    }

    /// RN `inboxVisible`: switching tabs or pushing a screen on a phone hides the inbox (and flushes staged decisions).
    func testInboxVisibilityRule() {
        XCTAssertTrue(inboxIsOnScreen(activeSlotIsInbox: true, pushedRouteCount: 0, presentationCount: 0, usesColumns: false))
        XCTAssertFalse(inboxIsOnScreen(activeSlotIsInbox: false, pushedRouteCount: 0, presentationCount: 0, usesColumns: false))
        XCTAssertFalse(inboxIsOnScreen(activeSlotIsInbox: true, pushedRouteCount: 1, presentationCount: 0, usesColumns: false))
        XCTAssertTrue(inboxIsOnScreen(activeSlotIsInbox: true, pushedRouteCount: 1, presentationCount: 0, usesColumns: true))
        XCTAssertFalse(inboxIsOnScreen(activeSlotIsInbox: true, pushedRouteCount: 0, presentationCount: 1, usesColumns: true))
    }

    /// Inbox approvals have no biometric prompt (audit U2-26, coordinator ruling 2026-12-19): RN asks for Face ID only
    /// in the QR approval sheet, so Allow session resolves through the workspace even with a fail-closed authorizer.
    func testAllowSessionResolvesThroughWorkspaceWithoutBiometricPrompt() async throws {
        let client = PreviewGoatCoreClient()
        let workspace = WorkspaceViewModel(
            client: client,
            identity: .preview,
            biometricAuthorizer: FailClosedBiometricAuthorizer()
        )
        await workspace.refresh()
        let protected = try XCTUnwrap(workspace.snapshot?.inboxItems.first { $0.requiresBiometricApproval })
        await workspace.resolveDecision(id: protected.id, action: .approveForSession)
        let after = try await client.loadWorkspaceSnapshot()
        XCTAssertFalse(after.inboxItems.contains { $0.id == protected.id }, "Allow session resolves without a biometric prompt")
    }
}
