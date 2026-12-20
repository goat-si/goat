import XCTest
@testable import GoatMobileiOSCore

/// iOS parity pass 13: P13G-05 (Open PR without an in-app opener), P13G-01 (only subagent rows open a thread),
/// P13G-02 (the background label width stops at the chat column's maximum).
@MainActor
final class ThreadPass13Tests: XCTestCase {
    /// RN opens the URL outside the app when no in-app opener exists (GitActionProgressOverlay.tsx:43-50).
    func testOpenPRWithoutAnInAppOpenerOpensTheURLOutsideTheApp() {
        var opened: [URL] = []
        let open = ThreadGitProgressPresentation.opener(inApp: nil, external: { opened.append($0) })
        XCTAssertTrue(open("https://github.com/goat-si/goat/pull/6599"))
        XCTAssertEqual(opened, [URL(string: "https://github.com/goat-si/goat/pull/6599")!])
    }

    func testOpenPRPrefersTheInAppOpener() {
        var external = 0
        var inApp: [String] = []
        let open = ThreadGitProgressPresentation.opener(inApp: { inApp.append($0); return true }, external: { _ in external += 1 })
        XCTAssertTrue(open("https://github.com/goat-si/goat/pull/6599"))
        XCTAssertEqual(inApp, ["https://github.com/goat-si/goat/pull/6599"])
        XCTAssertEqual(external, 0)
    }

    /// RN presentPendingBackgroundWork keeps a child thread only on subagent rows (threadExecution.ts:814).
    func testOnlySubagentRowsOpenAThread() {
        let subagent = BackgroundWorkRow(item: .init(taskID: "a", kind: .subagent, label: "Inspect", description: "Inspect",
                                                     childThreadID: "child", waiting: false))
        let command = BackgroundWorkRow(item: .init(taskID: "c", kind: .command, label: "git status", description: "git status",
                                                    childThreadID: "child", waiting: false))
        XCTAssertEqual(subagent.childThreadID, "child")
        XCTAssertNil(command.childThreadID)
    }

    /// RN availableWidth = min(measured composer width, CHAT_CONTENT_MAX_WIDTH 760) (ThreadDetailScreen.tsx:899-902).
    func testTheBackgroundLabelWidthStopsAtTheChatColumnMaximum() {
        XCTAssertEqual(ThreadFloatingControlLogic.availableWidth(measured: 1_180), 760)
        XCTAssertEqual(ThreadFloatingControlLogic.availableWidth(measured: 370), 370)
    }
}
