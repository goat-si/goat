import XCTest
@testable import GoatMobileiOSCore

/// Build 27, IB-8: a row that changes its ID is removed and measured again, which flickers while tools run.
@MainActor
final class Build27WorkGroupRowTests: XCTestCase {
    private func source(_ activities: [ThreadFeedActivity], then more: [ThreadFeedSourceEntry] = [], running: Bool = true) -> ThreadFeedSource {
        let start = Date(timeIntervalSince1970: 1_000)
        return ThreadFeedSource(
            entries: [.message(ThreadFeedMessage(
                item: ThreadMessageItem(id: "ask", role: .user, authorLabel: "You", body: "Go", timestampLabel: "", isStreaming: false),
                runID: "r", createdAt: start, updatedAt: start
            ))] + activities.map(ThreadFeedSourceEntry.activity) + more,
            latestRun: ThreadFeedRun(runID: "r", status: running ? .running : .completed, startedAt: start, completedAt: running ? nil : start.addingTimeInterval(60)),
            activeWorkStartedAt: running ? start : nil
        )
    }

    private func call(_ id: String, _ lifecycle: ThreadFeedLifecycle = .completed, kind: ThreadFeedItemKind = .commandExecution) -> ThreadFeedActivity {
        ThreadFeedActivity(
            id: id, createdAt: Date(timeIntervalSince1970: 1_001), runID: "r", kind: kind, lifecycle: lifecycle, action: .command,
            label: "Ran \(id)", callText: id
        )
    }

    private func workRows(_ source: ThreadFeedSource) -> [String] {
        ThreadFeedPresenter.rows(for: source, disclosure: ThreadFeedDisclosure()).filter { row in
            switch row { case .workLog, .workToggle: true; default: false }
        }.map(\.id)
    }

    func testAWorkGroupKeepsItsRowFromTheFirstCallOn() {
        let steps = [
            source([call("1", .inProgress)]), source([call("1")]), source([call("1"), call("2", .inProgress)]), source([call("1"), call("2")]),
        ].map(workRows)
        XCTAssertEqual(steps.map(\.count), [1, 1, 1, 1])
        XCTAssertEqual(Set(steps.joined()).count, 1, "\(steps)")
    }

    /// The agent writes something and goes on with other tools: the first group is no longer the live one, and stays where it is.
    func testAWorkGroupKeepsItsRowWhenTheAgentWritesAndGoesOn() throws {
        let live = source([call("1"), call("2", .inProgress)]), before = try XCTUnwrap(workRows(live).first)
        let note = ThreadFeedSourceEntry.message(ThreadFeedMessage(
            item: ThreadMessageItem(id: "note", role: .assistant, authorLabel: "GOAT", body: "Found it", timestampLabel: "", isStreaming: false),
            runID: "r", createdAt: Date(timeIntervalSince1970: 1_002), updatedAt: Date(timeIntervalSince1970: 1_002)
        ))
        XCTAssertEqual(workRows(source([call("1"), call("2")], then: [note])), [before])
        let rows = workRows(source([call("1"), call("2")], then: [note, .activity(call("3", .inProgress))]))
        XCTAssertEqual(rows.count, 2)
        XCTAssertEqual(rows.first, before)
    }

    func testThinkingShowsOnlyWithoutALiveToolRow() {
        func thinks(_ source: ThreadFeedSource) -> Bool {
            ThreadFeedPresenter.rows(for: source, disclosure: ThreadFeedDisclosure()).contains { if case .thinking = $0 { true } else { false } }
        }
        XCTAssertTrue(thinks(source([])))
        XCTAssertFalse(thinks(source([call("1", .inProgress)])), "the running call is the live row")
        XCTAssertFalse(thinks(source([call("1"), call("2", .inProgress)])))
    }

    func testANoticeInsideAGroupLosesNoRow() {
        let rows = workRows(source([call("1"), call("2"), call("n", kind: .notification), call("3"), call("4")]))
        XCTAssertEqual(rows.count, 3)
        XCTAssertEqual(Set(rows).count, 3, "\(rows)")
    }
}
