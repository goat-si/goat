import Foundation
import XCTest
@testable import GoatMobileiOSCore

extension SlowNetBridge: NativeNetworkPathBridge {
    func syncSupervisorNetworkPathChanged(nowMs: UInt64) {
        NotificationCenter.default.post(name: .init("SlowNetPathReset"), object: self)
    }
}

@MainActor
final class Build33FastRecoveryTests: XCTestCase {
    private func probes(_ host: SlowNetHost) -> [String] {
        host.bridge.rawTexts.compactMap { LiveGoatCoreClientProjections.parseJSONObject($0) }
            .filter { $0["type"] as? String == "subscribe_host_status" }
            .compactMap { $0["subId"] as? String }.filter { $0.hasPrefix("probe-fg-") }
    }

    private func quiet(_ host: SlowNetHost) async { for _ in 0..<3 { await host.client.waitForDrainIdle() } }

    func testThreeHourWakeOnUnchangedWiFi() async throws {
        for answers in [false, true] {
            let host = try await SlowNetHost(), client = host.client, bridge = host.bridge.inner
            let reset = Build24Box<Int?>(nil)
            let observer = NotificationCenter.default.addObserver(forName: .init("SlowNetPathReset"), object: host.bridge, queue: nil) { _ in
                reset.value = bridge.openedSockets.count
            }
            defer { NotificationCenter.default.removeObserver(observer); client.handleSceneDidEnterBackground() }
            client.setForegroundProbeTimeoutForTesting(60)
            client.handleSceneDidEnterBackground(at: Date().addingTimeInterval(-10_800))
            client.handleSceneDidBecomeActive()
            await quiet(host)
            let id = try XCTUnwrap(probes(host).first)
            host.emit(["type": "host_status", "subId": "unrelated"])
            host.emit(["type": "inbox"])
            XCTAssertTrue(client.hasActiveForegroundProbeForTesting)
            if answers { host.emit(["type": "host_status", "subId": id]) }
            client.reconnectQueue.sync { client.handleForegroundProbeTimeout(environmentID: "env-1", socketID: host.socketID, subID: id) }
            await quiet(host)
            XCTAssertEqual(reset.value, answers ? nil : 1)
            XCTAssertEqual(bridge.closedSockets, answers ? [] : [host.socketID])
            XCTAssertEqual(bridge.openedSockets.count, answers ? 1 : 2)
            XCTAssertEqual(client.lock.withLock { client.socketIDByEnv["env-1"] }, bridge.openedSockets.last?.socketID)
        }
    }

    func testLeavingEndsTheProbeOnItsOwnSocket() async throws {
        func ended(_ host: SlowNetHost) -> [String] {
            host.bridge.inner.rawFramesSent.filter { $0.socketID == host.socketID }
                .compactMap { LiveGoatCoreClientProjections.parseJSONObject($0.text) }
                .filter { $0["type"] as? String == "unsubscribe" }.compactMap { $0["subId"] as? String }
        }
        for closes in [false, true] {
            let host = try await SlowNetHost(), client = host.client
            client.setForegroundProbeTimeoutForTesting(60)
            client.handleNetworkPathSatisfied(isExpensive: true)
            await quiet(host)
            let sent = probes(host)
            XCTAssertEqual(sent.count, 1)
            if closes { await host.socketState("disconnected") }
            client.handleSceneDidEnterBackground()
            await quiet(host)
            XCTAssertEqual(ended(host), closes ? [] : sent)
        }
        let host = try await SlowNetHost(), client = host.client
        client.setForegroundProbeTimeoutForTesting(60)
        client.handleNetworkPathSatisfied(isExpensive: true)
        await quiet(host)
        let id = try XCTUnwrap(probes(host).first)
        client.updateClientPresence(ClientPresenceState(focused: false, visible: false, mode: "bots"))
        client.reconnectQueue.sync { client.handleForegroundProbeTimeout(environmentID: "env-1", socketID: host.socketID, subID: id) }
        XCTAssertEqual(ended(host), [id], "A hidden window keeps the socket and ends the probe")
        XCTAssertEqual(host.bridge.inner.closedSockets, [])
        client.handleSceneDidEnterBackground()
    }

