import XCTest
@testable import GoatMobileiOSCore

final class TerminalViewModelTests: XCTestCase {
    @MainActor
    func testTerminalWritesReconnectsClearsAndCloses() async {
        let client = PreviewGoatCoreClient()
        let vm = TerminalViewModel(threadID: "thr-ios-scaffold", client: client)
        await vm.loadRoute()
        XCTAssertEqual(vm.activeSession?.sessionID, "term-build-1")
        _ = await vm.writeTerminal("pwd")
        XCTAssertTrue(vm.activeSession?.outputLines.contains(where: { $0.text == "/Users/jun/Developer/goat" }) ?? false)
        _ = await vm.writeTerminal("\u{03}")
        XCTAssertEqual(vm.activeSession?.outputLines.last?.text, "^C")
        await vm.openSession("term-relay-2")
        XCTAssertEqual(vm.activeSession?.status, .error)
        await vm.reconnectActiveSession()
        XCTAssertEqual(vm.activeSession?.status, .running)
        XCTAssertEqual(vm.activeSession?.reconnectGeneration, 3)
        await vm.clearScrollback()
        XCTAssertEqual(vm.activeSession?.outputLines.count, 0)
        await vm.closeTerminal()
        XCTAssertFalse(vm.sessions.contains(where: { $0.sessionID == "term-relay-2" }))
    }

    // MARK: P6G2-01 (RN terminalMenu.ts previousLiveTerminalId, useTerminalExitNavigation.ts, ThreadTerminalRouteScreen.tsx:255-263,681)

    private func session(_ id: String, _ status: TerminalStatus) -> TerminalSessionItem {
        TerminalSessionItem(
            sessionID: id, environmentID: "mac", threadID: "t1", cwd: "/", status: status,
            metadata: TerminalMetadata(title: id, scrollbackLines: 0)
        )
    }

    func testPreviousLiveTerminalMatchesRN() {
        XCTAssertEqual(previousLiveTerminalId(
            sessions: [session("default", .running), session("term-2", .running), session("term-3", .exited), session("term-4", .running)],
            exited: "term-3"
        ), "term-2")
        XCTAssertEqual(previousLiveTerminalId(
            sessions: [session("term-1", .exited), session("term-2", .starting), session("term-4", .running)],
            exited: "term-1"
        ), "term-2")
        XCTAssertEqual(previousLiveTerminalId(sessions: [session("term-10", .running), session("term-9", .running)], exited: "term-11"), "term-10")
        XCTAssertNil(previousLiveTerminalId(sessions: [session("term-1", .exited), session("term-2", .closed)], exited: "term-3"))
    }

    @MainActor
    func testClosingATerminalNeverOpensOneOfAnotherThread() async {
        let vm = TerminalViewModel(threadID: "thr-ios-scaffold", client: PreviewGoatCoreClient())
        await vm.loadRoute()
        await vm.openSession("term-relay-2")
        await vm.closeTerminal()
        XCTAssertNotEqual(vm.activeSession?.sessionID, "term-build-1", "that one belongs to another thread on another computer")
        XCTAssertTrue(vm.exitRequested)
    }

    @MainActor
    func testClosingTheLastTerminalLeavesTheScreen() async {
        let vm = TerminalViewModel(threadID: "thr-ios-scaffold", client: PreviewGoatCoreClient())
        await vm.loadRoute()
        await vm.openSession("term-relay-2")
        await vm.closeTerminal()
        await vm.closeTerminal()
        XCTAssertTrue(vm.exitRequested)
    }

    @MainActor
    func testAShellThatExitsLeavesForThePreviousLiveTerminalOrTheThread() async {
        let vm = TerminalViewModel(threadID: "thr-ios-scaffold", client: PreviewGoatCoreClient())
        await vm.loadRoute()
        await vm.activeSessionExited()
        XCTAssertTrue(vm.exitRequested, "the only other terminal is in error, not live")
    }
}

