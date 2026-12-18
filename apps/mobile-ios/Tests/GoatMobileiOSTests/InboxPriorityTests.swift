import Foundation
import XCTest
@testable import GoatMobileiOSCore

final class InboxPriorityTests: XCTestCase {
    @MainActor
    func testPriorityBucketsBadgeSyncAndReverseSnoozeUnsnooze() async {
        let client = PreviewGoatCoreClient()
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        let inboxVM = InboxViewModel()

        await workspace.refresh()
        guard let initialSnapshot = workspace.snapshot else {
            return XCTFail("Expected loaded snapshot")
        }

        // Exact GOAT 1 priority bucket ordering
        let sections = inboxVM.sections(from: initialSnapshot.inboxItems)
        XCTAssertEqual(sections.map(\.bucket), [.needsYou, .running, .unreadDone, .snoozed])

        // Tab badge strictly equals Needs You count (2), NOT total items (5)
        XCTAssertEqual(workspace.needsYouCount, 2)
        XCTAssertEqual(initialSnapshot.inboxItems.count, 5)
        XCTAssertTrue(WorkspaceTab.inbox.showsAttentionDot(needsYouCount: workspace.needsYouCount))

        // Snooze a Needs You item -> moves to Snoozed and decrements needsYouCount (2 -> 1)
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
    func testInlineApproveAnswerMarkReadAndMarkAllRead() async {
        let client = PreviewGoatCoreClient()
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        let inboxVM = InboxViewModel()

        await workspace.refresh()
        XCTAssertEqual(workspace.needsYouCount, 2)

        // Inline approve resolves dec-1
        let approved = await inboxVM.resolve(itemID: "dec-1", action: .approve, using: client)
        XCTAssertTrue(approved)
        await workspace.refresh()
        XCTAssertEqual(workspace.needsYouCount, 1)

        // Inline answer resolves dec-ask-2 and clears draft
        inboxVM.setDraftAnswer("Grouped by project", for: "dec-ask-2")
        let answered = await inboxVM.submitAnswer(itemID: "dec-ask-2", using: client)
        XCTAssertTrue(answered)
        XCTAssertEqual(inboxVM.draftAnswer(for: "dec-ask-2"), "")
        await workspace.refresh()
        XCTAssertEqual(workspace.needsYouCount, 0)
        XCTAssertFalse(WorkspaceTab.inbox.showsAttentionDot(needsYouCount: workspace.needsYouCount))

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