    func testRepeatedRefreshKeepsTheFirstProbe() async throws {
        let host = try await SlowNetHost(), client = host.client
        client.connectionRecovery.updateIntervals { $0.settleDeadline = 0 }
        for _ in 0..<3 { await client.forceReconnectAndRefresh() }
        XCTAssertEqual(probes(host).count, 1)
        client.handleSceneDidEnterBackground()
    }

    func testTheDefaultsOfTheWatchdog() {
        XCTAssertEqual(LiveFastRecovery.watchdogInterval, 5)
        XCTAssertEqual(LiveFastRecovery.pendingDialTimeout, 8)
        XCTAssertEqual(LiveFastRecovery.probeTimeout, 3)
        XCTAssertEqual(LiveFastRecovery.slowProbeSpacing, 5)
    }

    func testManySlowReadsAskTheSocketOnce() async throws {
        let host = try await SlowNetHost(), client = host.client
        client.connectionRecovery.updateIntervals { $0.slowProbeSpacing = 60; $0.slowProbeTimeout = 60 }
        func ask(_ env: String, times: Int = 1, expected: Int) async {
            for _ in 0..<times { client.probeIfSlow(environmentID: env) }
            await quiet(host)
            XCTAssertEqual(probes(host).count, expected)
        }
        await ask("env-other", expected: 0)
        await ask("env-1", times: 5, expected: 1)
        host.emit(["type": "host_status", "status": [:]])
        XCTAssertFalse(client.hasActiveForegroundProbeForTesting)
        await ask("env-1", expected: 1)
        client.connectionRecovery.updateIntervals { $0.slowProbeSpacing = 0 }
        await ask("env-1", expected: 2)
        XCTAssertFalse(host.bridge.inner.closedSockets.contains(host.socketID))
        client.handleSceneDidEnterBackground()
        await ask("env-1", expected: 2)
        XCTAssertFalse(client.hasConnectionHeartbeatForTesting)
        XCTAssertFalse(client.hasActiveForegroundWatchdogForTesting)
    }

    func testAProbeWaitsLongerAfterAClosureAlsoWhenAPageArrives() async throws {
        let host = try await SlowNetHost(), state = host.client.connectionRecovery
        func wait() -> TimeInterval { state.probeTimeout(3, environmentID: "env-1") }
        XCTAssertEqual(wait(), 3)
        for expected: TimeInterval in [6, 12, 24, 30, 30] {
            state.noteProbeClosure(environmentID: "env-1")
            XCTAssertEqual(wait(), expected)
        }
        XCTAssertEqual(state.probeTimeout(3, environmentID: "env-2"), 3, "Another machine's link is its own")
        host.bridge.setLog(SlowNetHost.messages(1...2))
        await host.screen().load()
        XCTAssertEqual(wait(), 30)
        host.client.handleSceneDidEnterBackground()
        XCTAssertEqual(wait(), 3, "The app comes back to another connection")
    }

    func testClosuresOfLongAgoDoNotCount() {
        let state = LiveConnectionRecoveryState(), second: UInt64 = 1_000_000_000, start = 1_000 * second
        func wait(at now: UInt64) -> TimeInterval { state.probeTimeout(3, environmentID: "env-1", nowNs: now) }
        for _ in 0..<4 { state.noteProbeClosure(environmentID: "env-1", nowNs: start) }
        XCTAssertEqual(wait(at: start + 119 * second), 30)
        XCTAssertEqual(wait(at: start + 121 * second), 3)
        state.noteProbeClosure(environmentID: "env-1", nowNs: start + 121 * second)
        XCTAssertEqual(wait(at: start + 122 * second), 6, "The count starts again")
    }

