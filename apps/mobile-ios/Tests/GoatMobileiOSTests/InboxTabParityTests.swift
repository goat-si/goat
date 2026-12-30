import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// RN `InboxTabScreen.tsx` parity. These assertions describe the screen, not the old priority buckets.
@MainActor
final class InboxTabParityTests: XCTestCase {

    func testStagedAllowOnceFiresOneApproveAndExpandsNext() async {
        let scheduler = ManualInboxUndoScheduler()
        let staged = InboxStagedApprovals(scheduler: scheduler)
        let first = approval(id: "a")
        let second = approval(id: "b")
        var calls: [InboxDecisionAction] = []
        staged.stage(item: first, action: .approve, queue: [first, second]) { _, action in
            calls.append(action)
        }
        XCTAssertEqual(staged.undoLabels["a"], "Approved · Undo")
        XCTAssertEqual(staged.expandedID, "b")
        XCTAssertEqual(calls, [])
        await scheduler.fireAll()
        await flushMain()
        XCTAssertEqual(calls, [.approve])
    }

    func testUndoThenFireMakesZeroCallsAndRestoresRow() async {
        let scheduler = ManualInboxUndoScheduler()
        let staged = InboxStagedApprovals(scheduler: scheduler)
        let first = approval(id: "a")
        let second = approval(id: "b")
        var calls: [InboxDecisionAction] = []
        staged.stage(item: first, action: .approve, queue: [first, second]) { _, action in
            calls.append(action)
        }
        staged.undo(itemID: "a")
        XCTAssertNil(staged.undoLabels["a"])
        XCTAssertEqual(staged.expandedID, "a")
        await scheduler.fireAll()
        await flushMain()
        XCTAssertEqual(calls, [])
    }

    func testDeclineAndAllowSessionMapToDenyAndApproveForSession() async {
        let declineScheduler = ManualInboxUndoScheduler()
        let decline = InboxStagedApprovals(scheduler: declineScheduler)
        let item = approval(id: "a")
        var declineCalls: [InboxDecisionAction] = []
        decline.stage(item: item, action: .deny, queue: [item]) { _, action in
            declineCalls.append(action)
        }
        XCTAssertEqual(decline.undoLabels["a"], "Declined · Undo")
        await declineScheduler.fireAll()
        await flushMain()
        XCTAssertEqual(declineCalls, [.deny])

        let sessionScheduler = ManualInboxUndoScheduler()
        let session = InboxStagedApprovals(scheduler: sessionScheduler)
        var sessionCalls: [InboxDecisionAction] = []
        session.stage(item: item, action: .approveForSession, queue: [item]) { _, action in
            sessionCalls.append(action)
        }
        XCTAssertEqual(session.undoLabels["a"], "Approved · Undo")
        await sessionScheduler.fireAll()
        await flushMain()
        XCTAssertEqual(sessionCalls, [.approveForSession])
    }

    func testFlushThenFireCommitsExactlyOnce() async {
        let scheduler = ManualInboxUndoScheduler()
        let staged = InboxStagedApprovals(scheduler: scheduler)
        let first = approval(id: "a")
        let second = approval(id: "b")
        var calls: [(String, InboxDecisionAction)] = []
        staged.stage(item: first, action: .approve, queue: [first, second]) { id, action in
            calls.append((id, action))
        }
        staged.stage(item: second, action: .deny, queue: [first, second]) { id, action in
            calls.append((id, action))
        }
        await staged.flush()
        await flushMain()
        XCTAssertEqual(calls.map(\.0), ["a", "b"])
        XCTAssertEqual(calls.map(\.1), [.approve, .deny])
        await scheduler.fireAll()
        await flushMain()
        XCTAssertEqual(calls.count, 2)
    }

    func testNeedsYouCountIsPersonRoutedNotPriorityBucket() {
        let parent = approval(id: "parent", routedToParent: true)
        let person = approval(id: "person")
        let snapshot = WorkspaceSnapshot(
            accountInitials: "JK",
            activeMachine: nil,
            machines: [],
            bots: [],
            threads: [],
            inboxItems: [parent, person],
            librarySections: []
        )
        XCTAssertEqual(snapshot.needsYouCount, 1)
    }

    private func flushMain() async {
        await Task.yield()
    }

    private func approval(
        id: String,
        machineID: String = "mac-studio",
        routedToParent: Bool = false,
        appName: String? = nil,
        detail: String? = nil
    ) -> InboxDecisionItem {
        item(
            id: id,
            kind: .approval,
            machineID: machineID,
            routedToParent: routedToParent,
            approval: InboxApprovalRequest(detail: detail, appName: appName)
        )
    }

    private func secret(id: String, label: String = "Secret") -> InboxDecisionItem {
        item(
            id: id,
            kind: .secret,
            secret: InboxSecretRequest(label: label, reason: "Needed", requestKind: .value)
        )
    }

    private func handoff(
        id: String,
        title: String = "Handoff",
        target: InboxHandoffTarget = .other,
        canCancel: Bool = false
    ) -> InboxDecisionItem {
        item(
            id: id,
            kind: .handoff,
            handoff: InboxHandoffRequest(
                title: title,
                reason: "Needs a person",
                target: target,
                kindLabel: target == .desktop ? "Desktop" : "Handoff",
                stateLabel: "Pending",
                canCancel: canCancel
            )
        )
    }

    private func item(
        id: String,
        kind: InboxDecisionKind,
        machineID: String = "mac-studio",
        routedToParent: Bool = false,
        approval: InboxApprovalRequest? = nil,
        questions: [InboxQuestion] = [],
        decision: InboxDurableDecision? = nil,
        handoff: InboxHandoffRequest? = nil,
        secret: InboxSecretRequest? = nil
    ) -> InboxDecisionItem {
        InboxDecisionItem(
            id: id,
            threadID: "thr-\(id)",
            kind: kind,
            title: "Stored \(id)",
            summary: "Summary",
            requiresBiometricApproval: false,
            machineID: machineID,
            threadTitle: "Thread \(id)",
            routedToParent: routedToParent,
            approval: approval,
            questions: questions,
            decision: decision,
            handoff: handoff,
            secret: secret
        )
    }
}
