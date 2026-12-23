import XCTest
@testable import GoatMobileiOSCore

/// Build 27: closing terminals from the list, in bulk and from the terminal screen.
@MainActor
final class Build27TerminalCloseTests: XCTestCase {
    private static func session(
        _ id: String, _ status: TerminalStatus = .running, env: String = "mac", thread: String = "thr"
    ) -> TerminalSessionItem {
        TerminalSessionItem(
            sessionID: id, environmentID: env, threadID: thread, cwd: "/repo", status: status, metadata: TerminalMetadata(title: id, scrollbackLines: 0)
        )
    }

    private func list(_ sessions: [TerminalSessionItem], client: Build27TerminalClient) async -> ThreadsViewModel {
        client.sessions = sessions
        let model = ThreadsViewModel()
        await model.loadTerminals(client: client)
        return model
    }

    private func shown(_ model: ThreadsViewModel) -> [String] {
        model.scopedTerminalSessions(connectedMachineIDs: ["mac", "mini"]).map(\.sessionID)
    }

    private func badge(_ model: ThreadsViewModel) -> Int {
        ThreadsTerminalsModel.chipCount(model.scopedTerminalSessions(connectedMachineIDs: ["mac", "mini"]))
    }

    // MARK: The list

    func testARunningTerminalAsksAndCancelSendsNothing() async throws {
        let client = Build27TerminalClient()
        let model = await list([Self.session("t1"), Self.session("t2", .starting), Self.session("t3", .reconnecting)], client: client)
        for session in model.terminalSessions {
            await model.terminalCloses.requestClose(session, name: "build", machineName: "mac", client: client)
            XCTAssertEqual(model.terminalCloses.question?.sessions.map(\.sessionID), [session.sessionID])
            XCTAssertEqual(model.terminalCloses.question?.title, "Close terminal \"build\"?")
            model.terminalCloses.question = nil
        }
        XCTAssertEqual(client.closed, [])
        XCTAssertEqual(shown(model), ["t1", "t2", "t3"])
    }

    func testAnEndedTerminalClosesAtOnce() async {
        let client = Build27TerminalClient()
        let model = await list([Self.session("t1", .exited), Self.session("t2", .error)], client: client)
        for session in model.terminalSessions {
            await model.terminalCloses.requestClose(session, name: "x", machineName: nil, client: client)
        }
        XCTAssertNil(model.terminalCloses.question)
        XCTAssertEqual(client.closed, ["t1", "t2"])
        XCTAssertEqual(shown(model), [])
    }

    func testTheRowAndTheBadgeGoBeforeTheComputerAnswers() async throws {
        let client = Build27TerminalClient()
        let model = await list([Self.session("t1"), Self.session("t2"), Self.session("t3")], client: client)
        XCTAssertEqual(badge(model), 3)
        client.holdsClose = true
        await model.terminalCloses.requestClose(model.terminalSessions[0], name: "x", machineName: nil, client: client)
        let question = try XCTUnwrap(model.terminalCloses.question)
        let closing = Task { await model.terminalCloses.confirm(question, client: client) }
        await waitUntilPolled("the request") { client.isHolding }
        XCTAssertEqual(badge(model), 2)
        // A list that still has it arrives in the meantime.
        await model.loadTerminals(client: client)
        XCTAssertEqual(shown(model), ["t2", "t3"])
        // Another tap does nothing.
        await model.terminalCloses.requestClose(Self.session("t1"), name: "x", machineName: nil, client: client)
        XCTAssertNil(model.terminalCloses.question)
        client.releaseClose()
        await closing.value
        XCTAssertEqual(client.closed, ["t1"])
        XCTAssertEqual(shown(model), ["t2", "t3"])
    }

    func testARefusedCloseBringsTheRowBackWithRetry() async throws {
        let client = Build27TerminalClient()
        let model = await list([Self.session("t1", .exited)], client: client)
        client.failing = ["t1"]
        await model.terminalCloses.requestClose(model.terminalSessions[0], name: "x", machineName: nil, client: client)
        XCTAssertEqual(shown(model), ["t1"])
        let failure = try XCTUnwrap(model.terminalCloses.failure)
        client.failing = []
        await model.terminalCloses.retry(failure, client: client)
        XCTAssertEqual(shown(model), [])
    }