    /// Pen may need up to 15 s for a dial. One that was cancelled after 8 s is followed by one that gets 16.
    func testTheDialAfterACancelledOneGetsMoreTime() async throws {
        let host = try await SlowNetHost(connected: false), client = host.client
        client.connectionRecovery.updateIntervals { $0.settleDeadline = 0.05 }
        func evicted(after seconds: TimeInterval) -> [String] {
            client.evictStalledPendingDials(nowMs: 0, now: Date().addingTimeInterval(seconds)).map(\.environmentID)
        }
        XCTAssertEqual(evicted(after: 9), ["env-1"])
        await client.forceReconnectAndRefresh()
        XCTAssertEqual(evicted(after: 9), [])
        XCTAssertEqual(evicted(after: 17), ["env-1"])
        client.handleSceneDidEnterBackground()
    }

    func testForegroundWatchdogStalledDialEvictionSchedulesBackoffWithoutStorm() async throws {
        let host = try await SlowNetHost(connected: false), client = host.client
        client.runForegroundReconnectWatchdogTickForTesting(now: Date().addingTimeInterval(9))
        let retry = try XCTUnwrap(client.lock.withLock { client.reconnectTokenByEnv["env-1"] })
        XCTAssertNil(client.lock.withLock { client.pendingSocketIDByEnv["env-1"] })
        XCTAssertGreaterThanOrEqual(client.lock.withLock { client.reconnectAttemptByEnv["env-1"] ?? 0 }, 1)
        await host.socketState("connected")
        XCTAssertNil(client.lock.withLock { client.socketIDByEnv["env-1"] })
        XCTAssertEqual(client.lock.withLock { client.reconnectTokenByEnv["env-1"] }, retry)
        XCTAssertTrue(client.hasPendingReconnectTimerForTesting)
        client.handleSceneDidEnterBackground()
    }

    /// The app was away while 600 lines were written. The 500 between came as one page, too large for the link: the socket was closed
    /// for its silence, the newest page came on the next one, and the same large page was asked for again, without end.
    func testTheLinesBetweenComeInSmallPiecesAfterTheirSocketWasClosed() async throws {
        let host = try await SlowNetHost(), client = host.client
        func numbers(_ vm: ThreadDetailViewModel) -> [Int] {
            vm.messages.compactMap { $0.body.hasPrefix("Message ") ? Int($0.body.dropFirst(8)) : nil }
        }
        func asked() -> [Int] {
            host.bridge.pages.filter { (900...1_401).contains(($0.value("before") as? Int) ?? 0) }.compactMap { $0.value("limit") as? Int }
        }
        host.bridge.setLog(SlowNetHost.messages(1...900))
        let vm = host.screen()
        await vm.load()
        await vm.waitForLiveRefreshIdle()
        for _ in 0..<3 { await vm.loadOlderHistory() }
        client.threadOpens.timing.gapWait = .milliseconds(50)
        client.threadOpens.timing.pageTimeout = .seconds(20)
        client.threadOpens.timing.activePageTimeout = .seconds(20)
        let token = NotificationCenter.default.addObserver(forName: .goatLiveThreadDidChange, object: nil, queue: .main) { note in
            nonisolated(unsafe) let info = note.userInfo
            MainActor.assumeIsolated { vm.handleLiveThreadNotification(info) }
        }
        defer { NotificationCenter.default.removeObserver(token) }
        // The thread is on screen, so a new connection reads it again.
        client.surfaceLock.withLock { client.focusedThreadSurface = .thread(environmentID: "env-1", threadID: "thr-1") }
        host.bridge.setLog(SlowNetHost.messages(1...1_500))
        host.bridge.holdsOlderPages = true
        await vm.refreshInPlace(afterSave: false, isAsked: true)
        await eventually("The lines between are asked for") { asked() == [500] }

        client.connectionRecovery.updateIntervals { $0.slowProbeTimeout = 0.1 }
        client.probeIfSlow(environmentID: "env-1")
        await eventually("The silent socket is closed") { host.bridge.inner.closedSockets.contains(host.socketID) }
        host.bridge.holdsOlderPages = false
        await eventually("Another one is up") { client.lock.withLock { client.socketIDByEnv["env-1"].map { $0 != host.socketID } ?? false } }
        XCTAssertEqual(client.connectionRecovery.probeTimeout(3, environmentID: "env-1"), 6)
        vm.syncSocketStatus()
        await eventually("All lines are there") { numbers(vm) == Array(501...1_500) }
        XCTAssertEqual(asked().filter { $0 > 100 }, [500], "The large page is not asked for again")
        client.handleSceneDidEnterBackground()
    }

