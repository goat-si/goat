import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// RN `InboxTabScreen.tsx` parity. These assertions describe the screen, not the old priority buckets.
@MainActor
final class InboxTabParityTests: XCTestCase {
    func testKindChipsLabelsOrderCountsAndHiddenAtZero() {
        let items = [
            approval(id: "a1"),
            approval(id: "a2"),
            question(id: "q1"),
            handoff(id: "h1"),
        ]
        XCTAssertEqual(
            inboxKindChips(in: items).map { "\($0.label) \($0.count)" },
            ["All 4", "Approvals 2", "Questions 1", "Handoffs 1"]
        )
        XCTAssertEqual(
            inboxKindChips(in: items).map(\.id),
            ["all", "approval", "userInput", "handoff"]
        )
    }

    func testFilterStripVisibility() {
        XCTAssertFalse(inboxFilterStripVisible(queueCount: 1, machineCount: 1))
        XCTAssertTrue(inboxFilterStripVisible(queueCount: 2, machineCount: 1))
        XCTAssertTrue(inboxFilterStripVisible(queueCount: 1, machineCount: 2))
        XCTAssertFalse(inboxFilterStripVisible(queueCount: 0, machineCount: 3))
    }

    func testGroupingPerMachineInQueueOrderAndMachineFilter() {
        let machines = [machine("mac-studio"), machine("macbookpro2")]
        let items = [
            approval(id: "a", machineID: "mac-studio"),
            approval(id: "b", machineID: "macbookpro2"),
            question(id: "c", machineID: "mac-studio"),
        ]
        let groups = inboxMachineGroups(items: items, machines: machines)
        XCTAssertEqual(groups.map(\.id), ["mac-studio", "macbookpro2"])
        XCTAssertEqual(groups.map(\.label), ["mac-studio", "macbookpro2"])
        XCTAssertEqual(groups.map { $0.items.map(\.id) }, [["a", "c"], ["b"]])

        let filtered = inboxFilteredQueue(
            items: items,
            machines: machines,
            machineID: "macbookpro2",
            kindID: "all"
        )
        XCTAssertEqual(filtered.map(\.id), ["b"])
    }

    func testSingleOpenAccordion() {
        let accordion = InboxAccordion()
        accordion.toggle("a")
        XCTAssertEqual(accordion.expandedID, "a")
        accordion.toggle("b")
        XCTAssertEqual(accordion.expandedID, "b")
        accordion.toggle("b")
        XCTAssertNil(accordion.expandedID)
    }

    func testActionLabelsByKind() {
        XCTAssertEqual(
            inboxActionLabels(for: approval(id: "a")),
            ["Allow once", "Allow session", "Decline"]
        )
        XCTAssertEqual(inboxActionLabels(for: question(id: "q")), ["Submit answers"])
        XCTAssertEqual(inboxActionLabels(for: decisionItem(id: "d")), ["Submit decision"])
        XCTAssertEqual(inboxActionLabels(for: secret(id: "s")), ["Save securely", "Decline"])
        XCTAssertEqual(inboxActionLabels(for: handoff(id: "h")), ["Review request", "Decline"])
        XCTAssertEqual(
            inboxActionLabels(for: handoff(id: "h2", canCancel: true)),
            ["Review request", "Decline", "Cancel request"]
        )
    }

    func testRowTitlesAndKindLabels() {
        let named = approval(id: "a", appName: "git push", detail: "origin main")
        XCTAssertEqual(inboxItemTitle(named), "git push")
        let detailed = approval(id: "b", detail: "origin main")
        XCTAssertEqual(inboxItemTitle(detailed), "origin main")
        XCTAssertEqual(inboxItemTitle(approval(id: "c")), "Approval needed")
        XCTAssertEqual(inboxItemTitle(question(id: "q", question: "Which layout?")), "Which layout?")
        XCTAssertEqual(inboxItemTitle(question(id: "q2")), "Question waiting")
        XCTAssertEqual(inboxItemTitle(decisionItem(id: "d", title: "Ship it")), "Ship it")
        XCTAssertEqual(inboxItemTitle(secret(id: "s", label: "npm token")), "npm token")
        XCTAssertEqual(inboxItemTitle(handoff(id: "h", title: "Open the browser")), "Open the browser")

        XCTAssertEqual(inboxKindLabel(for: approval(id: "a")), "Approval")
        XCTAssertEqual(inboxKindLabel(for: question(id: "q")), "Question")
        XCTAssertEqual(inboxKindLabel(for: decisionItem(id: "d")), "Decision")
        XCTAssertEqual(inboxKindLabel(for: secret(id: "s")), "Secret")
        XCTAssertEqual(inboxKindLabel(for: handoff(id: "h")), "Handoff")
        XCTAssertEqual(inboxKindLabel(for: handoff(id: "hd", target: .desktop)), "Desktop handoff")
    }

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