    func testTryingTheEndedOnesAgainLeavesOneThatStartedSince() async throws {
        let client = Build27TerminalClient()
        let model = await list([Self.session("t1", .exited), Self.session("t2", .exited)], client: client)
        client.failing = ["t1", "t2"]
        model.terminalCloses.requestCloseEnded(model.terminalSessions, machineNames: [:])
        await model.terminalCloses.confirm(try XCTUnwrap(model.terminalCloses.question), client: client)
        client.failing = []
        model.terminalSessions = [Self.session("t1", .running), Self.session("t2", .exited)]
        await model.terminalCloses.retry(try XCTUnwrap(model.terminalCloses.failure), client: client)
        XCTAssertEqual(client.closed, ["t2"])
        XCTAssertEqual(shown(model), ["t1"])
    }

    func testATerminalClosedOnItsScreenLeavesTheListAtOnce() async {
        let client = Build27TerminalClient()
        let model = await list([Self.session("t1"), Self.session("t2")], client: client)
        // The list names the thread by its host, the screen may not.
        let onScreen = Self.session("t1", thread: HostScopedThreadID.format(environmentID: "mac", threadID: "thr"))
        model.noteTerminalsChanged(Notification(name: .goatLiveTerminalsDidChange, object: onScreen))
        XCTAssertEqual(shown(model), ["t2"])
        XCTAssertEqual(badge(model), 1)
        model.noteTerminalsChanged(Notification(name: .goatLiveTerminalsDidChange))
        XCTAssertEqual(shown(model), ["t2"])
    }

    func testATerminalThatStartedAgainAsksAfterAll() async {
        let client = Build27TerminalClient()
        let model = await list([Self.session("t1", .exited)], client: client)
        let tapped = model.terminalSessions[0]
        client.onAccess = { model.terminalSessions = [Self.session("t1", .running)] }
        await model.terminalCloses.requestClose(tapped, name: "x", machineName: nil, client: client)
        XCTAssertEqual(client.closed, [])
        XCTAssertNotNil(model.terminalCloses.question)
    }

    func testWithoutPermissionNoRequestIsSent() async {
        let client = Build27TerminalClient()
        client.canOperate = false
        let model = await list([Self.session("t1", .exited)], client: client)
        XCTAssertTrue(model.terminalCloses.canClose(model.terminalSessions[0]))
        await model.terminalCloses.loadAccess(environmentIDs: ["mac"], client: client)
        XCTAssertFalse(model.terminalCloses.canClose(model.terminalSessions[0]))
        await model.terminalCloses.requestClose(model.terminalSessions[0], name: "x", machineName: "Studio", client: client)
        XCTAssertEqual(client.closed, [])
        XCTAssertEqual(model.terminalCloses.failure?.message.contains("Studio"), true)
        XCTAssertEqual(model.terminalCloses.failure?.sessions, [])
        XCTAssertEqual(shown(model), ["t1"])
    }

    func testClosingAllEndedKeepsOnlyTheFailures() async throws {
        let client = Build27TerminalClient()
        let model = await list([
            Self.session("t1", .exited), Self.session("t2", .error, env: "mini"), Self.session("t3", .exited), Self.session("t4"),
        ], client: client)
        client.failing = ["t3"]
        model.terminalCloses.requestCloseEnded(model.terminalSessions, machineNames: ["mac": "Studio", "mini": "Mini"])
        let question = try XCTUnwrap(model.terminalCloses.question)
        XCTAssertEqual(question.sessions.map(\.sessionID), ["t1", "t2", "t3"])
        XCTAssertTrue(question.message.contains("Mini, Studio"))
        await model.terminalCloses.confirm(question, client: client)
        XCTAssertEqual(shown(model), ["t3", "t4"])
        XCTAssertEqual(model.terminalCloses.failure?.title, "Couldn't close terminals: 1")
        XCTAssertEqual(badge(model), 1)
    }