    func testAReadThatEndsInTimeAsksNothing() async throws {
        let host = try await SlowNetHost()
        host.client.connectionRecovery.updateIntervals { $0.stallDelay = 0.05 }
        host.client.watchForStall(environmentID: "env-1").cancel()
        let late = host.client.watchForStall(environmentID: "env-1")
        await late.value
        await quiet(host)
        XCTAssertEqual(probes(host).count, 1, "Only the read that still waits")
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

    /// Loads and the live stream read side by side. The one that read first can be done last, for example while it waits for the briefing.
    func testAnEarlierReadDoesNotReplaceALaterOne() {
        let model = Build31BotHost.model(Build31SyncCalls())
        func read(_ order: UInt64?, _ text: String) -> GoatBotChatSnapshot {
            var snapshot = GoatBotChatSnapshot(
                botID: Build31BotHost.botID, chatID: Build31BotHost.chatID,
                rows: [GoatBotChatRow(id: "r", kind: .bot, text: text, createdAt: Date(timeIntervalSince1970: 0))]
            )
            snapshot.readOrder = order
            return snapshot
        }
        model.apply(snapshot: read(2, "later"))
        model.apply(snapshot: read(1, "earlier"))
        XCTAssertEqual(model.rows.map(\.text), ["later"])
        model.apply(snapshot: read(3, "latest"))
        XCTAssertEqual(model.rows.map(\.text), ["latest"])
    }

    /// The load was on its way when the app left the screen, and fails after that.
    func testAFailureInTheBackgroundIsNotTriedAgainUntilTheReturn() async {
        let calls = Build31SyncCalls(), model = Build31BotHost.model(calls)
        model.recovery.delay = { _ in .milliseconds(20) }
        await calls.set(load: .failure(GoatCoreError.environmentOffline(environmentID: "env-home")))
        model.noteScene(isBackground: true, isActive: false)
        await model.loadChat(generation: model.generation)
        let before = await calls.loads
        try? await Task.sleep(for: .milliseconds(300))  // discipline-allow: test-fixed-sleep a set time in which nothing may happen
        let after = await calls.loads
        XCTAssertEqual(before, after)
        await calls.set(load: .success("Hello"))
        model.noteScene(isBackground: false, isActive: true)
        await eventually("The return reads the chat") { model.rows.map(\.text) == ["Hello"] }
        model.cancelAllTasks()
    }

    func testTheLiveStreamDoesNotReadInTheBackground() async {
        let isAway = Build24Box(true), reads = Build24Box(0)
        let reloads = GoatBotChatReloads(retryAfter: { _ in .milliseconds(10) }, isPaused: { isAway.value }) {
            reads.value += 1
            return reads.value > 1
        }
        reloads.request(after: .zero)
        await eventually("The first read fails") { reads.value == 1 }
        try? await Task.sleep(for: .milliseconds(300))  // discipline-allow: test-fixed-sleep a set time in which nothing may happen
        XCTAssertEqual(reads.value, 1)
        isAway.value = false
        NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil)
        await eventually("It reads again") { reads.value == 2 }
        reloads.end()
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
        let request = try XCTUnwrap(host.bridge.rawFramesSent.first { $0.text.contains("probe-fg-") })
        let id = try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(request.text)?["subId"] as? String)
        host.bridge.emitInboundFrame(environmentID: "env-hub", socketID: socket, rawJSON: #"{"type":"host_status","subId":"\#(id)"}"#)
        XCTAssertFalse(client.hasActiveForegroundProbeForTesting)
        XCTAssertFalse(host.bridge.closedSockets.contains(socket))
        host.bridge.rpcResponder = answers
        load.cancel()
        await load.value
        model.cancelAllTasks()
        client.handleSceneDidEnterBackground()
    }
}
