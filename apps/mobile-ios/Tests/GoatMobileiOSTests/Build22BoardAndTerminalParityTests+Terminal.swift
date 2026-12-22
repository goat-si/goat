import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// The terminal half of Build 22 lane I9: P1-24, P1-25, P2-50 and P2-51.
extension Build22BoardAndTerminalParityTests {
    // MARK: - P1-24 key bar

    func testKeyBarShowsShiftTabAndShiftLeftWhereReactNativePutsThem() {
        for isMac in [false, true] {
            let keys = terminalKeyBarKeys(isMac: isMac)
            XCTAssertEqual(Array(keys.suffix(5)), ["pgdn", "⇧tab", "⇧←", "compose", "browse"])
            XCTAssertEqual(keys.filter { !$0.hasPrefix("⇧") }, terminalToolbarKeys(isMac: isMac), "the other keys keep their places")
        }
    }

    func testKeyBarBytesMatchXterm() {
        XCTAssertEqual(terminalKeySequence("⇧tab"), "\u{1B}[Z")
        XCTAssertEqual(terminalKeySequence("⇧←"), "\u{1B}[1;2D")
        XCTAssertEqual(terminalKeySequence("tab"), "\t")
        XCTAssertEqual(terminalKeySequence("←"), "\u{1B}[D")
        XCTAssertEqual(terminalKeySequence("pgup"), "\u{1B}[5~")
        XCTAssertEqual(terminalKeySequence("~"), "~")
        XCTAssertEqual(terminalKeyAccessibilityLabel("⇧tab"), "Shift+Tab")
        XCTAssertEqual(terminalKeyAccessibilityLabel("⇧←"), "Shift+Left")
        XCTAssertEqual(terminalKeyAccessibilityLabel("esc"), "esc")
    }

    // MARK: - P1-25 one text size

    func testTerminalAndSettingsShareOneTextSize() {
        let preferences = SettingsPreferences(storage: MemoryPreferenceStorage())
        let settings = SettingsAppearancePageModel(preferences: preferences)
        let terminal = TerminalViewModel(client: PreviewGoatCoreClient(), preferences: preferences)
        XCTAssertEqual(terminal.textSize, 10.5)

        settings.setTerminalFontSize(13)
        XCTAssertEqual(terminal.textSize, 13, "Settings reaches an open terminal")

        terminal.adjustTextSize(-0.5)
        XCTAssertEqual(settings.terminalFontSize, 12.5, "A- reaches Settings")
        XCTAssertTrue(settings.terminalFontSizeCustom)

        terminal.adjustTextSize(100)
        XCTAssertEqual(settings.terminalFontSize, 14)
        terminal.adjustTextSize(-100)
        XCTAssertEqual(settings.terminalFontSize, 6)
    }

    func testTerminalTextSizeSurvivesARelaunch() {
        let storage = MemoryPreferenceStorage()
        TerminalViewModel(client: PreviewGoatCoreClient(), preferences: SettingsPreferences(storage: storage)).adjustTextSize(1)
        XCTAssertEqual(SettingsPreferences(storage: storage).document.resolvedTerminalFontSize, 11.5)
    }

