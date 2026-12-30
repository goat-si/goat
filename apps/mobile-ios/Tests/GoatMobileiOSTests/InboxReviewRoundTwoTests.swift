import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Review round 2 fixes for the Inbox tab.
@MainActor
final class InboxReviewRoundTwoTests: XCTestCase {
    private func item(_ id: String, kind: InboxDecisionKind, secretKind: InboxSecretRequestKind = .value) -> InboxDecisionItem {
        InboxDecisionItem(
            id: id, threadID: "thr-" + id, kind: kind, title: id, summary: "", requiresBiometricApproval: false, machineID: "mac-studio",
            secret: kind == .secret ? InboxSecretRequest(label: id, reason: "", requestKind: secretKind) : nil
        )
    }

    /// Closing a secret row drops what was typed (RN unmounts the card with the row).
    func testCollapsingSecretRowClearsItsDrafts() {
        let model = InboxViewModel(scheduler: ManualInboxUndoScheduler())
        let secret = item("s1", kind: .secret, secretKind: .login)
        model.toggleRow(secret.id)
        model.secretUsernames[secret.id] = "jun"
        model.secretPasswords[secret.id] = "hunter2"
        model.toggleRow(secret.id)
        XCTAssertNil(model.secretPasswords[secret.id])
        XCTAssertNil(model.secretUsernames[secret.id])

        model.toggleRow(secret.id)
        model.secretPasswords[secret.id] = "hunter2"
        model.toggleRow("other")
        XCTAssertNil(model.secretPasswords[secret.id], "Opening another row closes this one and drops its secret")
    }

    /// Hiding the inbox drops every secret draft and commits staged decisions (InboxTabScreen.tsx:392-404,507-525).
    func testHidingInboxClearsSecretsAndFlushes() async {
        let scheduler = ManualInboxUndoScheduler()
        let model = InboxViewModel(scheduler: scheduler)
        let approval = item("a1", kind: .approval)
        var commits = 0
        model.staged.stage(item: approval, action: .approve, queue: [approval]) { _, _ in commits += 1 }
        model.secretValues["s1"] = "npm_abc"
        model.secretCardFields["s2"] = ["cvc": "123"]
        await model.inboxHidden()
        XCTAssertTrue(model.secretValues.isEmpty)
        XCTAssertTrue(model.secretCardFields.isEmpty)
        XCTAssertEqual(commits, 1)
        await scheduler.fireAll()
        XCTAssertEqual(commits, 1, "A flushed decision never commits twice")
    }
}
