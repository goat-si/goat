import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 34. The phone moves between networks and its connection is made again while the old one still carries the threads, a used up
/// relay amount is respected, and a working connection is never called slow. These tests use only what Build 33 has too, so they can
/// be run against its sources.
@MainActor
final class Build34ReconnectTests: XCTestCase {
    private func socket(_ host: SlowNetHost) -> String? { host.client.lock.withLock { host.client.socketIDByEnv["env-1"] } }
    private func threads(_ host: SlowNetHost) -> Set<String> { host.client.lock.withLock { host.client.subscribedThreadsByEnv["env-1"] ?? [] } }
    private func dials(_ host: SlowNetHost) -> Int { host.bridge.inner.openedSockets.count }

    private func quiet(_ host: SlowNetHost, _ milliseconds: Int = 0) async {
        if milliseconds > 0 { try? await Task.sleep(for: .milliseconds(milliseconds)) }  // discipline-allow: test-fixed-sleep proves that nothing happens
        for _ in 0..<3 { await host.client.waitForDrainIdle() }
    }

    /// From here on a dial stays on its way until the test connects it.
    private func holdDials(_ host: SlowNetHost) { host.bridge.inner.openSocketHandler = { _, _, _ in nil } }

    private func close(_ host: SlowNetHost, socketID: String, detail: String) async {
        host.bridge.inner.triggerWake(with: NativeChangeBatch(changes: [.socketStateChanged(
            environmentID: "env-1", socketID: socketID, state: "disconnected", detail: detail
        )], hasMore: false))
        await quiet(host)
    }

    private func askEveryWay(_ host: SlowNetHost) async {
        host.client.handleSceneDidEnterBackground()
        host.client.handleSceneDidBecomeActive()
        await quiet(host)
        host.client.handleNetworkPathSatisfied(isExpensive: true)
        await quiet(host)
        host.client.connectionRecovery.updateIntervals { $0.settleDeadline = 0.05 }
        await host.client.forceReconnectAndRefresh()
        _ = try? await host.client.loadWorkspaceSnapshot()
        await quiet(host)
    }

    // MARK: A used up relay amount

    func testAUsedUpRelayAmountIsNotAskedAgainWithinAMinute() async throws {
        let host = try await SlowNetHost()
        await close(host, socketID: host.socketID, detail: "closeCode=4430")
        XCTAssertEqual(dials(host), 1)
        await askEveryWay(host)
        _ = try? await host.client.reconnectMachine(id: "env-1")
        await quiet(host, 200)
        XCTAssertEqual(dials(host), 1, "Not after a wake, on another network, for a pull, a reload or a retry by hand")
        XCTAssertTrue(host.client.hasPendingReconnectTimerForTesting, "It dials by itself once the minute is over")
        host.client.handleSceneDidEnterBackground()
    }

    func testARemovedPhoneDoesNotDialOnItsOwn() async throws {
        let host = try await SlowNetHost()
        await close(host, socketID: host.socketID, detail: "closeCode=4401 refusalReason=unlisted")
        await askEveryWay(host)
        XCTAssertEqual(dials(host), 1)
        XCTAssertFalse(host.client.hasPendingReconnectTimerForTesting)
        _ = try? await host.client.reconnectMachine(id: "env-1")
        await quiet(host)
        XCTAssertEqual(dials(host), 2, "A person who asks gets one dial")
        host.client.handleSceneDidEnterBackground()
    }

    // MARK: Two sockets while one takes over

    /// A thread is open, and its machine sends its feed.
    private func openThread() async throws -> (SlowNetHost, ThreadDetailViewModel) {
        let host = try await SlowNetHost()
        host.bridge.setLog(SlowNetHost.messages(1...3))
        let vm = host.screen()
        await vm.load()
        await vm.waitForLiveRefreshIdle()
        XCTAssertEqual(threads(host), ["thr-1"])
        return (host, vm)
    }

