import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 33, lane 10: the limits around the fast recovery. What the person sees is in `Build33DeadSocketTests`.
@MainActor
final class Build33FastRecoveryTests: XCTestCase {
    private func probes(_ host: SlowNetHost) -> Int {
        host.bridge.inner.rawFramesSent.filter { $0.text.contains("subscribe_host_status") && $0.text.contains("probe-fg-") }.count
    }

    private func quiet(_ host: SlowNetHost) async {
        for _ in 0..<3 { await host.client.waitForDrainIdle() }
    }

    // MARK: Probes of a slow socket

    func testTheDefaultsOfTheWatchdog() {
        XCTAssertEqual(LiveFastRecovery.watchdogInterval, 5)
        XCTAssertEqual(LiveFastRecovery.pendingDialTimeout, 8)
        XCTAssertEqual(LiveFastRecovery.probeTimeout, 3)
        XCTAssertEqual(LiveFastRecovery.slowProbeSpacing, 5)
    }

    func testManySlowReadsAskTheSocketOnce() async throws {
        let host = try await SlowNetHost()
        host.client.connectionRecovery.updateIntervals { $0.slowProbeSpacing = 60; $0.slowProbeTimeout = 60 }
        for _ in 0..<5 { host.client.probeIfSlow(environmentID: "env-1") }
        await quiet(host)
        XCTAssertEqual(probes(host), 1)
        host.emit(["type": "host_status", "status": [:]])
        await eventually("The probe ends") { !host.client.hasActiveForegroundProbeForTesting }
        host.client.probeIfSlow(environmentID: "env-1")
        await quiet(host)
        XCTAssertEqual(probes(host), 1, "Not again within the spacing")

        host.client.connectionRecovery.updateIntervals { $0.slowProbeSpacing = 0 }
        host.client.probeIfSlow(environmentID: "env-1")
        await quiet(host)
        XCTAssertEqual(probes(host), 2)
        XCTAssertFalse(host.bridge.inner.closedSockets.contains(host.socketID))
        host.client.handleSceneDidEnterBackground()
    }

    func testAnotherMachineIsNotAsked() async throws {
        let host = try await SlowNetHost()
        host.client.probeIfSlow(environmentID: "env-other")
        await quiet(host)
        XCTAssertEqual(probes(host), 0)
    }

    /// A large page on a slow link holds the answer back. Closing the socket again after the same time would never let it through.
    func testAProbeWaitsLongerAfterAClosureUntilAPageArrives() async throws {
        let host = try await SlowNetHost(), state = host.client.connectionRecovery
        func wait() -> TimeInterval { state.probeTimeout(3, environmentID: "env-1") }
        XCTAssertEqual(wait(), 3)
        var waits: [TimeInterval] = []
        for _ in 0..<5 { state.noteProbeClosure(environmentID: "env-1"); waits.append(wait()) }
        XCTAssertEqual(waits, [6, 12, 24, 30, 30])
        XCTAssertEqual(state.probeTimeout(3, environmentID: "env-2"), 3, "Another machine's link is its own")
        host.bridge.setLog(SlowNetHost.messages(1...2))
        await host.screen().load()
        XCTAssertEqual(wait(), 3)
    }

    /// The closure itself makes the next probe wait longer.
    func testAClosedSocketMakesTheNextProbePatient() async throws {
        let host = try await SlowNetHost()
        host.client.connectionRecovery.updateIntervals { $0.slowProbeTimeout = 0.1 }
        host.client.probeIfSlow(environmentID: "env-1")
        await eventually("The silent socket is closed") { host.bridge.inner.closedSockets.contains(host.socketID) }
        await quiet(host)
        XCTAssertEqual(host.client.connectionRecovery.probeTimeout(3, environmentID: "env-1"), 6)
        host.client.handleSceneDidEnterBackground()
    }

    func testNothingIsAskedInTheBackground() async throws {
        let host = try await SlowNetHost()
        host.client.handleSceneDidEnterBackground()
        host.client.probeIfSlow(environmentID: "env-1")
        await quiet(host)
        XCTAssertEqual(probes(host), 0)
        XCTAssertFalse(host.client.hasConnectionHeartbeatForTesting)
        XCTAssertFalse(host.client.hasActiveForegroundWatchdogForTesting)
    }

    func testAReadThatEndsInTimeAsksNothing() async throws {
        let host = try await SlowNetHost()
        host.client.connectionRecovery.updateIntervals { $0.stallDelay = 0.05 }
        host.client.watchForStall(environmentID: "env-1").cancel()
        let late = host.client.watchForStall(environmentID: "env-1")
        await late.value
        await quiet(host)
        XCTAssertEqual(probes(host), 1, "Only the read that still waits")
        host.client.handleSceneDidEnterBackground()
    }

