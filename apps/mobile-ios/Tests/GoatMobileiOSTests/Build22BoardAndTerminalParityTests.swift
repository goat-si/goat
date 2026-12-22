import Foundation
import SwiftUI
import XCTest
@testable import GoatMobileiOSCore
#if canImport(UIKit)
import UIKit
#endif

/// Build 22 lane I9: P1-24, P1-25, P1-41, P1-42, P2-50 and P2-51.
@MainActor
final class Build22BoardAndTerminalParityTests: XCTestCase {
    private static let env = "env-i9"
    private static let boardID = "brd_thr-owner"

    private final class Box<T>: @unchecked Sendable {
        private let lock = NSLock()
        private var stored: T
        init(_ value: T) { stored = value }
        var value: T { lock.withLock { stored } }
        func change<R>(_ body: (inout T) -> R) -> R { lock.withLock { body(&stored) } }
    }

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

    // MARK: - P2-51 restart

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

    // MARK: - P1-41 plan wire contract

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

    // MARK: - P1-41 plan wire contract

    private struct Wire {
        let client: LiveGoatCoreClient
        let bridge: FakeNativeClientBridge
        let service: LiveThreadBoardService
        let socket: String
        /// board_action names and subscribe_board, in the order they were sent.
        func sent() -> [(name: String, params: [String: Any])] {
            bridge.recordedRPCs.compactMap { rpc in
                guard let params = LiveGoatCoreClientProjections.parseJSONObject(rpc.paramsJSON) else { return nil }
                let action = (params["action"] as? [String: Any])?["action"] as? String
                return (action ?? rpc.method, params)
            }
        }
    }

    private static let planJSON = #"{"boardId":"brd_thr-owner","revision":4,"goal":{"title":"Ship","line":"Build 22 is out"},"outcomes":[{"id":"o1","text":"Board","channel":"ios","members":["bmb_1"]},{"id":"o2","text":" "}]}"#

    private func makeWire(
        scopes: [String] = ["orchestration:read", "orchestration:operate", "terminal:read", "terminal:operate"],
        reply: @escaping @Sendable (_ name: String, _ params: [String: Any]) -> (ok: Bool, resultJSON: String?, errorCode: String?, error: String?)? = { _, _ in nil }
    ) async throws -> Wire {
        let bridge = FakeNativeClientBridge()
        let store = NativePairedMachineStore(backend: InMemoryKeychainBackend(), accessGroup: "test.b22.i9.\(UUID().uuidString)")
        store.savePairedMachines([PersistedPairedMachineRecord(
            environmentID: Self.env, nodeID: "node-i9", displayName: "Studio",
            remoteNoisePubB64: Data(repeating: 0x19, count: 32).base64EncodedString(),
            relays: [], direct: ["127.0.0.1:4190"], hostAddress: "127.0.0.1:4190", routeKindRaw: "direct_lan"
        )])
        let client = LiveGoatCoreClient(bridge: bridge, identity: .preview, machineStore: store, enableNetworkMonitor: false)
        client.workspaceBurstCoalesceNanoseconds = 0
        _ = try await client.loadWorkspaceSnapshot()
        let socket = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        bridge.emitInboundFrame(environmentID: Self.env, socketID: socket, rawJSON: LiveGoatCoreClientProjections.encodeJSON([
            "type": "phone_hello", "environmentId": Self.env, "label": "Studio", "scopes": scopes,
        ]))
        let plan = Self.planJSON
        bridge.rpcStructuredResponder = { method, paramsJSON in
            let params = LiveGoatCoreClientProjections.parseJSONObject(paramsJSON) ?? [:]
            let action = (params["action"] as? [String: Any])?["action"] as? String
            if let custom = reply(action ?? method, params) { return custom }
            let result: String = switch action {
            case "list_for_thread": #"{"boards":[{"summary":{"boardId":"brd_thr-owner","title":"Board","highWater":3}}]}"#
            case "members": #"{"boardId":"brd_thr-owner","members":[{"memberId":"bmb_1","threadKey":"thr-worker","active":true,"status":"working"},{"memberId":"bmb_2","threadKey":"thr-idle","active":true,"status":"waiting"}]}"#
            case "read": #"{"boardId":"brd_thr-owner","epoch":"bep_1","highWater":3,"events":[]}"#
            case "plan_read": "{\"plan\":\(plan)}"
            default: "{}"
            }
            return (true, "{\"boardAction\":{\"action\":\"\(action ?? method)\",\"result\":\(result)}}", nil, nil)
        }
        return Wire(client: client, bridge: bridge, service: LiveThreadBoardService(client: client), socket: socket)
    }

