import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Review round 2 fixes for the Inbox tab.
@MainActor
final class InboxReviewRoundTwoTests: XCTestCase {
    private func item(_ id: String, kind: InboxDecisionKind, secretKind: InboxSecretRequestKind = .value) -> InboxDecisionItem {
        InboxDecisionItem(
            id: id, threadID: "thr-" + id, kind: kind, title: id, summary: "", sourceLabel: "mac-studio",
            ageLabel: "now", requiresBiometricApproval: false, machineID: "mac-studio",
            secret: kind == .secret ? InboxSecretRequest(label: id, reason: "", requestKind: secretKind) : nil
        )
    }

    /// RN normalizeCardDetails rejects a short number and a two-digit CVC (secretRequest.ts:16-27).
    func testCardValidationMatchesRN() {
        let valid = ["number": "4242 4242 4242 4242", "expiryMonth": "7", "expiryYear": "29", "cvc": "123", "name": "Jun"]
        XCTAssertTrue(InboxViewModel.cardIsValid(valid))
        var shortNumber = valid; shortNumber["number"] = "123"
        XCTAssertFalse(InboxViewModel.cardIsValid(shortNumber))
        var shortCVC = valid; shortCVC["cvc"] = "12"
        XCTAssertFalse(InboxViewModel.cardIsValid(shortCVC))
        var badMonth = valid; badMonth["expiryMonth"] = "13"
        XCTAssertFalse(InboxViewModel.cardIsValid(badMonth))
        var threeDigitYear = valid; threeDigitYear["expiryYear"] = "202"
        XCTAssertFalse(InboxViewModel.cardIsValid(threeDigitYear))
        var noName = valid; noName["name"] = "  "
        XCTAssertFalse(InboxViewModel.cardIsValid(noName))
        var dashed = valid; dashed["number"] = "4242-4242-4242-4242"
        XCTAssertTrue(InboxViewModel.cardIsValid(dashed))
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

    /// With a filter set, Focus shows the next request the filter matches instead of going blank, and Next skips
    /// requests the filter hides. Position and total still count the whole queue.
    func testFocusSkipsRequestsTheFiltersHide() {
        let model = InboxViewModel(scheduler: ManualInboxUndoScheduler())
        let queue = [item("a1", kind: .approval), item("q1", kind: .userInput), item("a2", kind: .approval)]
        let approvalsOnly: (InboxDecisionItem) -> Bool = { $0.kind == .approval }
        model.focusIndex = 1
        let first = model.focusedItem(in: queue, matching: approvalsOnly)
        XCTAssertEqual(first?.item.id, "a2")
        XCTAssertEqual(first?.position, 3)
        XCTAssertEqual(first?.total, 3)
        model.advanceFocus(in: queue, matching: approvalsOnly)
        XCTAssertEqual(model.focusedItem(in: queue, matching: approvalsOnly)?.item.id, "a1")
    }
}
