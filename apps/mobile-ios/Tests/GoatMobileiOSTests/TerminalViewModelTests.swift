import XCTest
@testable import GoatMobileiOSCore

final class TerminalViewModelTests: XCTestCase {
    func testAnsiParserExtractsColoredSpansWithoutLeakingEscapeSequences() {
        let spans = TerminalAnsiParser.parse("\u{1B}[32mPASS\u{1B}[0m \u{1B}[1;36m56 tests\u{1B}[0m")
        XCTAssertEqual(spans.count, 3)
        XCTAssertEqual(spans[0], TerminalStyledSpan(text: "PASS", color: .green, isBold: false))
        XCTAssertEqual(spans[1], TerminalStyledSpan(text: " ", color: .standard, isBold: false))
        XCTAssertEqual(spans[2], TerminalStyledSpan(text: "56 tests", color: .cyan, isBold: true))
        XCTAssertFalse(spans.map(\.text).joined().contains("\u{1B}"))

        // OSC title (BEL & ST), bracketed paste CSI ~, charset ESC ( B, and bare ESC never leak
        let complex = "\u{1B}]0;goat-shell\u{07}\u{1B}[200~hello\u{1B}[201~\u{1B}(B\u{1B}]2;title\u{1B}\\ world\u{1B}"
        let cleaned = TerminalAnsiParser.parse(complex).map(\.text).joined()
        XCTAssertEqual(cleaned, "hello world")
        XCTAssertFalse(cleaned.contains("\u{1B}"))
    }

    @MainActor
    func testSessionTabsCommandInputQuickKeysReconnectClearKillAndScrollbackCap() async {
        let client = PreviewGoatCoreClient()
        let vm = TerminalViewModel(threadID: "thr-ios-scaffold", client: client)

        await vm.load()
        XCTAssertEqual(vm.sessions.count, 2)
        XCTAssertEqual(vm.activeSession?.sessionID, "term-build-1")
        XCTAssertFalse(vm.showsDisconnectedBanner)

        // Submit command and send quick keys
        vm.commandInput = "pwd"
        await vm.submitCommand()
        XCTAssertEqual(vm.commandInput, "")
        XCTAssertTrue(vm.activeSession?.outputLines.contains(where: { $0.text == "/Users/jun/Developer/goat" }) ?? false)

        await vm.sendQuickKey(.ctrlC)
        XCTAssertEqual(vm.activeSession?.outputLines.last?.text, "^C")

        await vm.sendQuickKey(.tab)
        XCTAssertTrue(vm.activeSession?.outputLines.last?.text.contains("tab-complete") ?? false)

        // Scrollback cap strictly enforced
        let smallLimitSession = TerminalSessionItem(
            sessionID: "term-capped",
            environmentID: "mac-studio",
            threadID: "thr-ios-scaffold",
            cwd: "/tmp",
            status: .running,
            metadata: TerminalMetadata(title: "capped", scrollbackLines: 0, scrollbackLimit: 3),
            outputLines: []
        )
        client.lock.withLock {
            client.devSurfaces.terminalSessions.append(smallLimitSession)
            client.devSurfaces.activeTerminalSessionID = "term-capped"
        }
        await vm.load()
        for idx in 1...5 {
            vm.commandInput = "echo \(idx)"
            await vm.submitCommand()
        }
        XCTAssertEqual(vm.activeSession?.outputLines.count, 3)

        // Switch to disconnected session, verify banner & reconnect recovery
        await vm.selectSession("term-relay-2")
        XCTAssertTrue(vm.showsDisconnectedBanner)
        await vm.reconnectActiveSession()
        XCTAssertFalse(vm.showsDisconnectedBanner)
        XCTAssertEqual(vm.activeSession?.status, .running)
        XCTAssertEqual(vm.activeSession?.reconnectGeneration, 3)

        // Clear scrollback
        await vm.clearScrollback()
        XCTAssertEqual(vm.activeSession?.outputLines.count, 0)

        // Kill session requires explicit confirmation
        vm.requestKillActiveSession()
        XCTAssertEqual(vm.pendingKillSessionID, "term-relay-2")
        vm.cancelKillSession()
        XCTAssertNil(vm.pendingKillSessionID)
        XCTAssertEqual(vm.sessions.count, 3)

        vm.requestKillActiveSession()
        await vm.confirmKillSession()
        XCTAssertEqual(vm.sessions.count, 2)
        XCTAssertFalse(vm.sessions.contains(where: { $0.sessionID == "term-relay-2" }))

        // Create new session
        await vm.createSession(cwd: "/Users/jun/Developer/goat", title: "zsh · fresh")
        XCTAssertEqual(vm.sessions.count, 3)
        XCTAssertEqual(vm.activeSession?.metadata.title, "zsh · fresh")
    }
}