    func testAnotherNetworkKeepsTheOldSocketUntilTheNewOneIsUp() async throws {
        let (host, vm) = try await openThread()
        holdDials(host)
        host.client.handleNetworkPathSatisfied(isExpensive: true)
        await eventually("A second socket is dialed") { dials(host) == 2 }
        let next = try XCTUnwrap(host.bridge.inner.openedSockets.last?.socketID)
        XCTAssertEqual(socket(host), host.socketID)
        XCTAssertEqual(threads(host), ["thr-1"], "Its threads go on")
        XCTAssertFalse(host.bridge.inner.closedSockets.contains(host.socketID))
        XCTAssertEqual(vm.contentState, .live)
        XCTAssertEqual(host.client.buildWorkspaceSnapshot(shellCards: []).machines.first?.status, .online)

        await host.socketState("connected", socketID: next)
        XCTAssertEqual(socket(host), next)
        XCTAssertEqual(host.bridge.inner.closedSockets, [host.socketID], "Only the old one goes")
        host.client.handleSceneDidEnterBackground()
    }

    func testAReplacementThatFailsLeavesTheOldSocketAlone() async throws {
        let (host, _) = try await openThread()
        holdDials(host)
        host.client.handleNetworkPathSatisfied(isExpensive: true)
        await eventually("A second socket is dialed") { dials(host) == 2 }
        await close(host, socketID: try XCTUnwrap(host.bridge.inner.openedSockets.last?.socketID), detail: "closeCode=4404")
        XCTAssertEqual(socket(host), host.socketID)
        XCTAssertEqual(threads(host), ["thr-1"])
        XCTAssertFalse(host.client.hasPendingReconnectTimerForTesting)
        XCTAssertEqual(host.client.buildWorkspaceSnapshot(shellCards: []).machines.first?.status, .online)
        host.client.handleSceneDidEnterBackground()
    }

    // MARK: Signs of life

    /// Frames that were on their way when the connection died arrive after the question. They do not answer it.
    func testAFrameThatWasOnItsWayDoesNotAnswerAProbe() async throws {
        let host = try await SlowNetHost()
        host.client.setForegroundProbeTimeoutForTesting(0.4)
        host.client.handleSceneDidEnterBackground()
        host.client.handleSceneDidBecomeActive()
        await eventually("The return to the app probes the socket") { host.client.hasActiveForegroundProbeForTesting }
        host.sendCard()
        host.emit(["type": "host_status", "subId": "hs"])
        await quiet(host)
        XCTAssertTrue(host.client.hasActiveForegroundProbeForTesting)
        await eventually("The dead socket is closed") { host.bridge.inner.closedSockets.contains(host.socketID) }
        host.client.handleSceneDidEnterBackground()
    }

    // MARK: The words "slow connection"

    func testARefreshNobodyWaitsForIsNeverSlow() {
        let start = Date(timeIntervalSince1970: 1_800_000_000)
        var timeline = ThreadLinkTimeline()
        timeline.requests[UUID()] = .init(startedAt: start, announcesSync: false)
        for seconds in stride(from: 0.0, through: 60, by: 4) {
            _ = timeline.advance(to: start.addingTimeInterval(seconds))
            XCTAssertEqual(timeline.shown, .quiet)
        }
    }

    func testALongWaitOnAWorkingConnectionIsNotSlow() async throws {
        let host = try await SlowNetHost()
        host.client.threadOpens.timing.pageTimeout = .seconds(60)
        host.bridge.savePage("thr-1", SlowNetHost.page(SlowNetHost.messages(1...3)))
        host.bridge.answersPages = false
        let vm = host.screen()
        var now = Date()
        vm.opening.now = { now }
        let load = Task { await vm.load() }
        await eventually("The page is asked for") { !host.bridge.newestPages.isEmpty }
        now += 6
        vm.syncSocketStatus()
        XCTAssertEqual(vm.linkState, .syncing)
        XCTAssertNil(vm.openPresentation(locale: Locale(identifier: "ko")).row)
        load.cancel()
        await load.value
        host.client.handleSceneDidEnterBackground()
    }

    func testMessagesTheMachineConfirmedAreNotCalledSaved() {
        for (language, slow) in [("ko", "연결 느림"), ("en", "Slow connection")] {
            let shown = ThreadOpenPresentation(
                content: .live, link: .slow, machine: "Studio", savedAt: Date(), now: Date(), locale: Locale(identifier: language)
            )
            XCTAssertEqual(shown.row?.text, slow)
        }
    }
}
