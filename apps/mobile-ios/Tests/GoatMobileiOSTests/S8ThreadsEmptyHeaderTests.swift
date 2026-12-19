import XCTest
@testable import GoatMobileiOSCore

/// Keeper finding: the Threads list must never draw an empty "Threads" section header.
@MainActor
final class S8ThreadsEmptyHeaderTests: XCTestCase {
    private func row(_ id: String, status: ThreadListStatus = .ready) -> ThreadListRowModel {
        ThreadListRowModel(
            thread: ThreadSummary(
                id: id, title: "Thread \(id)", projectName: "goat", machineName: "mac-studio",
                previewText: "", runState: status.runState, unreadCount: 0, isPinned: false,
                machineID: "mac-studio", status: status
            ),
            lifecycle: ThreadListLifecycle(),
            variant: .card,
            snoozed: false,
            pinned: false,
            canMoveUp: false,
            canMoveDown: false
        )
    }

    private func draft(_ id: String) -> NewTaskPendingDraft {
        NewTaskPendingDraft(
            draftId: id, environmentId: "mac-studio", projectId: "proj-goat",
            title: "Draft \(id)", branch: "main", updatedAt: Date(timeIntervalSince1970: 100)
        )
    }

    /// Priority + Unsent with no active thread rows must not draw an empty "Threads" section header above "Unsent".
    func testPriorityAndUnsentWithoutActiveRowsDrawsNoEmptyThreadsHeader() {
        let items: [ThreadListItem] = [
            .priorityHeader(count: 1),
            .row(row("p1", status: .working)),
            .shelfHeader(.settled, count: 2, expanded: false),
        ]
        let display = ThreadsListDisplayItems.build(items: items, pending: [draft("d1")])
        XCTAssertFalse(
            display.contains(.threadsDivider),
            "Priority + Unsent with no active threads must not emit an empty Threads header: \(display.map(\.id))"
        )
        XCTAssertEqual(display.map(\.id), [
            "priority-header",
            "row:p1",
            "unsent-header",
            "pending:draft-task:d1",
            "shelf:Settled",
        ])
    }

    /// Priority + Unsent + Active places "Threads" directly above the active thread rows, never empty above "Unsent".
    func testPriorityUnsentAndActivePlacesThreadsDirectlyAboveActiveRows() {
        let items: [ThreadListItem] = [
            .priorityHeader(count: 1),
            .row(row("p1", status: .working)),
            .threadsDivider,
            .row(row("a1")),
        ]
        let display = ThreadsListDisplayItems.build(items: items, pending: [draft("d1")])
        XCTAssertEqual(display.map(\.id), [
            "priority-header",
            "row:p1",
            "unsent-header",
            "pending:draft-task:d1",
            "threads-divider",
            "row:a1",
        ])
        if case .pending(_, let showTrailingDivider) = display[3] {
            XCTAssertFalse(showTrailingDivider, "no trailing hairline directly above the Threads section header")
        } else {
            XCTFail("expected pending row before threads-divider")
        }
    }

    /// A dangling `.threadsDivider` with no active rows or a zero-count `.priorityHeader` never renders an empty header.
    func testDanglingThreadsDividerAndZeroPriorityHeaderAreStripped() {
        let danglingDivider: [ThreadListItem] = [
            .priorityHeader(count: 1),
            .row(row("p1", status: .working)),
            .threadsDivider,
        ]
        let stripped = ThreadsListDisplayItems.build(items: danglingDivider, pending: [])
        XCTAssertFalse(stripped.contains(.threadsDivider), "a dangling threadsDivider with no active rows is never drawn")

        let zeroPriority: [ThreadListItem] = [
            .priorityHeader(count: 0),
            .shelfHeader(.settled, count: 2, expanded: false),
        ]
        let noEmptyPriority = ThreadsListDisplayItems.build(items: zeroPriority, pending: [draft("d1")])
        XCTAssertFalse(noEmptyPriority.contains(.threadsDivider))
        XCTAssertFalse(noEmptyPriority.contains { if case .priorityHeader = $0 { return true } else { return false } })
    }

    /// Only Unsent rows, everything filtered out, and No Priority + Unsent + Active draw no "Threads" header.
    func testOnlyUnsentFilteredEmptyAndNoPriorityDrawNoThreadsHeader() {
        let onlyUnsent = ThreadsListDisplayItems.build(items: [], pending: [draft("d1")])
        XCTAssertEqual(onlyUnsent.map(\.id), ["unsent-header", "pending:draft-task:d1"])

        let emptyFiltered = ThreadsListDisplayItems.build(items: [], pending: [])
        XCTAssertTrue(emptyFiltered.isEmpty)

        let unsentAboveActive = ThreadsListDisplayItems.build(items: [.row(row("a1"))], pending: [draft("d1")])
        XCTAssertEqual(unsentAboveActive.map(\.id), ["unsent-header", "pending:draft-task:d1", "row:a1"])
        if case .pending(_, let showTrailingDivider) = unsentAboveActive[1] {
            XCTAssertTrue(showTrailingDivider, "trailing divider separates the last Unsent row from a following active row")
        } else {
            XCTFail("expected pending row before active row")
        }
    }
}