    func testTheChipStaysWithoutANumberAtZero() {
        XCTAssertNil(ThreadsFilterRow.terminalsBadge(0))
        XCTAssertNil(ThreadsFilterRow.terminalsBadge(nil))
        XCTAssertEqual(ThreadsFilterRow.terminalsBadge(3), 3)
        XCTAssertTrue(ThreadsViewModel().showsTerminalsChip(terminalRouteAvailable: true))
    }

    // MARK: Late lists

    private func stored(_ id: String) -> LiveStoredTerminalSession {
        LiveStoredTerminalSession(
            transportEnvironmentID: "mac", remoteMachine: nil, wireThreadID: "thr", fullThreadID: "thr", rawTerminalID: id, item: Self.session(id)
        )
    }

    func testAListAskedForBeforeTheCloseCannotBringItBack() {
        let store = LiveTerminalSessionStore()
        func answer(_ ticket: LiveTerminalSessionStore.ListTicket) -> [String] {
            store.reconcile(transportEnvironmentID: "mac", remoteNodeID: nil, wireThreadID: "thr", entries: [stored("t1"), stored("t2")], ticket: ticket)
                .map(\.rawTerminalID).sorted()
        }
        XCTAssertEqual(answer(store.beginList()), ["t1", "t2"])
        let early = store.beginList()
        store.close(compositeKey: stored("t1").compositeKey)
        XCTAssertEqual(answer(early), ["t2"])
        XCTAssertEqual(store.allEntries().map(\.rawTerminalID), ["t2"])
        XCTAssertEqual(answer(store.beginList()), ["t1", "t2"], "a restarted host counts its terminals from the start again")
    }

    func testTheLiveListForgetsATerminalClosedWhileItWasAsked() async throws {
        let stack = try await Build27LiveStack.make(["env"])
        let list = LiveGoatCoreClientProjections.encodeJSON(["terminals": [["terminalId": "t1", "threadId": "thr", "cwd": "/", "live": true]]])
        stack.bridge.rpcResponder = { method, _ in (true, method == "terminal_list" ? list : "{}", nil) }
        let first = try await stack.client.loadTerminalSnapshot(threadID: "thr")
        let id = try XCTUnwrap(first.sessions.first?.sessionID)
        let client = stack.client
        let store = client.frames.botSettings.terminalSessions
        let key = try XCTUnwrap(store.allEntries().first?.compositeKey)
        stack.bridge.rpcResponder = { method, _ in
            if method == "terminal_list" { store.close(compositeKey: key) }
            return (true, method == "terminal_list" ? list : "{}", nil)
        }
        let late = try await client.loadTerminalSnapshot(threadID: "thr")
        XCTAssertEqual(late.sessions, [])
        XCTAssertNil(client.cachedTerminalSession(id: id))
    }

    func testALateListLeavesANewTerminalWithTheSameID() {
        let store = LiveTerminalSessionStore()
        store.upsert(stored("t1"))
        let early = store.beginList()
        store.close(compositeKey: stored("t1").compositeKey)
        store.upsert(stored("t1"))
        store.reconcile(transportEnvironmentID: "mac", remoteNodeID: nil, wireThreadID: "thr", entries: [stored("t1")], ticket: early)
        XCTAssertEqual(store.allEntries().map(\.rawTerminalID), ["t1"])
    }

    func testARosterAskedForBeforeTheCloseIsDropped() async {
        let client = Build27TerminalClient()
        let model = await list([Self.session("t1", .exited), Self.session("t2")], client: client)
        client.holdsList = true
        let late = Task { await model.loadTerminals(client: client) }
        await waitUntilPolled("the list") { client.isHolding }
        await model.terminalCloses.requestClose(model.terminalSessions[0], name: "x", machineName: nil, client: client)
        client.releaseClose()
        await late.value
        XCTAssertEqual(client.closed, ["t1"])
        XCTAssertEqual(shown(model), ["t2"])
    }