    func testAdjustingBeforeHydrationStartsFromTheStoredSize() {
        let storage = MemoryPreferenceStorage(data: Data(#"{"terminalFontSize":12,"keep":"me"}"#.utf8))
        let preferences = SettingsPreferences(storage: storage, deferInitialDecode: true)
        TerminalViewModel(client: PreviewGoatCoreClient(), preferences: preferences).adjustTextSize(0.5)
        XCTAssertEqual(preferences.document.terminalFontSize, 12.5)
        XCTAssertTrue(String(decoding: storage.data ?? Data(), as: UTF8.self).contains("\"keep\":\"me\""))
    }

    func testTheOldTerminalOnlySizeMovesIntoSettingsOnce() async throws {
        let name = "Build22BoardAndTerminalParityTests.\(UUID().uuidString)"
        let defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        defaults.set(13.0, forKey: "terminalFontSize")
        let preferences = SettingsPreferences(storage: MemoryPreferenceStorage(), deferInitialDecode: true)
        let terminal = TerminalViewModel(client: PreviewGoatCoreClient(), preferences: preferences)
        await terminal.adoptLegacyTextSize(from: TerminalTextSize(defaults: defaults))
        XCTAssertEqual(terminal.textSize, 13)
        XCTAssertNil(defaults.object(forKey: "terminalFontSize"))

        defaults.set(7.0, forKey: "terminalFontSize")
        await terminal.adoptLegacyTextSize(from: TerminalTextSize(defaults: defaults))
        XCTAssertEqual(terminal.textSize, 13, "a size chosen in Settings wins")
        XCTAssertNil(defaults.object(forKey: "terminalFontSize"))
    }

    // MARK: - P2-50 links

    func testOnlyWebLinksOpenFromTheTerminal() {
        XCTAssertEqual(terminalOpenableURL("https://goat.si/a?b=1#c")?.absoluteString, "https://goat.si/a?b=1#c")
        XCTAssertEqual(terminalOpenableURL("HTTP://localhost:3000/")?.host(), "localhost")
        XCTAssertEqual(terminalOpenableURL("https://goat.si/docs.")?.absoluteString, "https://goat.si/docs")
        XCTAssertEqual(terminalOpenableURL("https://goat.si/a)")?.absoluteString, "https://goat.si/a")
        XCTAssertEqual(terminalOpenableURL("https://en.wikipedia.org/wiki/A_(b)")?.absoluteString, "https://en.wikipedia.org/wiki/A_(b)")
        for refused in ["", "goat.si", "/tmp/a.txt", "file:///etc/passwd", "tel:112", "javascript:alert(1)", "goat2://thread/1", "https://", "https://a.b/\u{7}x"] {
            XCTAssertNil(terminalOpenableURL(refused), refused)
        }
    }

    #if canImport(UIKit)
    /// Kept for the whole run: releasing the view outside a task aborts in its isolated deinit on iOS 26.0.
    private static var keptTerminal: GoatTerminalCoreView?

    /// Runs only on iOS, where Ghostty draws the terminal and finds its links.
    func testATapFindsPlainAndLabelledLinksInTheTerminal() async throws {
        let view = GoatTerminalCoreView(frame: CGRect(x: 0, y: 0, width: 390, height: 300))
        Self.keptTerminal = view
        view.autoFocus = false
        let window = UIWindow(frame: view.frame)
        let controller = UIViewController()
        window.rootViewController = controller
        window.makeKeyAndVisible()
        defer { window.isHidden = true }
        controller.view.addSubview(view)
        view.layoutIfNeeded()
        var typed = ""
        view.onInput = { typed += $0["data"] as? String ?? "" }
        view.writeOutput(Data("https://goat.si/docs\r\n\u{1B}]8;;https://goat.si/hidden\u{1B}\\label\u{1B}]8;;\u{1B}\\\r\n/tmp/file.txt\r\n".utf8), reset: true)

        /// Every link met on the way down the first column, with where it was.
        func scan() -> [(link: String, point: CGPoint)] {
            var found: [(link: String, point: CGPoint)] = []
            for y in stride(from: CGFloat(1), to: 290, by: 2) {
                let point = CGPoint(x: view.fontSize, y: y)
                if let link = view.link(at: point)?.absoluteString, found.last?.link != link { found.append((link, point)) }
            }
            return found
        }
        // Ghostty parses output on its own thread.
        let deadline = ContinuousClock.now + .seconds(10)
        while scan().count < 2, ContinuousClock.now < deadline { await Task.yield() }
        let found = scan()
        XCTAssertEqual(found.map(\.link), ["https://goat.si/docs", "https://goat.si/hidden"], "the file path and the empty rows are no web links")
        let first = try XCTUnwrap(found.first).point
        XCTAssertEqual(view.link(at: first)?.absoluteString, "https://goat.si/docs")
        XCTAssertEqual(view.link(at: first)?.absoluteString, "https://goat.si/docs", "a second tap on the same link works")
        // Where a finger lands on rows 0, 1 and 4, from the grid the terminal reports.
        let rowHeight = 300 / CGFloat(try XCTUnwrap(view.lastReportedGrid).rows)
        func tap(row: CGFloat) -> URL? { view.link(at: CGPoint(x: 20, y: (row + 0.5) * rowHeight)) }
        XCTAssertEqual(tap(row: 0)?.absoluteString, "https://goat.si/docs")
        XCTAssertEqual(tap(row: 1)?.absoluteString, "https://goat.si/hidden")
        XCTAssertNil(tap(row: 4))

        view.writeOutput(Data("\u{1B}[?1003h\u{1B}[?1006h".utf8), reset: false)
        for _ in 0..<200 { await Task.yield() }
        XCTAssertEqual(view.link(at: first)?.absoluteString, "https://goat.si/docs", "links work under a program that reads the mouse")
        XCTAssertEqual(typed, "", "finding a link sends the program nothing")
    }
    #endif

    // MARK: - P2-51 restart

    func testRestartNamesTheTerminalAndStartsItAgain() async throws {
        let copy = terminalRestartCopy(label: "Shell")
        XCTAssertEqual(copy.title, "Restart terminal \"Shell\"?")
        XCTAssertEqual(copy.message, "This ends the running process and starts it again in the same folder.")

        let vm = TerminalViewModel(threadID: "thr-ios-scaffold", client: PreviewGoatCoreClient())
        await vm.loadRoute()
        let before = try XCTUnwrap(vm.activeSession)
        await vm.restartTerminal(id: before.sessionID)
        XCTAssertEqual(vm.activeSession?.reconnectGeneration, before.reconnectGeneration + 1)
        XCTAssertEqual(vm.bannerMessage, "Restarted \(before.metadata.title).")
        XCTAssertFalse(vm.isReconnecting)
    }

    func testRestartLeavesATerminalThePersonDidNotConfirmAlone() async throws {
        let vm = TerminalViewModel(threadID: "thr-ios-scaffold", client: PreviewGoatCoreClient())
        await vm.loadRoute()
        let confirmed = try XCTUnwrap(vm.activeSession)
        await vm.openSession("term-relay-2")
        let shown = try XCTUnwrap(vm.activeSession)
        await vm.restartTerminal(id: confirmed.sessionID)
        XCTAssertEqual(vm.activeSession, shown)
        XCTAssertEqual(vm.sessions.first { $0.sessionID == confirmed.sessionID }?.reconnectGeneration, confirmed.reconnectGeneration)
    }

    func testRestartNeedsOperateAccess() async throws {
        let vm = TerminalViewModel(threadID: "thr-ios-scaffold", client: PreviewGoatCoreClient())
        await vm.load()
        let before = try XCTUnwrap(vm.activeSession)
        XCTAssertFalse(vm.access.canOperate)
        await vm.restartTerminal(id: before.sessionID)
        XCTAssertEqual(vm.activeSession, before)
    }

    private nonisolated static func terminalReply(_ id: String) -> [String: Any] {
        ["terminalId": id, "threadId": "thr-1", "cwd": "/repo", "title": "zsh", "cols": 80, "rows": 24, "live": true]
    }

    /// A live terminal t1 whose restart answers when the test lets it.
    private func makeLiveTerminal(
        listed: Box<[String]>,
        restart: @escaping @Sendable () -> (ok: Bool, resultJSON: String?, errorCode: String?, error: String?)
    ) async throws -> (vm: TerminalViewModel, wire: Wire) {
        let wire = try await makeWire { name, _ in
            switch name {
            case "terminal_list": (true, LiveGoatCoreClientProjections.encodeJSON(["terminals": listed.value.map(Self.terminalReply)]), nil, nil)
            case "terminal_open": (true, LiveGoatCoreClientProjections.encodeJSON(["terminal": Self.terminalReply("t1")]), nil, nil)
            case "terminal_restart": restart()
            default: (true, "{}", nil, nil)
            }
        }
        let vm = TerminalViewModel(
            threadID: "thr-1", client: wire.client, environmentID: Self.env, target: .existing(terminalId: "t1"),
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage())
        )
        await vm.loadRoute()
        XCTAssertEqual(vm.activeSession?.sessionID, "t1")
        return (vm, wire)
    }

    func testRestartIgnoresTheOldExitAndNeverReplaysTyping() async throws {
        let reached = expectation(description: "restart sent")
        let release = DispatchSemaphore(value: 0)
        let (vm, wire) = try await makeLiveTerminal(listed: Box(["t1"])) {
            reached.fulfill()
            _ = release.wait(timeout: .now() + 20)
            return (true, LiveGoatCoreClientProjections.encodeJSON(["terminal": Self.terminalReply("t2")]), nil, nil)
        }
        // Typed for the old process while the line was down.
        vm.applyLiveLifecycleEvent(.transportDisconnected)
        _ = await vm.writeTerminal("rm -rf build\r")
        XCTAssertEqual(vm.queuedReconnectInputCount, 1)

        let restart = Task { await vm.restartTerminal(id: "t1") }
        await fulfillment(of: [reached], timeout: 20)
        XCTAssertTrue(vm.isRestarting)
        let accepted = await vm.writeTerminal("late\r")
        XCTAssertFalse(accepted, "typing waits for the new process")
        vm.applyLiveLifecycleEvent(.exited(reason: "exited", exitCode: 0), forSessionID: "t1")
        XCTAssertFalse(vm.exitRequested)
        release.signal()
        await restart.value
        await vm.drainInput()

        XCTAssertEqual(vm.activeSession?.sessionID, "t2")
        XCTAssertEqual(vm.activeSession?.status, .running)
        XCTAssertFalse(vm.exitRequested)
        XCTAssertEqual(vm.pendingInputCount, 0)
        XCTAssertFalse(wire.bridge.rawFramesSent.contains { $0.text.contains("rm -rf") || $0.text.contains("late") })
        XCTAssertFalse(wire.bridge.recordedRPCs.contains { $0.paramsJSON.contains("rm -rf") || $0.paramsJSON.contains("late") })
    }

    func testAFailedRestartSaysWhetherTheOldTerminalIsGone() async throws {
        let listed = Box(["t1"])
        let (vm, _) = try await makeLiveTerminal(listed: listed) { (false, nil, "failed", "This terminal cannot be restarted.") }
        vm.applyLiveLifecycleEvent(.transportDisconnected)
        _ = await vm.writeTerminal("typed\r")
        await vm.restartTerminal(id: "t1")
        XCTAssertEqual(vm.bannerMessage, "This terminal cannot be restarted.")
        XCTAssertEqual(vm.queuedReconnectInputCount, 1, "typing for a terminal that survived is kept")
        vm.applyLiveLifecycleEvent(.transportReconnected)
        XCTAssertEqual(vm.activeSession?.status, .running, "a refused restart leaves the terminal running")
        await vm.drainInput()
        XCTAssertEqual(vm.queuedReconnectInputCount, 0)

        listed.change { $0 = [] }
        await vm.restartTerminal(id: "t1")
        XCTAssertEqual(vm.activeSession?.status, .exited, "the host closed it and could not open the next one")
        XCTAssertEqual(vm.bannerMessage, "This terminal cannot be restarted.")
        XCTAssertFalse(vm.exitRequested, "the reason stays on screen")
    }
}
