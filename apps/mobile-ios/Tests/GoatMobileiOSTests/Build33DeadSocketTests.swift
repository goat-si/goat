import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 33, lane 10. On 5G a thread showed "Slow connection · Showing saved messages" for 20 minutes: its socket was dead and nothing
/// replaced it. These tests use only what Build 32 has too, so they can be run against its sources.
@MainActor
final class Build33DeadSocketTests: XCTestCase {
    // MARK: The socket

    /// The host answers a probe with "host_status". A keepalive that still arrives is no answer.
    func testAKeepaliveDoesNotProveThatTheHostAnswers() async throws {
        let host = try await SlowNetHost()
        host.client.setForegroundProbeTimeoutForTesting(0.4)
        host.client.handleSceneDidEnterBackground()
        host.client.handleSceneDidBecomeActive()
        await eventually("The return to the app probes the socket") { host.client.hasActiveForegroundProbeForTesting }
        host.emit(["type": "ping", "at": "2026-12-25T04:49:00Z"])
        await eventually("The dead socket is closed") { host.bridge.inner.closedSockets.contains(host.socketID) }
        await eventually("Another one is dialed") { host.bridge.inner.openedSockets.count == 2 }
        host.client.handleSceneDidEnterBackground()
    }

    func testAnAnswerOfTheHostKeepsTheSocket() async throws {
        let host = try await SlowNetHost()
        host.client.setForegroundProbeTimeoutForTesting(3)
        host.client.handleSceneDidEnterBackground()
        host.client.handleSceneDidBecomeActive()
        await eventually("The return to the app probes the socket") { host.client.hasActiveForegroundProbeForTesting }
        host.answerProbes()
        await eventually("The probe ends") { !host.client.hasActiveForegroundProbeForTesting }
        XCTAssertFalse(host.bridge.inner.closedSockets.contains(host.socketID))
        host.client.handleSceneDidEnterBackground()
    }

    func testASilentSocketIsFoundWithinSeconds() async throws {
        let intervals = try await SlowNetHost().client.connectionRecovery.currentIntervals
        XCTAssertLessThanOrEqual(intervals.heartbeat, 8)
        XCTAssertLessThanOrEqual(intervals.heartbeatProbeTimeout, 3)
        XCTAssertLessThanOrEqual(intervals.threadRetryBase, 0.5)
        XCTAssertLessThanOrEqual(intervals.threadRetryMax, 8)
    }

    // MARK: The thread

    /// A thread whose page did not come, over the messages this phone saved.
    private func staleThread() async throws -> (SlowNetHost, ThreadDetailViewModel) {
        let host = try await SlowNetHost()
        host.bridge.savePage("thr-1", SlowNetHost.page(SlowNetHost.messages(1...3)))
        host.bridge.setLog(SlowNetHost.messages(1...5))
        host.bridge.answersPages = false
        let vm = host.screen()
        await vm.load()
        XCTAssertEqual(vm.messages.count, 3)
        return (host, vm)
    }

    private func replaceSocket(_ host: SlowNetHost, with socketID: String = "sock-new") {
        host.client.lock.withLock { host.client.socketIDByEnv["env-1"] = socketID }
    }

    func testAStaleThreadReadsAgainOnANewSocket() async throws {
        let (host, vm) = try await staleThread()
        await eventually("The row says it") { vm.linkState == .stale }
        host.bridge.answersPages = true
        replaceSocket(host)
        vm.syncSocketStatus()
        await eventually("The new messages show") { vm.messages.count == 5 }
        XCTAssertEqual(vm.contentState, .live)
    }

    /// The page was asked for on the socket that died, so its answer never comes. The load itself asks again.
    func testASlowThreadAsksAgainOnTheNewSocketAtOnce() async throws {
        let host = try await SlowNetHost()
        host.client.threadOpens.timing.pageTimeout = .seconds(60)
        host.client.threadOpens.timing.activePageTimeout = .seconds(60)
        host.bridge.savePage("thr-1", SlowNetHost.page(SlowNetHost.messages(1...3)))
        host.bridge.setLog(SlowNetHost.messages(1...5))
        host.bridge.answersPages = false
        let vm = host.screen()
        let load = Task { await vm.load() }
        await eventually("The page is asked for") { !host.bridge.newestPages.isEmpty }
        host.bridge.answersPages = true
        replaceSocket(host)
        vm.syncSocketStatus()
        await eventually("The new messages show") { vm.messages.count == 5 }
        load.cancel()
        await load.value
    }