    // MARK: Tries of a slow page

    private func slowThread() async throws -> (SlowNetHost, ThreadDetailViewModel) {
        let host = try await SlowNetHost()
        host.bridge.savePage("thr-1", SlowNetHost.page(SlowNetHost.messages(1...3)))
        host.bridge.setLog(SlowNetHost.messages(1...5))
        host.bridge.answersPages = false
        let vm = host.screen()
        vm.opening.slowRetry.delay = { _ in .milliseconds(20) }
        return (host, vm)
    }

    /// The machine ended the feed, so no frame ever says that the connection works again.
    func testASlowThreadOnScreenIsTriedAgainOnTheSameSocket() async throws {
        let (host, vm) = try await slowThread()
        vm.opening.slowRetry.setVisible(true)
        await vm.load()
        XCTAssertEqual(vm.opening.failure?.kind, .slow)
        await eventually("It is tried more than once") { host.bridge.newestPages.count >= 3 }
        host.bridge.answersPages = true
        await eventually("The new messages show") { vm.messages.count == 5 }
        XCTAssertEqual(vm.contentState, .live)
        XCTAssertEqual(vm.opening.slowRetry.attempts, 0)
    }

    func testAColdThreadIsTriedAgainToo() async throws {
        let (host, vm) = try await slowThread()
        try host.bridge.removeThreadBaseline(environmentID: "env-1", threadID: "thr-1")
        vm.opening.slowRetry.setVisible(true)
        await vm.load()
        guard case .failed = vm.loadState else { return XCTFail("Nothing to show yet: \(vm.loadState)") }
        host.bridge.answersPages = true
        await eventually("The messages show") { vm.messages.count == 5 }
    }

    func testAThreadThatIsNotOnScreenWaitsForTheReturn() async throws {
        let (host, vm) = try await slowThread()
        await vm.load()
        try await Task.sleep(for: .milliseconds(200))  // discipline-allow: test-fixed-sleep a set time in which nothing may happen
        XCTAssertEqual(host.bridge.newestPages.count, 1)
        host.bridge.answersPages = true
        vm.opening.slowRetry.setVisible(true)
        await eventually("The new messages show") { vm.messages.count == 5 }
    }

    func testTheWaitGrowsToEightSeconds() {
        XCTAssertEqual((1...6).map(ThreadSlowRetry().delay), [1, 2, 4, 8, 8, 8].map { .seconds($0) })
    }

    /// The workspace changes many times a second. Only the first change on a new socket asks for the page.
    func testANewSocketIsAskedOnce() async throws {
        let (host, vm) = try await slowThread()
        await vm.load()
        host.client.threadOpens.timing.pageTimeout = .seconds(60)
        host.client.threadOpens.timing.activePageTimeout = .seconds(60)
        host.client.lock.withLock { host.client.socketIDByEnv["env-1"] = "sock-new" }
        for _ in 0..<20 { vm.syncSocketStatus() }
        await eventually("The new socket is asked") { host.bridge.newestPages.count == 2 }
        for _ in 0..<20 { vm.syncSocketStatus() }
        try await Task.sleep(for: .milliseconds(300))  // discipline-allow: test-fixed-sleep a set time in which nothing may happen
        XCTAssertEqual(host.bridge.newestPages.count, 2)
        host.bridge.answersPages = true
        host.bridge.answerHeldPages()
        await eventually("The new messages show") { vm.messages.count == 5 }
    }

    // MARK: Bot chats

