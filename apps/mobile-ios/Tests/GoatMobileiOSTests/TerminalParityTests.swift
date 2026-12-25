import XCTest
@testable import GoatMobileiOSCore

final class TerminalParityTests: XCTestCase {
    func testNextOpenTerminalCountsMountedIDBeforeListLoads() {
        XCTAssertEqual(nextOpenTerminalId(listed: [], active: "term-1"), "term-2")
        XCTAssertEqual(nextOpenTerminalId(listed: ["term-1", "terminal-3"], active: "term-2"), "term-4")
        XCTAssertEqual(nextOpenTerminalId(listed: ["term-1", "term-3"], active: "term-1"), "term-2")
        XCTAssertEqual(nextOpenTerminalId(listed: ["  "], active: nil), "term-1")
    }

    func testBracketedComposeSanitizesMarkersAndPreservesUnicode() {
        XCTAssertEqual(terminalBracketedPaste("한글\nhi\u{1b}[201~\u{7}", sendEnter: true),
                       "\u{1b}[200~한글\rhi \u{1b}[201~\r")
        XCTAssertEqual(terminalBracketedPaste("", sendEnter: true), "")
        XCTAssertEqual(terminalBracketedPaste("a\r\nb\tc", sendEnter: false),
                       "\u{1b}[200~a\rb\tc\u{1b}[201~")
    }

    func testFontSizeBoundsAndPersistence() {
        let name = "TerminalParityTests.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: name)!
        defer { defaults.removePersistentDomain(forName: name) }
        let sizes = TerminalTextSize(defaults: defaults)
        XCTAssertEqual(sizes.value, 10.5)
        sizes.adjust(by: 0.5)
        XCTAssertEqual(TerminalTextSize(defaults: defaults).value, 11)
        sizes.adjust(by: 100)
        XCTAssertEqual(sizes.value, 14)
        sizes.adjust(by: -100)
        XCTAssertEqual(sizes.value, 6)
    }

    func testCloseCopyNamesEveryTerminal() {
        XCTAssertEqual(terminalCloseCopy(labels: ["Shell"]).title, "Close terminal \"Shell\"?")
        let copy = terminalCloseCopy(labels: ["One", "Two"])
        XCTAssertEqual(copy.title, "Close 2 terminals?")
        XCTAssertEqual(copy.message, "This stops their running processes and clears their histories: \"One\", \"Two\".")
    }
    func testKeyOrderAndModifierLatch() {
        XCTAssertEqual(terminalKeyBarKeys(isMac: false), ["↑", "↓", "←", "→", "esc", "ctrl", "alt", "tab", "Ctrl+C", "paste", "clear", "~", "|", "/", "-", "home", "end", "pgup", "pgdn", "⇧tab", "⇧←", "compose", "browse"])
        XCTAssertEqual(Array(terminalKeyBarKeys(isMac: true)[5...6]), ["cmd", "ctrl"])
        var modifier = TerminalPendingModifier()
        modifier.toggle(.ctrl)
        XCTAssertEqual(modifier.consume("c"), "\u{3}")
        XCTAssertEqual(modifier.consume("c"), "c")
        modifier.toggle(.meta)
        modifier.toggle(.meta)
        XCTAssertEqual(modifier.consume("x"), "x")
        modifier.toggle(.meta)
        XCTAssertEqual(modifier.consume("hello"), "\u{1b}hello")
        modifier.toggle(.ctrl)
        XCTAssertEqual(modifier.consume("\u{1b}[A"), "\u{1b}[1;5A")
    }

    func testPreviewOpensRequestedIDAndResizesIt() async throws {
        let client = PreviewGoatCoreClient()
        let access = try await client.terminalAccess(environmentID: "preview")
        XCTAssertTrue(access.canRead)
        XCTAssertTrue(access.canOperate)
        let opened = try await client.openTerminal(threadID: "thread", terminalID: "term-90")
        XCTAssertEqual(opened.activeSessionID, "term-90")
        let resized = try await client.resizeTerminal(sessionID: "term-90", cols: 40, rows: 20)
        XCTAssertEqual(resized.dimensions, TerminalDimensions(cols: 40, rows: 20))
        let reloaded = try await client.loadTerminalSnapshot(threadID: "thread")
        XCTAssertEqual(reloaded.sessions.first { $0.sessionID == "term-90" }?.dimensions, resized.dimensions)
    }

    func testUnconfiguredTerminalOperationsThrow() async {
        let client = UnconfiguredGoatCoreClient()
        do {
            _ = try await client.terminalAccess(environmentID: "machine")
            XCTFail("Unconfigured access must fail")
        } catch GoatCoreError.coreBindingNotAttached { } catch {
            XCTFail("Unexpected error: \(error)")
        }
    }

    func testTargetResolutionUsesRunningSessionAndDefault() {
        let preview = PreviewDevSurfaceFixtures.sampleTerminalSessions()
        XCTAssertEqual(terminalRouteID(target: .new, sessions: nil, canOperate: true), "term-1")
        XCTAssertEqual(terminalRouteID(target: .new, sessions: [], canOperate: true), "term-1")
        XCTAssertEqual(terminalRouteID(target: .new, sessions: preview, canOperate: true), preview.first { $0.status == .running || $0.status == .starting }?.sessionID)
        let defaultRunning = TerminalSessionItem(sessionID: "term-1", environmentID: "preview", threadID: "t", cwd: "/", status: .running, metadata: TerminalMetadata(title: "Default", scrollbackLines: 0), outputLines: [])
        XCTAssertEqual(terminalRouteID(target: .new, sessions: preview + [defaultRunning], canOperate: true), "term-1")
        XCTAssertEqual(terminalRouteID(target: .existing(terminalId: "term-42"), sessions: preview, canOperate: true), "term-42")
        XCTAssertNil(terminalRouteID(target: .projectScript(scriptId: "build"), sessions: preview, canOperate: true))
    }

    func testClipboardPasteSanitizesControlsBeforeApplyingModifier() {
        let paste = terminalPlainPaste("hello\nworld\u{1b}!")
        XCTAssertEqual(paste, "hello\rworld !")
        var modifier = TerminalPendingModifier()
        modifier.toggle(.meta)
        XCTAssertEqual(modifier.consume(paste), "\u{1b}hello\rworld !")
    }

    func testTerminalMenuStatusMatchesRN() {
        XCTAssertEqual(terminalMenuStatus(.running), "Ready")
        XCTAssertEqual(terminalMenuStatus(.starting), "Starting")
        XCTAssertEqual(terminalMenuStatus(.closed), "Not started")
        XCTAssertEqual(terminalMenuStatus(.error), "Error")
    }

}