    /// Two hubs reach the same computer and one of them lost it. The other one's list says nothing about the refused close.
    func testARefusedCloseBehindAHubAsksThatHub() async throws {
        let stack = try await Build27LiveStack.make(["hub-a", "hub-b"])
        func fleet(_ hub: String, reaches: Bool) {
            let own: [String: Any] = ["status": ["machine": ["nodeId": "node-\(hub)", "name": hub], "state": "online", "enabled": true]]
            let far: [String: Any] = [
                "penNodeId": "far", "status": ["machine": ["nodeId": "far", "name": "Far"], "state": "online", "enabled": true],
            ]
            stack.emit(hub, ["type": "fleet", "homeNodeId": "node-\(hub)", "machines": reaches ? [own, far] : [own]])
        }
        let list = LiveGoatCoreClientProjections.encodeJSON(["terminals": [["terminalId": "t1", "threadId": "thr", "cwd": "/", "live": true]]])
        fleet("hub-a", reaches: true)
        stack.bridge.rpcResponder = { method, _ in (true, method == "terminal_list" ? list : "{}", nil) }
        let listed = try await stack.client.loadTerminalSnapshot(threadID: "hub-a::goat2-remote:far:thr")
        let id = try XCTUnwrap(listed.sessions.first?.sessionID)
        fleet("hub-a", reaches: false)
        fleet("hub-b", reaches: true)

        stack.bridge.rpcResponder = { method, _ in
            if method == "terminal_list" { return (true, list, nil) }
            return (false, nil, "machine_unreachable")
        }
        do {
            _ = try await stack.client.closeTerminalSession(sessionID: id)
            XCTFail("the terminal still runs")
        } catch {}
        XCTAssertEqual(stack.client.frames.botSettings.terminalSessions.allItems().map(\.sessionID).contains(id), true)
        XCTAssertEqual(stack.bridge.recordedRPCs.last?.environmentID, "hub-a")

        // The hub that was asked lists it no more, so it is closed as the person wanted.
        stack.bridge.rpcResponder = { method, _ in
            if method == "terminal_list" { return (true, #"{"terminals":[]}"#, nil) }
            return (false, nil, "terminal_not_found")
        }
        _ = try await stack.client.closeTerminalSession(sessionID: id)
        XCTAssertEqual(stack.client.frames.botSettings.terminalSessions.allItems().map(\.sessionID).contains(id), false)
    }

    /// Two computers count their terminals the same way.
    func testTheCloseNamesItsComputerAndThread() async throws {
        let stack = try await Build27LiveStack.make(["mac", "mini"])
        stack.bridge.rpcResponder = { method, params in
            let thread = LiveGoatCoreClientProjections.parseJSONObject(params)?["threadId"] as? String ?? ""
            return (true, method == "terminal_list" ? LiveGoatCoreClientProjections.encodeJSON(
                ["terminals": [["terminalId": "t7", "threadId": thread, "cwd": "/", "live": true]]]
            ) : "{}", nil)
        }
        _ = try await stack.client.loadTerminalSnapshot(threadID: HostScopedThreadID.format(environmentID: "mac", threadID: "thr-a"))
        let mini = try await stack.client.loadTerminalSnapshot(threadID: HostScopedThreadID.format(environmentID: "mini", threadID: "thr-b"))
        _ = try await stack.client.closeTerminalSession(sessionID: try XCTUnwrap(mini.sessions.first?.sessionID))
        let sent = stack.bridge.recordedRPCs.filter { $0.method == "terminal_close" }
        XCTAssertEqual(sent.map(\.environmentID), ["mini"])
        let params = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(try XCTUnwrap(sent.first?.paramsJSON)))
        XCTAssertEqual(params["threadId"] as? String, "thr-b")
        XCTAssertEqual(params["terminalId"] as? String, "t7")
    }

    // MARK: The terminal screen

    private func screen(_ sessions: [TerminalSessionItem], open: String) async -> (TerminalViewModel, Build27TerminalClient) {
        let client = Build27TerminalClient()
        client.sessions = sessions
        client.active = open
        let model = TerminalViewModel(threadID: nil, client: client)
        await model.loadRoute()
        return (model, client)
    }

    func testAfterACloseOnlyTheSameThreadAndComputerAreOpened() async {
        let others = [Self.session("t2", env: "mini"), Self.session("t3", thread: "other"), Self.session("t4", .exited)]
        let (last, _) = await screen([Self.session("t1")] + others, open: "t1")
        XCTAssertTrue(last.canClose)
        await last.closeTerminal()
        XCTAssertTrue(last.exitRequested)
        XCTAssertFalse(last.sessions.contains { $0.environmentID == "mini" || $0.threadID == "other" })

        let (model, client) = await screen([Self.session("t1"), Self.session("t5")] + others, open: "t5")
        await model.closeTerminal()
        XCTAssertEqual(client.closed, ["t5"])
        XCTAssertFalse(model.exitRequested)
        XCTAssertEqual(model.activeSession?.sessionID, "t1")
    }

    func testTheScreenTellsTheListWhichTerminalItClosed() async {
        let (model, _) = await screen([Self.session("t1")], open: "t1")
        let told = expectation(forNotification: .goatLiveTerminalsDidChange, object: nil) {
            ($0.object as? TerminalSessionItem)?.sessionID == "t1"
        }
        await model.closeTerminal()
        await fulfillment(of: [told], timeout: 2)
    }

    func testAShellThatExitsLeavesOtherThreadsAlone() async {
        let (model, _) = await screen([Self.session("t1", .exited), Self.session("t2", env: "mini")], open: "t1")
        await model.activeSessionExited()
        XCTAssertTrue(model.exitRequested)
    }

    func testOnlyALiveTerminalAsksBeforeItCloses() {
        let asks: [TerminalStatus: Bool] = [.running: true, .starting: true, .reconnecting: true, .exited: false, .error: false, .closed: false]
        for (status, expected) in asks { XCTAssertEqual(Self.session("t", status).asksBeforeClose, expected, status.rawValue) }
        // The program failed, and its shell still runs.
        var failed = Self.session("t")
        failed.programState = TerminalProgramState(wire: ["kind": "error"])
        XCTAssertTrue(failed.asksBeforeClose)
    }
}

/// Terminals of several computers, with a close that can wait or fail.
final class Build27TerminalClient: GoatCoreClientForwarding, @unchecked Sendable {
    private let base = PreviewGoatCoreClient()
    func forwardingTarget(operation: String) async throws -> any GoatCoreClientProtocol { base }
    var readyForwardingTarget: (any GoatCoreClientProtocol)? { base }