    /// Changes come many times a second, so they still leave a part of the wait. Only a new connection does not.
    func testOnlyANewConnectionEndsTheWaitAtOnce() async {
        let connection = Build24Box<String?>("a")
        let isBack: @Sendable () -> Bool = { connection.value.map { $0 != "a" } ?? false }
        let ended = Build24Box<Bool?>(nil)
        let waiting = Task { ended.value = await GoatBotChatRecovery.pause(.seconds(600), GoatBotWorkspaceChanges(), isBack: isBack) }
        for value in ["a", nil, "a"] as [String?] {
            connection.value = value
            NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil)
            try? await Task.sleep(for: .milliseconds(120))  // discipline-allow: test-fixed-sleep a set time in which nothing may happen
            XCTAssertNil(ended.value)
        }
        connection.value = "b"
        NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil)
        await eventually("The wait ends") { ended.value != nil }
        XCTAssertEqual(ended.value, true)
        await waiting.value
    }

    /// The old connection's failure can arrive after the new connection.
    func testAConnectionThatIsAlreadyThereNeedsNoChange() async {
        let isBack = await GoatBotChatRecovery.pause(.seconds(600), GoatBotWorkspaceChanges(), isBack: { true })
        XCTAssertTrue(isBack)
    }

    /// The same for the reads behind an open chat's live stream.
    func testTheLiveStreamReadsAgainAtOnceOnANewConnection() async {
        let connection = Build24Box<String?>("a"), reads = Build24Box(0)
        let reloads = GoatBotChatReloads(retryAfter: { _ in .seconds(600) }, connection: { connection.value }) {
            reads.value += 1
            // Only the first read fails, whatever the test did meanwhile.
            return reads.value > 1
        }
        reloads.request(after: .zero)
        await eventually("The first read fails") { reads.value == 1 }
        connection.value = "b"
        NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil)
        await eventually("It reads again") { reads.value == 2 }
        reloads.end()
    }

    func testNothingWaitsInTheBackground() async {
        let calls = Build31SyncCalls(), model = Build31BotHost.model(calls)
        model.recovery.delay = { _ in .milliseconds(50) }
        await calls.set(load: .failure(GoatCoreError.environmentOffline(environmentID: "env-home")))
        await model.loadChat(generation: model.generation)
        model.noteScene(isBackground: true, isActive: false)
        let before = await calls.loads
        try? await Task.sleep(for: .milliseconds(300))  // discipline-allow: test-fixed-sleep a set time in which nothing may happen
        let after = await calls.loads
        XCTAssertEqual(before, after)
        await calls.set(load: .success("Hello"))
        model.noteScene(isBackground: false, isActive: true)
        await eventually("The return reads the chat") { model.rows.map(\.text) == ["Hello"] }
        model.cancelAllTasks()
    }

    /// A read from before a reconnect can be answered after the read that followed it. The next page then starts further on than the
    /// chat reaches, and nothing may hide that lines between are missing.
    func testAnOvertakenAnswerLeavesNoHiddenHole() {
        let model = Build31BotHost.model(Build31SyncCalls())
        func page(_ lines: ClosedRange<Int>) -> GoatBotChatSnapshot {
            var page = GoatBotChatSnapshot(
                botID: Build31BotHost.botID, chatID: Build31BotHost.chatID,
                rows: lines.map { line in
                    var row = GoatBotChatRow(id: "\(line)", kind: .bot, text: "\(line)", createdAt: Date(timeIntervalSince1970: Double(line)))
                    row.origin = GoatBotRowOrigin(seq: UInt64(line))
                    return row
                },
                hasMoreHistory: true, oldestSeq: UInt64(lines.lowerBound)
            )
            page.isWindow = true
            page.newestSeq = UInt64(lines.upperBound)
            return page
        }
        model.apply(snapshot: page(1...12))
        model.apply(snapshot: page(10...50))
        XCTAssertEqual(model.rows.map(\.text), (1...50).map(String.init))
        model.apply(snapshot: page(1...12))
        XCTAssertEqual(model.rows.map(\.text), (1...12).map(String.init))
        model.apply(snapshot: page(44...50))
        XCTAssertEqual(model.rows.map(\.text), (44...50).map(String.init), "Not 12 followed by 44. Scrolling up reads the rest")
        XCTAssertTrue(model.hasOlderHistory)
    }

    /// The computer works, only its page takes long. The chat keeps its connection.
    func testASlowPageOfAWorkingComputerKeepsTheConnection() async throws {
        let host = Build31BotHost()
        host.addTurns(1...2)
        let client = try await host.connect(), model = Build31BotHost.model(client)
        client.connectionRecovery.updateIntervals { $0.stallDelay = 0.05; $0.slowProbeTimeout = 5 }
        let socket = try XCTUnwrap(client.lock.withLock { client.socketIDByEnv["env-hub"] })
        let answers = host.bridge.rpcResponder
        host.bridge.rpcResponder = nil
        let load = Task { await model.loadChat(generation: model.generation) }
        await eventually("The computer is asked") { host.bridge.rawFramesSent.contains { $0.text.contains("probe-fg-") } }
        await eventually("It answered") { !client.hasActiveForegroundProbeForTesting }
        XCTAssertFalse(host.bridge.closedSockets.contains(socket))
        host.bridge.rpcResponder = answers
        load.cancel()
        await load.value
        model.cancelAllTasks()
        client.handleSceneDidEnterBackground()
    }
}
