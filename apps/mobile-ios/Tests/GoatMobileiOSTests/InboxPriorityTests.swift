import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Preview inbox fixtures follow RN kinds. Person-routed items are the badge, not priority buckets.
final class InboxPriorityTests: XCTestCase {
    @MainActor
    func testPreviewInboxUsesRNKindsOnTwoMachinesAndPersonRoutedBadge() async throws {
        let client = PreviewGoatCoreClient()
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        await workspace.refresh()
        let items = workspace.snapshot?.inboxItems ?? []
        XCTAssertEqual(items.map(\.kind), [.approval, .userInput, .decision, .handoff, .secret])
        XCTAssertEqual(
            items.map(\.machineID),
            ["mac-studio", "mac-studio", "mac-studio", "macbookpro2", "macbookpro2"]
        )
        XCTAssertEqual(workspace.needsYouCount, 5)
        XCTAssertTrue(WorkspaceTab.inbox.showsAttentionDot(needsYouCount: workspace.needsYouCount))

        let scheduler = ManualInboxUndoScheduler()
        let inboxVM = InboxViewModel(scheduler: scheduler)
        guard let approval = items.first(where: { $0.id == "dec-1" }) else {
            return XCTFail("Missing dec-1")
        }
        inboxVM.stageApproval(item: approval, action: .approveForSession, queue: items, client: client) {
            await workspace.refresh()
        }
        XCTAssertEqual(inboxVM.stagedUndoLabels["dec-1"], "Approved · Undo")
        await scheduler.fireAll()
        await workspace.refresh()
        XCTAssertEqual(workspace.needsYouCount, 4)
        XCTAssertFalse(workspace.snapshot?.inboxItems.contains { $0.id == "dec-1" } ?? true)
        let detail = try await client.loadThreadDetail(threadID: "thr-keychain", machineID: "mac-studio")
        XCTAssertEqual(detail.messages.first?.inlineApproval?.resolutionLabel, "Approved")
    }

    @MainActor
    func testDurableDecisionAnswerRemovesTheInboxItem() async {
        let client = PreviewGoatCoreClient()
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        await workspace.refresh()
        let inboxVM = InboxViewModel()
        guard let decision = workspace.snapshot?.inboxItems.first(where: { $0.id == "dec-decision-3" }) else {
            return XCTFail("Missing decision")
        }
        inboxVM.decisionOptionIDs[decision.id] = "ship"
        let answered = await inboxVM.submitDecision(item: decision, using: client)
        XCTAssertTrue(answered)
        await workspace.refresh()
        XCTAssertFalse(workspace.snapshot?.inboxItems.contains { $0.id == "dec-decision-3" } ?? true)
        XCTAssertEqual(workspace.needsYouCount, 4)
    }
}