    func testAThreadThatReconnectsReadsAgainOnTheNewSocket() async throws {
        let (host, vm) = try await staleThread()
        vm.opening.setReconnecting(true)
        await eventually("The row says it") { vm.linkState == .reconnecting }
        host.bridge.answersPages = true
        replaceSocket(host)
        vm.syncSocketStatus()
        await eventually("The new messages show") { vm.messages.count == 5 }
    }

    /// The incident itself: the socket reads as connected, sends nothing but keepalives, and the page never comes.
    func testASlowThreadGetsItsDeadSocketReplaced() async throws {
        let host = try await SlowNetHost()
        host.client.threadOpens.timing.pageTimeout = .seconds(60)
        host.client.threadOpens.timing.activePageTimeout = .seconds(60)
        host.bridge.savePage("thr-1", SlowNetHost.page(SlowNetHost.messages(1...3)))
        host.bridge.answersPages = false
        let vm = host.screen()
        var now = Date()
        vm.opening.now = { now }
        let load = Task { await vm.load() }
        await eventually("The page is asked for") { !host.bridge.newestPages.isEmpty }
        now += 5
        vm.syncSocketStatus()
        // The connection has not proved slow yet, so the screen does not say so. It is asked all the same.
        XCTAssertEqual(vm.linkState, .syncing)
        // The probe may take 3 seconds. The heartbeat of Build 32 needs 28.
        await eventually("The dead socket is closed") { host.bridge.inner.closedSockets.contains(host.socketID) }
        await eventually("Another one is dialed") { host.bridge.inner.openedSockets.count >= 2 }
        load.cancel()
        await load.value
        host.client.handleSceneDidEnterBackground()
    }

    func testTheSlowRowCanBeRetried() {
        let shown = ThreadOpenPresentation(
            content: .cached, link: .slow, machine: "Studio", savedAt: nil, now: Date(), locale: Locale(identifier: "ko")
        )
        XCTAssertEqual(shown.row?.text, "연결 느림 · 저장된 메시지 표시 중")
        XCTAssertEqual(shown.row?.showsRetry, true)
    }

    // MARK: The bot chat

    func testABotChatWaitsAtMostEightSeconds() {
        XCTAssertLessThanOrEqual(GoatBotChatRecovery.delay(afterFailures: 1), .milliseconds(500))
        XCTAssertLessThanOrEqual(GoatBotChatRecovery.delay(afterFailures: 20), .seconds(8))
    }

    func testReturningToTheAppForgetsTheFailuresBefore() {
        let recovery = GoatBotChatRecovery()
        for _ in 0..<5 { recovery.schedule {} }
        XCTAssertEqual(recovery.failures, 5)
        recovery.noteWake()
        XCTAssertEqual(recovery.failures, 0)
        recovery.schedule {}
        XCTAssertEqual(recovery.failures, 1, "Also those from before the last load")
        recovery.reset()
    }

    /// The wait here is ten minutes, and a quarter of it used to pass whatever happened.
    func testABotChatLoadsAtOnceWhenItsComputerIsBack() async throws {
        let host = Build31BotHost()
        host.addTurns(1...2)
        let client = try await host.connect(), model = Build31BotHost.model(client)
        let answers = host.bridge.rpcResponder
        host.bridge.rpcResponder = { method, params in
            method == "read_page" ? (false, nil, "the connection is gone") : answers?(method, params) ?? (true, "{}", nil)
        }
        model.recovery.delay = { _ in .seconds(600) }
        await model.loadChat(generation: model.generation)
        XCTAssertEqual(model.recovery.failures, 1)
        host.bridge.rpcResponder = answers
        client.lock.withLock { client.socketIDByEnv["env-hub"] = "sock-new" }
        NotificationCenter.default.post(name: .goatLiveWorkspaceDidChange, object: nil)
        await eventually("The chat loads") { model.rows.last?.text == "A2 is done." }
        model.cancelAllTasks()
    }

    /// The page of a bot chat never comes. Nobody touches the chat.
    func testASlowBotChatGetsItsDeadSocketReplaced() async throws {
        let host = Build31BotHost()
        host.addTurns(1...2)
        let client = try await host.connect(), model = Build31BotHost.model(client)
        let dead = try XCTUnwrap(client.lock.withLock { client.socketIDByEnv["env-hub"] })
        host.isAlive = false
        host.bridge.rpcResponder = nil
        let load = Task { await model.loadChat(generation: model.generation) }
        // 3.5 seconds without an answer, and 3 for the probe.
        await eventually("The dead socket is closed") { host.bridge.closedSockets.contains(dead) }
        await eventually("Another one is dialed") { host.bridge.openedSockets.count >= 2 }
        load.cancel()
        await load.value
        model.cancelAllTasks()
        client.handleSceneDidEnterBackground()
    }
}