    private func openBoard(_ wire: Wire) async throws {
        let board = try await wire.service.fetchBoard(threadID: HostScopedThreadID.format(environmentID: Self.env, threadID: "thr-owner"))
        XCTAssertEqual(board.boardID, Self.boardID)
        wire.bridge.recordedRPCs = []
    }

    func testReadPlanKeepsRevisionChannelMembersAndBlankOutcomes() async throws {
        let wire = try await makeWire()
        try await openBoard(wire)
        let plan = try await wire.service.readPlan(boardID: Self.boardID)
        XCTAssertEqual(plan, ThreadBoardPlanDocument(
            boardID: Self.boardID, revision: 4, goal: ThreadBoardGoal(title: "Ship", summary: "Build 22 is out"),
            outcomes: [
                ThreadBoardPlanOutcomeDraft(id: "o1", text: "Board", channel: "ios", members: ["bmb_1"]),
                ThreadBoardPlanOutcomeDraft(id: "o2", text: " "),
            ]
        ))
        // The host strips channel and members from a connection that did not ask for v2.
        XCTAssertEqual(wire.sent().map(\.name), ["subscribe_board", "plan_read"])
        XCTAssertEqual(wire.sent().first?.params["v2"] as? Bool, true)
    }

    func testUpdatePlanSendsTheRevisionAndEveryOutcomeField() async throws {
        let wire = try await makeWire { name, _ in
            guard name == "plan_update" else { return nil }
            return (true, #"{"boardAction":{"action":"plan_update","result":{"plan":{"boardId":"brd_thr-owner","revision":5,"outcomes":[{"id":"o1","text":"Board v2","channel":"ios","members":["bmb_1"]}]}}}}"#, nil, nil)
        }
        try await openBoard(wire)
        let saved = try await wire.service.updatePlan(
            boardID: Self.boardID, expectedRevision: 4, goal: nil,
            outcomes: [ThreadBoardPlanOutcomeDraft(id: "o1", text: "Board v2", channel: "ios", members: ["bmb_1"]),
                       ThreadBoardPlanOutcomeDraft(id: "o3", text: "New")]
        )
        XCTAssertEqual(saved.revision, 5)
        let update = try XCTUnwrap(wire.sent().first { $0.name == "plan_update" })
        let input = try XCTUnwrap((update.params["action"] as? [String: Any])?["input"] as? [String: Any])
        XCTAssertEqual(input["boardId"] as? String, Self.boardID)
        XCTAssertEqual(input["expectedRevision"] as? Int, 4)
        XCTAssertNil(input["goal"])
        let outcomes = try XCTUnwrap(input["outcomes"] as? [[String: Any]])
        XCTAssertEqual(outcomes[0]["channel"] as? String, "ios")
        XCTAssertEqual(outcomes[0]["members"] as? [String], ["bmb_1"])
        XCTAssertEqual(Set(outcomes[1].keys), ["id", "text"], "the host refuses unknown or empty fields")
    }

    func testARefusedRevisionIsAConflictAndOtherRefusalsKeepTheirMessage() async throws {
        let code = Box("plan_conflict")
        let wire = try await makeWire { name, _ in
            name == "plan_update" ? (false, nil, code.value, "refused by host") : nil
        }
        try await openBoard(wire)
        do {
            _ = try await wire.service.updatePlan(boardID: Self.boardID, expectedRevision: 1, goal: nil, outcomes: [])
            XCTFail("a stale revision must throw")
        } catch { XCTAssertEqual(error as? ThreadBoardPlanError, .conflict) }
        code.change { $0 = "forbidden" }
        do {
            _ = try await wire.service.updatePlan(boardID: Self.boardID, expectedRevision: 1, goal: nil, outcomes: [])
            XCTFail("a refusal must throw")
        } catch { XCTAssertEqual(error.localizedDescription, "refused by host") }
    }

    func testPlanAccessFollowsThePhoneScope() async throws {
        let operate = try await makeWire()
        try await openBoard(operate)
        let canEdit = await operate.service.canEditPlan(boardID: Self.boardID)
        XCTAssertTrue(canEdit)
        let reader = try await makeWire(scopes: ["orchestration:read"])
        try await openBoard(reader)
        let readerCanEdit = await reader.service.canEditPlan(boardID: Self.boardID)
        XCTAssertFalse(readerCanEdit)
    }

    // MARK: - P1-41 editor

    private actor PlanStore: ThreadBoardServiceProtocol, ThreadBoardPlanEditing {
        var plan: ThreadBoardPlanDocument
        var readFails = false
        var updates = 0
        private var gate: CheckedContinuation<Void, Never>?
        private var holdsUpdates = false
        private var arrived: XCTestExpectation?

        init(_ plan: ThreadBoardPlanDocument) { self.plan = plan }

        func replace(goal: ThreadBoardGoal?, outcomes: [ThreadBoardPlanOutcomeDraft]) {
            plan = ThreadBoardPlanDocument(boardID: plan.boardID, revision: plan.revision + 1, goal: goal, outcomes: outcomes)
        }
        func setReadFails(_ fails: Bool) { readFails = fails }
        func holdUpdates(_ reached: XCTestExpectation) { holdsUpdates = true; arrived = reached }
        func release() { gate?.resume(); gate = nil; holdsUpdates = false }

        func canEditPlan(boardID: String) async -> Bool { true }
        func readPlan(boardID: String) async throws -> ThreadBoardPlanDocument {
            if readFails { throw ThreadBoardError.boardUnavailable }
            return plan
        }
        func updatePlan(boardID: String, expectedRevision: UInt64, goal: ThreadBoardGoal?, outcomes: [ThreadBoardPlanOutcomeDraft]) async throws -> ThreadBoardPlanDocument {
            updates += 1
            if holdsUpdates {
                await withCheckedContinuation { gate = $0; arrived?.fulfill(); arrived = nil }
            }
            guard expectedRevision == plan.revision else { throw ThreadBoardPlanError.conflict }
            replace(goal: goal, outcomes: outcomes)
            return plan
        }

        func fetchBoard(threadID: String) async throws -> ThreadBoardSnapshot {
            ThreadBoardSnapshot(
                boardID: "brd_\(threadID)", threadID: threadID, title: "Board", goal: plan.goal,
                outcomes: plan.outcomes.map { ThreadBoardOutcome(id: $0.id, text: $0.text, status: .working, channel: $0.channel, latestSeq: 7) }
            )
        }
        func postMessage(boardID: String, draft: ThreadBoardPostDraft, clientRequestID: String) async throws -> ThreadBoardPost { throw ThreadBoardError.forbidden }
        func resolvePost(boardID: String, postID: String) async throws -> ThreadBoardPost { throw ThreadBoardError.forbidden }
    }

    private static let basePlan = ThreadBoardPlanDocument(
        boardID: "brd_a", revision: 2, goal: ThreadBoardGoal(title: "Ship", summary: "It is out"),
        outcomes: [ThreadBoardPlanOutcomeDraft(id: "o1", text: "One", channel: "ios", members: ["m1"]),
                   ThreadBoardPlanOutcomeDraft(id: "o2", text: "Two")]
    )

    private func makeEditor(_ store: PlanStore) async -> ThreadBoardPlanEditorModel {
        let editor = ThreadBoardPlanEditorModel(boardID: "brd_a", service: store, idGenerator: { "new-1" }, onSaved: { _ in })
        await editor.load()
        return editor
    }

    func testEditorSavesGoalEditsAdditionsAndRemovals() async {
        let store = PlanStore(Self.basePlan)
        let editor = await makeEditor(store)
        XCTAssertFalse(editor.canSave, "nothing changed yet")
        editor.goalTitle = " Ship it "
        editor.outcomes[0].text = "One, edited"
        editor.removeOutcome(id: "o2")
        editor.newOutcomeText = " Three "
        let saved = await editor.save()
        XCTAssertTrue(saved)
        let plan = await store.plan
        XCTAssertEqual(plan.revision, 3)
        XCTAssertEqual(plan.goal, ThreadBoardGoal(title: "Ship it", summary: "It is out"))
        XCTAssertEqual(plan.outcomes, [
            ThreadBoardPlanOutcomeDraft(id: "o1", text: "One, edited", channel: "ios", members: ["m1"]),
            ThreadBoardPlanOutcomeDraft(id: "new-1", text: "Three"),
        ])
        XCTAssertFalse(editor.isDirty)
    }

    func testEditorRefusesWhatTheHostRefuses() async {
        let editor = await makeEditor(PlanStore(Self.basePlan))
        editor.goalLine = ""
        XCTAssertNotNil(editor.problem, "a goal needs both parts")
        editor.goalTitle = ""
        XCTAssertNil(editor.problem, "no goal is allowed")
        XCTAssertTrue(editor.canSave)
        editor.goalTitle = String(repeating: "a", count: 201)
        editor.goalLine = "x"
        XCTAssertNotNil(editor.problem)
        editor.goalTitle = "Ship"
        editor.outcomes[1].text = "  "
        XCTAssertFalse(editor.canSave)
        editor.outcomes[1].text = String(repeating: "b", count: 501)
        XCTAssertFalse(editor.canSave)
        editor.outcomes = (0..<64).map { ThreadBoardPlanOutcomeDraft(id: "x\($0)", text: "t") }
        XCTAssertTrue(editor.canSave)
        editor.newOutcomeText = "one too many"
        XCTAssertFalse(editor.canSave)
    }

    func testAConflictKeepsBothSidesAndWaitsForThePerson() async {
        let store = PlanStore(Self.basePlan)
        let editor = await makeEditor(store)
        editor.outcomes[0].text = "One, mine"
        editor.newOutcomeText = "Mine"
        await store.replace(goal: ThreadBoardGoal(title: "Ship", summary: "Changed elsewhere"), outcomes: [
            ThreadBoardPlanOutcomeDraft(id: "o1", text: "One", channel: "web", members: ["m2"]),
            ThreadBoardPlanOutcomeDraft(id: "o9", text: "Theirs"),
        ])
        let first = await editor.save()
        XCTAssertFalse(first)
        XCTAssertEqual(editor.notice, "The plan changed. Review it before saving.")
        XCTAssertEqual(editor.goalLine, "Changed elsewhere")
        XCTAssertEqual(editor.outcomes, [
            ThreadBoardPlanOutcomeDraft(id: "o1", text: "One, mine", channel: "web", members: ["m2"]),
            ThreadBoardPlanOutcomeDraft(id: "o9", text: "Theirs"),
            ThreadBoardPlanOutcomeDraft(id: "new-1", text: "Mine"),
        ])
        let updates = await store.updates
        XCTAssertEqual(updates, 1, "a conflict never saves by itself")
        let second = await editor.save()
        XCTAssertTrue(second)
    }

    func testAConflictThatCannotBeReadKeepsTheEditsAndBlocksSave() async {
        let store = PlanStore(Self.basePlan)
        let editor = await makeEditor(store)
        editor.outcomes[0].text = "Mine"
        await store.replace(goal: nil, outcomes: [])
        await store.setReadFails(true)
        _ = await editor.save()
        XCTAssertTrue(editor.needsReload)
        XCTAssertFalse(editor.canSave)
        XCTAssertEqual(editor.outcomes[0].text, "Mine")
        await store.setReadFails(false)
        await editor.reviewLatest()
        XCTAssertFalse(editor.needsReload)
        XCTAssertEqual(editor.outcomes.map(\.text), ["Mine"], "an edited outcome survives its removal elsewhere")
        XCTAssertTrue(editor.canSave)
    }

    func testARetryAfterALostAnswerDoesNotDuplicateTheNewOutcome() {
        let mine = [ThreadBoardPlanOutcomeDraft(id: "o1", text: "One"), ThreadBoardPlanOutcomeDraft(id: "new-1", text: "Added")]
        XCTAssertEqual(ThreadBoardPlanEditorModel.rebase(base: [mine[0]], edited: mine, latest: mine), mine)
    }

    func testASavedPlanShowsOnTheBoardAndKeepsProgress() async throws {
        let store = PlanStore(Self.basePlan)
        let board = ThreadBoardViewModel(threadID: "a", service: store)
        await board.load()
        await board.refreshPlanAccess()
        XCTAssertTrue(board.canEditPlan)
        let editor = try XCTUnwrap(board.makePlanEditor())
        await editor.load()
        editor.goalTitle = "Shipped"
        editor.newOutcomeText = "Three"
        _ = await editor.save()
        XCTAssertEqual(board.snapshot?.goal?.title, "Shipped")
        XCTAssertEqual(board.snapshot?.outcomes.map(\.text), ["One", "Two", "Three"])
        XCTAssertEqual(board.snapshot?.outcomes.map(\.status), [.working, .working, .waiting])
        XCTAssertEqual(board.snapshot?.outcomes.first?.latestSeq, 7)
        XCTAssertEqual(board.visibleOutcomes.map(\.text), ["One", "Two", "Three"])
    }

    func testASaveThatEndsAfterAThreadSwitchLeavesTheNewBoardAlone() async throws {
        let store = PlanStore(Self.basePlan)
        let board = ThreadBoardViewModel(threadID: "a", service: store)
        await board.load()
        await board.refreshPlanAccess()
        let editor = try XCTUnwrap(board.makePlanEditor())
        await editor.load()
        editor.goalTitle = "Late"
        let reached = expectation(description: "save sent")
        await store.holdUpdates(reached)
        let save = Task { await editor.save() }
        await fulfillment(of: [reached], timeout: 20)
        await board.switchThread(to: "b")
        await store.release()
        _ = await save.value
        XCTAssertEqual(board.snapshot?.threadID, "b")
        XCTAssertEqual(board.snapshot?.goal?.title, "Ship")
    }

    func testAServiceWithoutPlanAccessOffersNoEditor() async {
        let board = ThreadBoardViewModel(threadID: "thr", service: PreviewThreadBoardService(allowGeneratedFallback: true))
        await board.load()
        await board.refreshPlanAccess()
        XCTAssertFalse(board.canEditPlan)
        XCTAssertNil(board.makePlanEditor())
        XCTAssertNil(board.liveWork)
    }

    /// Open thread closes the board from a plain main queue turn. An isolated deinit aborts there on iOS 26.0.
    func testTheBoardModelCanBeReleasedOutsideATask() {
        let released = expectation(description: "released")
        DispatchQueue.main.async {
            _ = ThreadBoardViewModel(threadID: "x", service: PreviewThreadBoardService())
            DispatchQueue.main.async { released.fulfill() }
        }
        wait(for: [released], timeout: 10)
    }

    // MARK: - P1-42 live work

    /// The host sends the plan again when the editor opens and after a save, without any progress.
    func testAPlanUpdateFromTheHostKeepsEachOutcomesProgress() async throws {
        let board = ThreadBoardViewModel(threadID: "a", service: PlanStore(Self.basePlan))
        await board.load()
        let shown = try XCTUnwrap(board.snapshot)
        board.applyLiveUpdate(.snapshotReplaced(shown.with(outcomes: [
            ThreadBoardOutcome(id: "o1", text: "One, renamed", channel: "ios"), ThreadBoardOutcome(id: "o9", text: "New"),
        ])))
        XCTAssertEqual(board.snapshot?.outcomes, [
            ThreadBoardOutcome(id: "o1", text: "One, renamed", status: .working, channel: "ios", latestSeq: 7),
            ThreadBoardOutcome(id: "o9", text: "New"),
        ])
        board.applyLiveUpdate(.snapshotReplaced(shown.with(outcomes: [ThreadBoardOutcome(id: "o1", text: "One", status: .done, latestSeq: 9)])))
        XCTAssertEqual(board.snapshot?.outcomes.first?.status, .done, "real progress still arrives")
    }

    /// Without a post, Working comes only from an assigned member. It ends when that member stops.
    func testAnOutcomeStopsShowingWorkingWhenItsMemberStops() async throws {
        let board = ThreadBoardViewModel(threadID: "a", service: PlanStore(Self.basePlan))
        await board.load()
        func shown(_ outcome: ThreadBoardMemberStatus, member: ThreadBoardMemberStatus) throws -> ThreadBoardSnapshot {
            try XCTUnwrap(board.snapshot).with(
                outcomes: [ThreadBoardOutcome(id: "o5", text: "Five", status: outcome)],
                members: [ThreadBoardMember(id: "m1", alias: "worker", status: member)]
            )
        }
        board.applyLiveUpdate(.snapshotReplaced(try shown(.working, member: .working)))
        board.applyLiveUpdate(.snapshotReplaced(try shown(.waiting, member: .working)))
        XCTAssertEqual(board.snapshot?.outcomes.first?.status, .working, "the member still works")
        board.applyLiveUpdate(.snapshotReplaced(try shown(.waiting, member: .waiting)))
        XCTAssertEqual(board.snapshot?.outcomes.first?.status, .waiting)
    }

    func testTheOtherVersionOfAFieldBothSidesChangedIsShown() async {
        let store = PlanStore(Self.basePlan)
        let editor = await makeEditor(store)
        editor.goalTitle = "Mine"
        editor.outcomes[0].text = "My one"
        editor.outcomes[1].text = "My two"
        await store.replace(goal: ThreadBoardGoal(title: "Theirs", summary: "It is out"), outcomes: [
            ThreadBoardPlanOutcomeDraft(id: "o1", text: "Their one"),
        ])
        _ = await editor.save()
        XCTAssertEqual(editor.goalTitle, "Mine")
        XCTAssertEqual(editor.changedElsewhere[ThreadBoardPlanEditorModel.goalTitleField], "Changed elsewhere to “Theirs”.")
        XCTAssertNil(editor.changedElsewhere[ThreadBoardPlanEditorModel.goalLineField])
        XCTAssertEqual(editor.changedElsewhere["o1"], "Changed elsewhere to “Their one”.")
        XCTAssertEqual(editor.changedElsewhere["o2"], "Removed elsewhere.")
        editor.goalTitle = ""
        XCTAssertNotNil(editor.problem)
        XCTAssertEqual(editor.message, editor.problem, "why Save is off comes before an older notice")
        editor.goalTitle = "Mine"
        let saved = await editor.save()
        XCTAssertTrue(saved)
        XCTAssertTrue(editor.changedElsewhere.isEmpty)
    }

    // MARK: - P1-42 live work

    private func startRun(_ run: String?, on wire: Wire) {
        var card: [String: Any] = ["id": "thr-worker", "kind": "thread", "title": "Worker", "status": run == nil ? "idle" : "running", "updatedAt": "2026-12-22T00:00:00Z"]
        if let run { card["activeRunId"] = run }
        wire.bridge.emitInboundFrame(environmentID: Self.env, socketID: wire.socket, rawJSON: LiveGoatCoreClientProjections.encodeJSON(["type": "card_changed", "card": card]))
    }

    private func targets(_ wire: Wire) async throws -> [String: ThreadBoardLiveWorkTarget] {
        let loaded = try await wire.service.liveWorkTargets(boardID: Self.boardID, memberIDs: ["bmb_1", "bmb_2"])
        return Dictionary(uniqueKeysWithValues: loaded.map { ($0.memberID, $0) })
    }

    func testLiveWorkFindsEachMembersThreadAndRun() async throws {
        let wire = try await makeWire()
        startRun("run-1", on: wire)
        try await openBoard(wire)
        let found = try await targets(wire)
        let worker = try XCTUnwrap(found["bmb_1"])
        XCTAssertEqual(worker.environmentID, Self.env)
        XCTAssertEqual(HostScopedThreadID.rawThreadID(from: worker.threadID), "thr-worker")
        XCTAssertEqual(worker.activeRunID, "run-1")
        XCTAssertTrue(worker.canStop)
        XCTAssertTrue(worker.canForceStop)
        let idle = try XCTUnwrap(found["bmb_2"], "an idle member can still be opened")
        XCTAssertFalse(idle.canStop)
        XCTAssertFalse(idle.canForceStop)
    }

    func testLiveWorkNeedsOperateScopeToStop() async throws {
        let wire = try await makeWire(scopes: ["orchestration:read"])
        startRun("run-1", on: wire)
        try await openBoard(wire)
        let found = try await targets(wire)
        let worker = try XCTUnwrap(found["bmb_1"])
        XCTAssertFalse(worker.canStop)
        XCTAssertFalse(worker.canForceStop)
    }

    func testStopAndForceStopReachTheMembersThread() async throws {
        let wire = try await makeWire()
        startRun("run-1", on: wire)
        try await openBoard(wire)
        let found = try await targets(wire)
        let worker = try XCTUnwrap(found["bmb_1"])
        try await wire.service.stopLiveWork(worker)
        _ = try await wire.service.forceStopLiveWork(worker)
        let stop = try XCTUnwrap(wire.sent().first { $0.name == "stop_thread" })
        XCTAssertEqual(stop.params["threadId"] as? String, "thr-worker")
        let change = try XCTUnwrap(wire.sent().first { $0.name == "orchestration_change" }?.params["request"] as? [String: Any])
        XCTAssertEqual(change["op"] as? String, "force_stop")
        XCTAssertEqual((change["input"] as? [String: Any])?["threadId"] as? String, "thr-worker")
        XCTAssertEqual((change["input"] as? [String: Any])?["runId"] as? String, "run-1")
    }

    func testAMemberOnAnUnknownMachineOffersNoAction() async throws {
        let wire = try await makeWire { name, _ in
            guard name == "members" else { return nil }
            return (true, #"{"boardAction":{"action":"members","result":{"members":[{"memberId":"bmb_0","threadKey":"thr-owner","active":true,"hostName":"studio"},{"memberId":"bmb_1","threadKey":"thr-worker","active":true,"hostName":"studio"},{"memberId":"bmb_2","threadKey":"thr-far","active":true,"hostName":"far-box"}]}}}"#, nil, nil)
        }
        try await openBoard(wire)
        let found = try await targets(wire)
        XCTAssertEqual(found["bmb_1"]?.canOpen, true)
        XCTAssertEqual(found["bmb_2"]?.canOpen, false)
        XCTAssertEqual(found["bmb_2"]?.canStop, false)
    }

    func testMemberThreadsAreAskedForOnce() async throws {
        let wire = try await makeWire()
        try await openBoard(wire)
        _ = try await wire.service.liveWorkTargets(boardID: Self.boardID, memberIDs: ["bmb_1", "gone"])
        _ = try await wire.service.liveWorkTargets(boardID: Self.boardID, memberIDs: ["bmb_1", "gone"])
        XCTAssertEqual(wire.sent().filter { $0.name == "members" }.count, 1, "a refresh on every workspace change stays local")
    }

    func testARunThatChangedIsNotStopped() async throws {
        let wire = try await makeWire()
        startRun("run-1", on: wire)
        try await openBoard(wire)
        let found = try await targets(wire)
        let worker = try XCTUnwrap(found["bmb_1"])
        startRun("run-2", on: wire)
        for work in [{ try await wire.service.stopLiveWork(worker) }, { _ = try await wire.service.forceStopLiveWork(worker) }] {
            do {
                try await work()
                XCTFail("a newer run must not be stopped")
            } catch { XCTAssertEqual(error as? ThreadBoardLiveWorkError, .runChanged) }
        }
        XCTAssertFalse(wire.sent().contains { ["stop_thread", "orchestration_change"].contains($0.name) })
    }

    private actor LiveWork: ThreadBoardLiveWorkControlling {
        var run: String? = "run-1"
        var stopped: [String] = []
        var response = ThreadForceStopResponse(status: "stopped")
        var fails = false
        func set(run: String?) { self.run = run }
        func set(response: ThreadForceStopResponse) { self.response = response }
        func set(fails: Bool) { self.fails = fails }
        func liveWorkTargets(boardID: String, memberIDs: [String]) async throws -> [ThreadBoardLiveWorkTarget] {
            memberIDs.map { ThreadBoardLiveWorkTarget(memberID: $0, environmentID: "e", threadID: "t-\($0)", activeRunID: run, canStop: run != nil, canForceStop: run != nil) }
        }
        func stopLiveWork(_ target: ThreadBoardLiveWorkTarget) async throws {
            if fails { throw ThreadBoardLiveWorkError.runChanged }
            stopped.append("stop \(target.threadID) \(target.activeRunID ?? "-")")
        }
        func forceStopLiveWork(_ target: ThreadBoardLiveWorkTarget) async throws -> ThreadForceStopResponse {
            stopped.append("force \(target.threadID) \(target.activeRunID ?? "-")")
            return response
        }
    }

    func testManageLiveWorkIsOffUntilAskedAndForceStopNeedsConfirmation() async throws {
        let service = LiveWork()
        let model = ThreadBoardLiveWorkModel(service: service)
        await model.refresh(boardID: "b", memberIDs: ["m"])
        XCTAssertFalse(model.isManaging)
        XCTAssertTrue(model.targets.isEmpty, "nothing loads while the section is closed")
        model.toggle()
        await model.refresh(boardID: "b", memberIDs: ["m"])
        await model.stop(memberID: "m")
        model.requestForceStop(memberID: "m", name: "Worker")
        let request = try XCTUnwrap(model.pendingForceStop)
        var done = await service.stopped
        XCTAssertEqual(done, ["stop t-m run-1"])
        await service.set(run: "run-2")
        await service.set(response: ThreadForceStopResponse(status: "stopped", outcome: "shared", sharedWithThreadIDs: ["x"]))
        await model.refresh(boardID: "b", memberIDs: ["m"])
        await model.confirmForceStop(request)
        done = await service.stopped
        XCTAssertEqual(done.last, "force t-m run-1", "the confirmed run is the one sent")
        XCTAssertEqual(model.notice?.title, "Turn stopped; the agent process kept running")
        XCTAssertTrue(model.busyMemberIDs.isEmpty)

        await service.set(response: ThreadForceStopResponse(status: "already_stopped"))
        await model.confirmForceStop(request)
        XCTAssertEqual(model.notice?.title, "Nothing to stop")
    }

    func testAFailedStopSaysSoAndLeavesTheActionUsable() async {
        let service = LiveWork()
        await service.set(fails: true)
        let model = ThreadBoardLiveWorkModel(service: service)
        model.toggle()
        await model.refresh(boardID: "b", memberIDs: ["m"])
        await model.stop(memberID: "m")
        XCTAssertEqual(model.notice?.message, "This thread's work changed. Check it and try again.")
        XCTAssertTrue(model.busyMemberIDs.isEmpty)
    }

    // MARK: - Rendered evidence

    private actor EvidenceBoard: ThreadBoardServiceProtocol, ThreadBoardPlanEditing, ThreadBoardLiveWorkControlling {
        func fetchBoard(threadID: String) async throws -> ThreadBoardSnapshot { PreviewThreadBoardService.sampleSnapshot(threadID: threadID) }
        func postMessage(boardID: String, draft: ThreadBoardPostDraft, clientRequestID: String) async throws -> ThreadBoardPost { throw ThreadBoardError.forbidden }
        func resolvePost(boardID: String, postID: String) async throws -> ThreadBoardPost { throw ThreadBoardError.forbidden }
        func canEditPlan(boardID: String) async -> Bool { true }
        func readPlan(boardID: String) async throws -> ThreadBoardPlanDocument {
            let board = PreviewThreadBoardService.sampleSnapshot()
            return ThreadBoardPlanDocument(boardID: boardID, revision: 1, goal: board.goal,
                                           outcomes: board.outcomes.map { ThreadBoardPlanOutcomeDraft(id: $0.id, text: $0.text, channel: $0.channel) })
        }
        func updatePlan(boardID: String, expectedRevision: UInt64, goal: ThreadBoardGoal?, outcomes: [ThreadBoardPlanOutcomeDraft]) async throws -> ThreadBoardPlanDocument { throw ThreadBoardPlanError.conflict }
        func liveWorkTargets(boardID: String, memberIDs: [String]) async throws -> [ThreadBoardLiveWorkTarget] {
            memberIDs.map {
                let runs = $0 != "bmb_design"
                return ThreadBoardLiveWorkTarget(memberID: $0, environmentID: "e", threadID: $0, activeRunID: runs ? "r" : nil, canStop: runs, canForceStop: runs)
            }
        }
        func stopLiveWork(_ target: ThreadBoardLiveWorkTarget) async throws {}
        func forceStopLiveWork(_ target: ThreadBoardLiveWorkTarget) async throws -> ThreadForceStopResponse { ThreadForceStopResponse(status: "stopped") }
    }

    /// Opt-in. Set TEST_RUNNER_GOAT_SNAPSHOT_DIR on the simulator.
    func testWriteBoardSnapshots() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_SNAPSHOT_DIR"], !path.isEmpty else {
            throw XCTSkip("Set GOAT_SNAPSHOT_DIR to render the board")
        }
        #if canImport(UIKit)
        let directory = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let service = EvidenceBoard()
        let board = ThreadBoardViewModel(threadID: "thr_wave11c_ios", service: service)
        await board.load()
        await board.refreshPlanAccess()
        board.liveWork?.toggle()
        await board.liveWork?.refresh(boardID: "b", memberIDs: board.visibleMembers.map(\.id))
        let editor = try XCTUnwrap(board.makePlanEditor())
        await editor.load()
        editor.outcomes[0].text = "Monochrome voice input bar, edited here"
        _ = await editor.save()
        let navigator = GoatNavigator(registry: GoatDestinationRegistry())
        for (theme, palette, scheme) in [("light", GoatColorPalette.light, ColorScheme.light), ("dark", GoatColorPalette.dark, ColorScheme.dark)] {
            let screens: [(String, AnyView)] = [
                ("board", AnyView(ThreadBoardSheet(viewModel: board, window: nil, onClose: {}).environment(navigator))),
                ("plan", AnyView(ThreadBoardPlanEditorView(model: editor))),
            ]
            for (name, screen) in screens {
                let size = CGSize(width: 402, height: 874)
                let controller = UIHostingController(rootView: screen.environment(\.goatPalette, palette).environment(\.colorScheme, scheme))
                let window = UIWindow(frame: CGRect(origin: .zero, size: size))
                window.overrideUserInterfaceStyle = scheme == .dark ? .dark : .light
                window.rootViewController = controller
                window.makeKeyAndVisible()
                controller.view.layoutIfNeeded()
                try await Task.sleep(for: .milliseconds(600)) // discipline-allow: test-fixed-sleep SwiftUI layout before headless capture; no child or deadline
                let image = UIGraphicsImageRenderer(size: size).image { context in
                    controller.view.layer.render(in: context.cgContext)
                }
                try XCTUnwrap(image.pngData()).write(to: directory.appendingPathComponent("b22-i9-\(name)-\(theme)-headless.png"))
                window.isHidden = true
            }
        }
        #else
        throw XCTSkip("Snapshot rendering needs UIKit")
        #endif
    }
}
