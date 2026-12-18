import Foundation
import XCTest
@testable import GoatMobileiOSCore

private struct TestBiometricAuthorizer: BiometricApprovalAuthorizer {
    let outcome: BiometricAuthorizationOutcome
    func authorizeApproval(reason: String) async -> BiometricAuthorizationOutcome { outcome }
}

final class InboxPriorityTests: XCTestCase {
    @MainActor
    func testPriorityBucketsBadgeSyncAndReverseSnoozeUnsnooze() async {
        let client = PreviewGoatCoreClient()
        let workspace = WorkspaceViewModel(
            client: client,
            identity: .preview,
            biometricAuthorizer: TestBiometricAuthorizer(outcome: .authorized)
        )
        let inboxVM = InboxViewModel()

        await workspace.refresh()
        guard let initialSnapshot = workspace.snapshot else {
            return XCTFail("Expected loaded snapshot")
        }

        let sections = inboxVM.sections(from: initialSnapshot.inboxItems)
        XCTAssertEqual(sections.map(\.bucket), [.needsYou, .running, .unreadDone, .snoozed])

        // Tab badge strictly equals Needs You count (2), NOT total items (5)
        XCTAssertEqual(workspace.needsYouCount, 2)
        XCTAssertEqual(initialSnapshot.inboxItems.count, 5)
        XCTAssertTrue(WorkspaceTab.inbox.showsAttentionDot(needsYouCount: workspace.needsYouCount))

        // Snooze -> moves to Snoozed and decrements needsYouCount (2 -> 1)
        let didSnooze = await inboxVM.snooze(itemID: "dec-1", durationLabel: "2h", using: client)
        XCTAssertTrue(didSnooze)
        await workspace.refresh()
        XCTAssertEqual(workspace.needsYouCount, 1)
        let snoozedItem = workspace.snapshot?.inboxItems.first(where: { $0.id == "dec-1" })
        XCTAssertEqual(snoozedItem?.bucket, .snoozed)
        XCTAssertEqual(snoozedItem?.snoozeUntilLabel, "Snoozed (2h)")

        // Unsnooze reverse state -> restores to Needs You and restores needsYouCount (1 -> 2)
        let didUnsnooze = await inboxVM.unsnooze(itemID: "dec-1", using: client)
        XCTAssertTrue(didUnsnooze)
        await workspace.refresh()
        XCTAssertEqual(workspace.needsYouCount, 2)
        let restoredItem = workspace.snapshot?.inboxItems.first(where: { $0.id == "dec-1" })
        XCTAssertEqual(restoredItem?.bucket, .needsYou)
        XCTAssertNil(restoredItem?.snoozeUntilLabel)
    }

    @MainActor
    func testBiometricProtectedApprovalEnforcesCancellationDenialAndFailClosed() async {
        let client = PreviewGoatCoreClient()
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        let inboxVM = InboxViewModel()

        await workspace.refresh()
        guard let protectedItem = workspace.snapshot?.inboxItems.first(where: { $0.id == "dec-1" }) else {
            return XCTFail("Missing biometric-protected dec-1")
        }
        XCTAssertTrue(protectedItem.requiresBiometricApproval)

        // Fail-closed default blocks approval
        let failClosedResult = await inboxVM.resolve(item: protectedItem, action: .approve, using: client)
        XCTAssertFalse(failClosedResult)
        XCTAssertNotNil(inboxVM.actionErrorMessage)

        // Biometric cancellation blocks approval
        let cancelledResult = await inboxVM.resolve(
            item: protectedItem,
            action: .approve,
            using: client,
            authorizer: TestBiometricAuthorizer(outcome: .cancelled)
        )
        XCTAssertFalse(cancelledResult)
        XCTAssertEqual(inboxVM.actionErrorMessage, "Biometric approval cancelled.")

        // Biometric denial blocks approval
        let deniedResult = await inboxVM.resolve(
            item: protectedItem,
            action: .approve,
            using: client,
            authorizer: TestBiometricAuthorizer(outcome: .denied("Face ID did not match."))
        )
        XCTAssertFalse(deniedResult)
        XCTAssertEqual(inboxVM.actionErrorMessage, "Face ID did not match.")

        // Decision MUST still remain unresolved
        await workspace.refresh()
        XCTAssertEqual(workspace.needsYouCount, 2)

        // Verified biometric authorization allows approval
        let authorizedResult = await inboxVM.resolve(
            item: protectedItem,
            action: .approve,
            using: client,
            authorizer: TestBiometricAuthorizer(outcome: .authorized)
        )
        XCTAssertTrue(authorizedResult)
        await workspace.refresh()
        XCTAssertEqual(workspace.needsYouCount, 1)
    }

    @MainActor
    func testInlineAnswerMarkReadAndMarkAllRead() async {
        let client = PreviewGoatCoreClient()
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        let inboxVM = InboxViewModel()

        await workspace.refresh()
        inboxVM.setDraftAnswer("Grouped by project", for: "dec-ask-2")
        let answered = await inboxVM.submitAnswer(itemID: "dec-ask-2", using: client)
        XCTAssertTrue(answered)
        XCTAssertEqual(inboxVM.draftAnswer(for: "dec-ask-2"), "")
        await workspace.refresh()
        XCTAssertEqual(workspace.needsYouCount, 1)

        // Mark read removes Unread Done item
        let markedRead = await inboxVM.markRead(itemID: "dec-done-4", using: client)
        XCTAssertTrue(markedRead)
        await workspace.refresh()
        XCTAssertFalse(workspace.snapshot?.inboxItems.contains(where: { $0.id == "dec-done-4" }) ?? true)

        // Mark all read clears remaining unread flags
        let markedAll = await inboxVM.markAllRead(using: client)
        XCTAssertTrue(markedAll)
        await workspace.refresh()
        XCTAssertEqual(inboxVM.unreadCount(in: workspace.snapshot?.inboxItems ?? []), 0)
    }
}