    func testCountLineEmptyStateAndModeSwitch() {
        XCTAssertEqual(inboxCountLine(isPartial: true, queueCount: 3, waitingCount: 2), "3 loaded")
        XCTAssertEqual(inboxCountLine(isPartial: false, queueCount: 3, waitingCount: 2), "2 need you")
        XCTAssertEqual(inboxCountLine(isPartial: false, queueCount: 3, waitingCount: 0), "3 with agents")
        XCTAssertNil(inboxCountLine(isPartial: false, queueCount: 0, waitingCount: 0))
        XCTAssertNil(inboxCountLine(isPartial: true, queueCount: 0, waitingCount: 0))
        XCTAssertEqual(InboxEmptyCopy.title, "Nothing needs you")
        XCTAssertEqual(
            InboxEmptyCopy.detail,
            "Approvals, questions and sign-in codes from every machine land here."
        )
        XCTAssertFalse(inboxShowsModeSwitch(queueCount: 0))
        XCTAssertTrue(inboxShowsModeSwitch(queueCount: 1))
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

    func testFocusCheckingLabelAndNextRule() {
        XCTAssertEqual(inboxFocusStatusLabel(position: 0, total: 3), "Checking…")
        XCTAssertEqual(inboxFocusStatusLabel(position: 2, total: 3), "2 of 3")
        XCTAssertTrue(inboxFocusShowsNext(position: 0, queueCount: 1))
        XCTAssertTrue(inboxFocusShowsNext(position: 1, queueCount: 2))
        XCTAssertFalse(inboxFocusShowsNext(position: 1, queueCount: 1))
        XCTAssertFalse(inboxFocusShowsNext(position: 0, queueCount: 0))
    }

    func testSourceGuardForbidsFabricatedInboxControls() throws {
        let inbox = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Inbox", isDirectory: true)
        let files = try FileManager.default.contentsOfDirectory(at: inbox, includingPropertiesForKeys: nil)
            .filter { $0.pathExtension == "swift" }
            .sorted { $0.lastPathComponent < $1.lastPathComponent }
        XCTAssertFalse(files.isEmpty)
        let source = try files.map { try String(contentsOf: $0, encoding: .utf8) }.joined(separator: "\n")
        let lowered = source.lowercased()
        let banned = [
            "snooze" + "InboxItem",
            "unsnooze" + "InboxItem",
            "mark" + "InboxItemRead",
            "mark" + "AllInboxRead",
        ]
        for name in banned {
            XCTAssertFalse(source.contains(name), name)
        }
        XCTAssertFalse(source.contains(".refreshable"))
        XCTAssertFalse(source.contains("Decision History"))
        XCTAssertFalse(source.contains("All caught up"))
        XCTAssertFalse(lowered.contains("faceid"))
        XCTAssertFalse(lowered.contains("face id"))
    }

    private func flushMain() async {
        await Task.yield()
    }

    private func machine(_ id: String) -> MachineSummary {
        MachineSummary(
            id: id,
            name: id,
            transportLabel: "Local",
            status: .online,
            activeThreadCount: 0
        )
    }

    private func approval(
        id: String,
        machineID: String? = "mac-studio",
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

    private func question(id: String, machineID: String? = "mac-studio", question text: String? = nil) -> InboxDecisionItem {
        item(
            id: id,
            kind: .userInput,
            machineID: machineID,
            questions: text.map {
                [InboxQuestion(id: "\(id)-q", question: $0)]
            } ?? []
        )
    }

    private func decisionItem(id: String, title: String = "Pick one") -> InboxDecisionItem {
        item(
            id: id,
            kind: .decision,
            decision: InboxDurableDecision(
                title: title,
                options: [InboxDecisionOption(id: "yes", label: "Yes")]
            )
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
        machineID: String? = "mac-studio",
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
            sourceLabel: machineID ?? "mac-studio",
            ageLabel: "1m",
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
