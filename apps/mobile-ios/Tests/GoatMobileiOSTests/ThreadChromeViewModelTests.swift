import XCTest
@testable import GoatMobileiOSCore

/// The chrome view model: host load, Find and Board the screen runs itself, and destination routing.
@MainActor
final class ThreadChromeViewModelTests: XCTestCase {

    func testQuickActionOnTheDefaultBranchAsksForConfirmation() {
        var confirmed: [ThreadGitStackedAction] = []
        var ran: [ThreadGitStackedAction] = []
        let destinations = ThreadChromeDestinations(
            runGitAction: { ran.append($0) },
            confirmGitAction: { confirmed.append($0) }
        )
        let snapshot = ThreadChromeSnapshot(
            threadID: "t1",
            gitStatus: ThreadGitStatusSummary(refName: "main", aheadCount: 1, isDefaultRef: true),
            gitPullSupported: true,
            canWriteSourceControl: true
        )
        XCTAssertNil(destinations.perform(ThreadGitMenuLogic.quickIntent(for: snapshot)))
        XCTAssertEqual(confirmed, [.push])
        XCTAssertEqual(ran, [])
    }

    // MARK: P6G2-05 Close terminal (RN ThreadGitControls.tsx:153-174, useCloseThreadTerminals.ts, terminalClose.ts)

    func testCloseAsksForRNConfirmationBeforeClosing() async {
        let chrome = ThreadChromeViewModel(threadID: "t1", client: PreviewGoatCoreClient())
        await chrome.load()
        chrome.perform(.closeTerminals(["term-1"]), destinations: .none, messages: [])
        XCTAssertEqual(chrome.pendingTerminalClose?.title, "Close terminal \"Terminal 1\"?")
        XCTAssertEqual(chrome.pendingTerminalClose?.message, "This stops the running process and clears its history.")
        chrome.cancelTerminalClose()
        XCTAssertNil(chrome.pendingTerminalClose)
    }

    func testConfirmedCloseClosesEachTerminalOnTheHost() async throws {
        let client = PreviewGoatCoreClient()
        _ = try await client.openTerminal(threadID: "t1", terminalID: "term-1")
        let chrome = ThreadChromeViewModel(threadID: "t1", client: client)
        await chrome.load()
        chrome.perform(.closeTerminals(["term-1"]), destinations: .none, messages: [])
        await chrome.confirmTerminalClose()
        XCTAssertNil(chrome.pendingTerminalClose)
        XCTAssertNil(chrome.alert)
        let terminals = try await client.loadTerminalSnapshot(threadID: "t1")
        XCTAssertFalse(terminals.sessions.contains { $0.sessionID == "term-1" })
    }

    func testConfirmAfterTheAlertDismissedStillCloses() async throws {
        let client = PreviewGoatCoreClient()
        _ = try await client.openTerminal(threadID: "t1", terminalID: "term-1")
        let chrome = ThreadChromeViewModel(threadID: "t1", client: client)
        await chrome.load()
        chrome.perform(.closeTerminals(["term-1"]), destinations: .none, messages: [])
        let request = try XCTUnwrap(chrome.pendingTerminalClose)
        chrome.cancelTerminalClose()
        await chrome.confirmTerminalClose(request)
        let terminals = try await client.loadTerminalSnapshot(threadID: "t1")
        XCTAssertFalse(terminals.sessions.contains { $0.sessionID == "term-1" })
    }
}
