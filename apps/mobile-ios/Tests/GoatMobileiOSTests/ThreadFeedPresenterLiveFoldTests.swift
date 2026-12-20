import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// P17C-09: the live "Working" fold skips retained items (.mcpApp, .htmlRender, .sentMessage)
/// just as RN `createLiveFold` does (`apps/mobile/src/lib/threadLiveFold.ts:52-55`).
final class ThreadFeedPresenterLiveFoldTests: XCTestCase {
    private let t0 = Date(timeIntervalSince1970: 1_800_000_000)

    private func at(_ seconds: Double) -> Date { t0.addingTimeInterval(seconds) }

    private func user(_ id: String, run: String?, at seconds: Double) -> ThreadFeedSourceEntry {
        .message(ThreadFeedMessage(
            item: ThreadMessageItem(id: id, role: .user, authorLabel: "You", body: "Prompt \(id)", timestampLabel: "9:41", isStreaming: false),
            runID: run,
            intent: .normal,
            createdAt: at(seconds)
        ))
    }

    private func tool(
        _ id: String,
        run: String?,
        at seconds: Double,
        lifecycle: ThreadFeedLifecycle = .completed,
        prominent: Bool = false
    ) -> ThreadFeedSourceEntry {
        .activity(ThreadFeedActivity(
            id: id,
            createdAt: at(seconds),
            runID: run,
            kind: .commandExecution,
            lifecycle: lifecycle,
            action: .command,
            label: "Ran \(id)",
            liveLabel: "Running \(id)",
            callText: "\(id) --flag",
            detail: "output",
            isProminentItem: prominent
        ))
    }

    private func retained(_ id: String, run: String?, at seconds: Double, _ content: ThreadFeedRetainedItem.Content) -> ThreadFeedSourceEntry {
        .item(ThreadFeedRetainedItem(id: id, createdAt: at(seconds), runID: run, content: content))
    }

    private func kinds(_ rows: [ThreadFeedRow]) -> [String] {
        rows.map { row in
            switch row {
            case .message(let m): return "message:\(m.id)"
            case .runFold(let f): return "fold:\(f.label)\(f.isWorking ? ":working" : "")"
            case .workToggle(let t): return "toggle:\(t.summary)"
            case .workLog(let w): return (w.isGroupDetail ? "details:" : "rows:") + w.rows.map(\.id).joined(separator: ",")
            case .subagents(let s): return "subagents:\(s.subagents.count)"
            case .thinking(_, let label): return "thinking:\(label)"
            case .item(let item): return "item:\(item.id)"
            }
        }
    }

    func testLiveWorkingFoldSkipsRetainedItemsBetweenProminentAndTrailingWorkRows() {
        let running = ThreadFeedRun(runID: "r1", status: .running, startedAt: at(0))
        let entries = [
            user("u1", run: "r1", at: 0),
            tool("p1", run: "r1", at: 1, prominent: true),
            retained("mcp-1", run: "r1", at: 2, .mcpApp(attachmentID: "att_app", title: "Linear")),
            retained("html-1", run: "r1", at: 3, .htmlRender(attachmentID: "att_html", title: "Chart", height: nil)),
            retained("sent-1", run: "r1", at: 4, .sentMessage(text: "Posted update.")),
            tool("b", run: "r1", at: 5, lifecycle: .inProgress),
        ]
        let presented = ThreadFeedPresenter.rows(
            for: ThreadFeedSource(entries: entries, latestRun: running, activeWorkStartedAt: at(0)),
            disclosure: ThreadFeedDisclosure()
        )
        XCTAssertEqual(
            kinds(presented),
            ["message:u1", "rows:p1", "item:mcp-1", "item:html-1", "item:sent-1", "fold:Working:working", "rows:b"],
            "the live Working fold must skip past prominent work rows and retained items before placing itself on the live work rows"
        )
    }

    func testLiveWorkingFoldSkipsLeadingRetainedItemsBeforeWorkRows() {
        let running = ThreadFeedRun(runID: "r1", status: .running, startedAt: at(0))
        let entries = [
            user("u1", run: "r1", at: 0),
            retained("mcp-1", run: "r1", at: 1, .mcpApp(attachmentID: "att_app", title: "Linear")),
            tool("a", run: "r1", at: 2),
            tool("b", run: "r1", at: 3, lifecycle: .inProgress),
        ]
        let presented = ThreadFeedPresenter.rows(
            for: ThreadFeedSource(entries: entries, latestRun: running, activeWorkStartedAt: at(0)),
            disclosure: ThreadFeedDisclosure()
        )
        XCTAssertEqual(
            kinds(presented),
            ["message:u1", "item:mcp-1", "fold:Working:working", "toggle:Running b"]
        )
    }

    func testLiveWorkingFoldPlacesAtEndWhenStreamingTurnOnlyEmittedRetainedItems() {
        let running = ThreadFeedRun(runID: "r1", status: .running, startedAt: at(0))
        let entries = [
            user("u1", run: "r1", at: 0),
            retained("html-1", run: "r1", at: 1, .htmlRender(attachmentID: "att_html", title: "Chart", height: nil)),
            retained("sent-1", run: "r1", at: 2, .sentMessage(text: "Sent.")),
            retained("mcp-1", run: "r1", at: 3, .mcpApp(attachmentID: "att_app", title: "App")),
        ]
        let presented = ThreadFeedPresenter.rows(
            for: ThreadFeedSource(entries: entries, latestRun: running, activeWorkStartedAt: at(0)),
            disclosure: ThreadFeedDisclosure()
        )
        XCTAssertEqual(
            kinds(presented),
            ["message:u1", "item:html-1", "item:sent-1", "item:mcp-1", "fold:Working:working", "thinking:Thinking"]
        )
    }

    func testStreamingTurnWithWorkRowsRetainedItemAndWorkRowsKeepsRetainedItemVisible() {
        let running = ThreadFeedRun(runID: "r1", status: .running, startedAt: at(0))
        let entries = [
            user("u1", run: "r1", at: 0),
            tool("a", run: "r1", at: 1),
            retained("mcp-1", run: "r1", at: 2, .mcpApp(attachmentID: "att_app", title: "Linear")),
            tool("b", run: "r1", at: 3, lifecycle: .inProgress),
        ]
        let presented = ThreadFeedPresenter.rows(
            for: ThreadFeedSource(entries: entries, latestRun: running, activeWorkStartedAt: at(0)),
            disclosure: ThreadFeedDisclosure()
        )
        XCTAssertEqual(
            kinds(presented),
            ["message:u1", "fold:Working:working", "rows:a", "item:mcp-1", "rows:b"]
        )
    }
}