    var sessions: [TerminalSessionItem] = []
    var active: String?
    var closed: [String] = []
    var failing: Set<String> = []
    var canOperate = true
    var holdsClose = false
    /// The next list is made now and arrives after releaseClose.
    var holdsList = false
    var onAccess: (@MainActor () -> Void)?
    private var held: CheckedContinuation<Void, Never>?
    var isHolding: Bool { held != nil }

    func releaseClose() {
        held?.resume()
        held = nil
    }

    private var snapshot: TerminalSnapshot { TerminalSnapshot(revision: 1, activeSessionID: active, sessions: sessions) }

    func loadTerminalSnapshot(threadID: String?) async throws -> TerminalSnapshot {
        let answer = snapshot
        if holdsList {
            holdsList = false
            await withCheckedContinuation { held = $0 }
        }
        return answer
    }

    func terminalAccess(environmentID: String) async throws -> TerminalAccess {
        if let onAccess { await onAccess() }
        return TerminalAccess(canRead: true, canOperate: canOperate, isMac: true)
    }

    func openTerminal(threadID: String?, terminalID: String) async throws -> TerminalSnapshot {
        active = terminalID
        return snapshot
    }

    func closeTerminalSession(sessionID: String) async throws -> TerminalSnapshot {
        if holdsClose { await withCheckedContinuation { held = $0 } }
        if failing.contains(sessionID) { throw GoatCoreError.rpcFailure(message: "refused") }
        closed.append(sessionID)
        sessions.removeAll { $0.sessionID == sessionID }
        active = sessions.first?.sessionID
        return snapshot
    }
}
