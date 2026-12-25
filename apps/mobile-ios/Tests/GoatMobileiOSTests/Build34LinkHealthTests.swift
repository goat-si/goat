import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 34: what the phone tells the Rust supervisor about each connection, and what it decides on its own while the linked core has
/// no link health.
@MainActor
final class Build34LinkHealthTests: XCTestCase {
    private typealias Path = LivePathChangeDebouncer.Path

    /// Counts what the network monitor passes on.
    private final class Changes: @unchecked Sendable {
        private let lock = NSLock()
        private var stored: [Bool] = []
        var all: [Bool] { lock.withLock { stored } }
        func add(_ isExpensive: Bool) { lock.withLock { stored.append(isExpensive) } }
    }

    private func path(_ name: String, up: Bool = true, expensive: Bool = false) -> Path {
        Path(isSatisfied: up, isExpensive: expensive, signature: name)
    }

    private func quiet(_ host: SlowNetHost, _ milliseconds: Int = 0) async {
        if milliseconds > 0 { try? await Task.sleep(for: .milliseconds(milliseconds)) }  // discipline-allow: test-fixed-sleep proves that nothing happens
        for _ in 0..<3 { await host.client.waitForDrainIdle() }
    }

    private func dials(_ host: SlowNetHost) -> Int { host.bridge.inner.openedSockets.count }
    private func holdDials(_ host: SlowNetHost) { host.bridge.inner.openSocketHandler = { _, _, _ in nil } }
    private func wake(_ host: SlowNetHost) { host.client.handleSceneDidEnterBackground(); host.client.handleSceneDidBecomeActive() }

    // MARK: Path changes

    func testABurstOfPathChangesIsPassedOnOnce() async {
        XCTAssertEqual(LivePathChangeDebouncer.settleSeconds, 0.35)
        let changes = Changes(), queue = DispatchQueue(label: "test.path")
        let debouncer = LivePathChangeDebouncer(queue: queue, settle: 0.1, longest: 5) { changes.add($0) }
        debouncer.note(path("wifi"))
        for name in ["none", "cell-1", "cell-2", "cell-1", "cell-3"] { debouncer.note(path(name, up: name != "none", expensive: true)) }
        await eventually("The last one is passed on") { changes.all == [true] }
        try? await Task.sleep(for: .milliseconds(250))  // discipline-allow: test-fixed-sleep proves that nothing happens
        XCTAssertEqual(changes.all, [true])
    }

    func testAFlapBackToTheSameNetworkIsNoChange() async {
        let changes = Changes(), queue = DispatchQueue(label: "test.path")
        let debouncer = LivePathChangeDebouncer(queue: queue, settle: 0.05, longest: 5) { changes.add($0) }
        debouncer.note(path("cell-1", expensive: true))
        debouncer.note(path("none", up: false))
        debouncer.note(path("cell-1", expensive: true))
        try? await Task.sleep(for: .milliseconds(200))  // discipline-allow: test-fixed-sleep proves that nothing happens
        XCTAssertEqual(changes.all, [])
        // Without a network for longer, the same one coming back is a change.
        debouncer.note(path("none", up: false))
        try? await Task.sleep(for: .milliseconds(200))  // discipline-allow: test-fixed-sleep lets the lost network settle
        debouncer.note(path("cell-1", expensive: true))
        await eventually("It is passed on") { changes.all == [true] }
    }

    func testChangesWithoutEndArePassedOnAnyway() async {
        let changes = Changes(), queue = DispatchQueue(label: "test.path")
        let debouncer = LivePathChangeDebouncer(queue: queue, settle: 0.2, longest: 0.3) { changes.add($0) }
        debouncer.note(path("wifi"))
        for number in 0..<30 where changes.all.isEmpty {
            debouncer.note(path("cell-\(number)", expensive: true))
            try? await Task.sleep(for: .milliseconds(50))  // discipline-allow: test-fixed-sleep the next change arrives before the last one settled
        }
        XCTAssertFalse(changes.all.isEmpty)
    }

    func testAFlapDoesNotCancelADialOnItsWay() async throws {
        let host = try await SlowNetHost(connected: false), client = host.client
        await eventually("It dials") { client.lock.withLock { client.pendingSocketIDByEnv["env-1"] != nil } }
        let debouncer = LivePathChangeDebouncer(queue: DispatchQueue(label: "test.path"), settle: 0.05) { client.handleNetworkPathSatisfied(isExpensive: $0) }
        debouncer.note(path("cell-1", expensive: true))
        for name in ["cell-2", "none", "cell-1"] { debouncer.note(path(name, up: name != "none", expensive: true)) }
        await quiet(host, 200)
        XCTAssertEqual(dials(host), 1)
        XCTAssertEqual(host.bridge.inner.closedSockets, [])
        client.handleSceneDidEnterBackground()
    }

    // MARK: The phone's own rules

    private let minute: UInt64 = 60_000

    func testTheRelayAmountBlocksForAMinuteAndLongerWhenTheRelaySaysSo() {
        let link = LiveLinkMonitor(), now: UInt64 = 1_800_000_000_000
        func blocked(at ms: UInt64) -> UInt64? { link.dialBlockedUntilMs(environmentID: "a", nowMs: ms) }
        link.note(.closed(closeCode: 4430, retryAtMs: nil), environmentID: "a", socketID: "s1", nowMs: now)
        XCTAssertEqual(blocked(at: now + minute - 1), now + minute)
        XCTAssertNil(blocked(at: now + minute))
        XCTAssertNil(link.dialBlockedUntilMs(environmentID: "b", nowMs: now), "Another machine has its own")
        link.forgetRefusal(environmentID: "a")
        XCTAssertNotNil(blocked(at: now), "Asking by hand does not refill it")
        link.note(.closed(closeCode: 4430, retryAtMs: now + 5 * minute), environmentID: "a", socketID: "s2", nowMs: now)
        XCTAssertEqual(blocked(at: now + 2 * minute), now + 5 * minute)
    }

    func testOnlyADegradedLinkOrALongReconnectIsSlow() {
        let link = LiveLinkMonitor(), now: UInt64 = 1_800_000_000_000
        func health(_ after: UInt64 = 0) -> NativeLinkHealth { link.health(environmentID: "a", nowMs: now + after, isBackgrounded: false) }
        link.note(.connecting, environmentID: "a", socketID: "s1", nowMs: now)
        XCTAssertEqual(health(2_999).phase, .reconnecting)
        XCTAssertFalse(health(2_999).showSlowNotice)
        XCTAssertTrue(health(3_000).showSlowNotice)
        XCTAssertFalse(link.health(environmentID: "a", nowMs: now + 9_000, isBackgrounded: true).showSlowNotice)

        link.note(.connected(isRelay: true, rttMs: nil), environmentID: "a", socketID: "s1", nowMs: now)
        XCTAssertEqual(health(minute).phase, .connected)
        XCTAssertTrue(link.beginSync(environmentID: "a", token: "page", nowMs: now))
        XCTAssertEqual(health(minute).phase, .syncing)
        XCTAssertFalse(health(minute).showSlowNotice)
        link.note(.probeSent, environmentID: "a", socketID: "s1", nowMs: now)
        XCTAssertEqual(health(minute).phase, .probing)
        XCTAssertFalse(health(minute).showSlowNotice)
        XCTAssertTrue(link.endSync(environmentID: "a", token: "page"))

        link.note(.answered(rttMs: 4_000), environmentID: "a", socketID: "s1", nowMs: now)
        XCTAssertFalse(health().showSlowNotice, "One late answer can be a page that was still arriving")
        link.note(.answered(rttMs: 4_000), environmentID: "a", socketID: "s1", nowMs: now)
        XCTAssertEqual(health().phase, .degraded)
        XCTAssertTrue(health().showSlowNotice)
        for _ in 0..<12 { link.note(.answered(rttMs: 80), environmentID: "a", socketID: "s1", nowMs: now) }
        XCTAssertEqual(health().phase, .connected)
    }

    /// Its answer says that the socket works, and nothing about how fast the link is.
    func testAnAnswerWithoutATimeEndsTheProbeAndMeasuresNothing() {
        let link = LiveLinkMonitor(), now: UInt64 = 1_800_000_000_000
        link.note(.connected(isRelay: true, rttMs: nil), environmentID: "a", socketID: "s1", nowMs: now)
        for _ in 0..<5 {
            link.note(.probeSent, environmentID: "a", socketID: "s1", nowMs: now)
            link.note(.answered(rttMs: nil), environmentID: "a", socketID: "s1", nowMs: now + 9_000)
        }
        let health = link.health(environmentID: "a", nowMs: now + 9_000, isBackgrounded: false)
        XCTAssertEqual(health.phase, .connected)
        XCTAssertNil(health.smoothedRttMs)
    }

    func testTheLinkIsQuietOnlyWhileNothingElseUsesIt() {
        let link = LiveLinkMonitor()
        func mark() -> UInt64? { link.quietMark(environmentID: "a") }
        let before = mark()
        XCTAssertNotNil(before)
        XCTAssertEqual(mark(), before)
        XCTAssertTrue(link.beginSync(environmentID: "a", token: "page", nowMs: 1))
        XCTAssertNil(mark())
        XCTAssertTrue(link.endSync(environmentID: "a", token: "page"))
        let between = mark()
        XCTAssertNotNil(between)
        XCTAssertNotEqual(between, before, "A sync ran in between")
        link.noteUpload(environmentID: "a", begins: true)
        XCTAssertNil(mark())
        link.noteUpload(environmentID: "a", begins: false)
        XCTAssertNotNil(mark())
        XCTAssertNotEqual(mark(), between)
    }

    func testTheCloseOfAReplacementIsNotAReconnect() {
        let link = LiveLinkMonitor(), now: UInt64 = 1_800_000_000_000
        link.note(.connected(isRelay: true, rttMs: nil), environmentID: "a", socketID: "s1", nowMs: now)
        link.note(.connecting, environmentID: "a", socketID: "s2", nowMs: now)
        link.note(.closed(closeCode: 4430, retryAtMs: nil), environmentID: "a", socketID: "s2", nowMs: now)
        XCTAssertEqual(link.health(environmentID: "a", nowMs: now + 10_000, isBackgrounded: false).phase, .connected)
        XCTAssertNotNil(link.dialBlockedUntilMs(environmentID: "a", nowMs: now), "But nobody dials beside it again")
    }

    // MARK: The core

    func testEachStepOfASocketIsReported() async throws {
        let host = try await SlowNetHost(), core = host.bridge.core
        XCTAssertEqual(core.steps(of: host.socketID).first, .connecting)
        XCTAssertEqual(core.steps(of: host.socketID).last, .connected(isRelay: false, rttMs: nil))
        XCTAssertTrue(core.allowsReplacements)
        XCTAssertEqual(core.keepalive, true)
        wake(host)
        await eventually("The probe is reported") { core.steps(of: host.socketID).last == .probeSent }
        XCTAssertEqual(core.wakes, 1)
        host.answerProbes()
        await eventually("So is its answer") { if case .answered = core.steps(of: host.socketID).last { true } else { false } }
        XCTAssertEqual(core.pongs, [host.socketID])
        await host.socketState("disconnected")
        XCTAssertEqual(core.steps(of: host.socketID).last, .closed(closeCode: 1006, retryAtMs: nil))
        host.client.handleSceneDidEnterBackground()
        XCTAssertEqual(core.keepalive, false)
    }

    func testTheCoreCanHoldADialBack() async throws {
        let host = try await SlowNetHost()
        host.bridge.core.health = NativeLinkHealth(
            environmentID: "env-1", phase: .reconnecting, dialBlockedUntilMs: LiveGoatCoreClient.epochMs() + 60_000
        )
        await host.socketState("disconnected")
        wake(host)
        _ = try? await host.client.reconnectMachine(id: "env-1")
        await quiet(host)
        XCTAssertEqual(dials(host), 1)
        host.bridge.core.health = nil
        host.client.handleNetworkPathSatisfied(isExpensive: true)
        await eventually("It dials again") { dials(host) == 2 }
        host.client.handleSceneDidEnterBackground()
    }

    /// The governor closes sockets that look silent. It must know first that bytes still arrive or leave.
    func testTheGovernorHearsWhatMovesBeforeItDecides() async throws {
        let host = try await SlowNetHost(), core = host.bridge.core
        core.pen = .init(idleMs: 40, uplinkBusy: true)
        core.deadlineMs = LiveGoatCoreClient.epochMs()
        wake(host)
        await eventually("The governor runs") { core.calls.contains("tick") }
        let calls = core.calls
        let tick = try XCTUnwrap(calls.firstIndex(of: "tick"))
        XCTAssertEqual(calls[..<tick].last, "progress \(host.socketID) 40 true")
        host.client.handleSceneDidEnterBackground()
        await quiet(host)
        let ticks = core.calls.filter { $0 == "tick" }.count
        await quiet(host, 700)
        XCTAssertEqual(core.calls.filter { $0 == "tick" }.count, ticks, "Never in the background")
    }

    func testAMachineThatCatchesUpIsReportedAsSyncing() async throws {
        let host = try await SlowNetHost()
        host.bridge.setLog(SlowNetHost.messages(1...3))
        let vm = host.screen()
        await vm.load()
        XCTAssertEqual(host.bridge.core.syncing.first, true)
        host.emit(["type": "thread_caught_up", "subId": "t", "threadId": "thr-1", "cursor": ["epoch": "e", "seq": 3]])
        await vm.waitForLiveRefreshIdle()
        await eventually("It is up to date") { host.bridge.core.syncing.last == false }
        host.client.handleSceneDidEnterBackground()
    }

    // MARK: Probes

    func testAPingIsAnsweredByItsOwnPongOnly() async throws {
        let host = try await SlowNetHost(), core = host.bridge.core
        core.grantsPing = true
        host.client.setForegroundProbeTimeoutForTesting(30)
        func pong(_ id: Int) { host.emit(["type": "client_pong", "id": id, "clientTsMs": 1, "hostTsMs": 2]) }
        wake(host)
        await eventually("It pings") { core.pings == 1 }
        XCTAssertFalse(host.bridge.rawTexts.contains { probeSubID(ofQuestion: $0) != nil }, "A ping is the whole question")
        // The app is suspended before the pong comes. It arrives after the next ping left.
        wake(host)
        await eventually("It pings again") { core.pings == 2 }
        pong(1)
        host.sendCard()
        host.emit(["type": "host_status", "subId": "hs"])
        await quiet(host)
        XCTAssertTrue(host.client.hasActiveForegroundProbeForTesting)
        XCTAssertEqual(core.pongs, [])
        pong(2)
        await eventually("The probe ends") { !host.client.hasActiveForegroundProbeForTesting }
        XCTAssertEqual(core.pongs, [host.socketID])
        XCTAssertFalse(host.bridge.inner.closedSockets.contains(host.socketID))
        host.client.handleSceneDidEnterBackground()
    }

    /// The pong of a ping that left over the old network can still arrive. The governor asks again after each change.
    func testAnotherNetworkAsksAgainWhileAQuestionIsOpen() async throws {
        let host = try await SlowNetHost(), core = host.bridge.core
        core.grantsPing = true
        host.client.setForegroundProbeTimeoutForTesting(30)
        holdDials(host)
        wake(host)
        await eventually("It pings") { core.pings == 1 }
        host.client.handleNetworkPathSatisfied(isExpensive: true)
        await eventually("It pings again") { core.pings == 2 }
        host.emit(["type": "client_pong", "id": 1, "clientTsMs": 1, "hostTsMs": 2])
        await quiet(host)
        XCTAssertEqual(core.pongs, [])
        core.dueProbes = [("env-1", host.socketID)]
        core.deadlineMs = LiveGoatCoreClient.epochMs()
        host.client.scheduleLinkDeadlineIfNeeded()
        await eventually("The governor's question is a ping of its own") { core.pings == 3 }
        core.deadlineMs = nil
        host.emit(["type": "client_pong", "id": 2, "clientTsMs": 1, "hostTsMs": 2])
        await quiet(host)
        XCTAssertEqual(core.pongs, [])
        host.emit(["type": "client_pong", "id": 3, "clientTsMs": 1, "hostTsMs": 2])
        await eventually("Its pong ends it") { core.pongs == [host.socketID] }
        host.client.handleSceneDidEnterBackground()
    }

    /// Asking again helps with a machine that removed this phone. The core only ever blocks for the relay's used up amount.
    func testAskingAgainNeverShortensTheMinuteOfTheCore() async throws {
        let host = try await SlowNetHost(), link = host.client.connectionRecovery.link
        let until = LiveGoatCoreClient.epochMs() + 60_000
        link.note(.closed(closeCode: 4401, retryAtMs: nil), environmentID: "env-1", socketID: "s", nowMs: LiveGoatCoreClient.epochMs())
        link.forgetRefusal(environmentID: "env-1")
        host.bridge.core.health = NativeLinkHealth(environmentID: "env-1", phase: .reconnecting, dialBlockedUntilMs: until)
        XCTAssertEqual(host.client.dialBlockedUntilMs(environmentID: "env-1"), until)
    }

    func testAMachineIsLetGoOnlyWhenNobodyWantsIt() async throws {
        let host = try await SlowNetHost(), core = host.bridge.core
        host.bridge.inner.triggerWake(with: NativeChangeBatch(changes: [.socketStateChanged(
            environmentID: "env-1", socketID: host.socketID, state: "disconnected", detail: "closeCode=4401 refusalReason=unlisted"
        )], hasMore: false))
        await quiet(host)
        XCTAssertEqual(core.steps(of: host.socketID).last, .stopped, "It removed this phone")
        XCTAssertEqual(host.client.connectionRecovery.link.dialBlockedUntilMs(environmentID: "env-1", nowMs: LiveGoatCoreClient.epochMs()), .max)
    }

    /// The host's grant arrives a moment after the socket opened.
    func testAGrantThatComesLateIsUsedByTheNextProbe() async throws {
        let host = try await SlowNetHost(), core = host.bridge.core
        host.client.setForegroundProbeTimeoutForTesting(30)
        wake(host)
        await eventually("It asks as an older host needs it") { host.bridge.rawTexts.contains { probeSubID(ofQuestion: $0) != nil } }
        core.grantsPing = true
        host.answerProbes()
        await eventually("Its answer still counts") { core.pongs == [host.socketID] }
        XCTAssertEqual(core.pings, 0)
        wake(host)
        await eventually("The next probe is a ping") { core.pings == 1 }
        host.client.handleSceneDidEnterBackground()
    }

    /// 30 KB/s: the answer waits behind a large page, of which only parts arrive.
    func testASocketWhoseBytesStillArriveIsKept() async throws {
        let host = try await SlowNetHost()
        host.bridge.core.pen = .init(idleMs: 20, uplinkBusy: false)
        host.client.setForegroundProbeTimeoutForTesting(0.1)
        holdDials(host)
        wake(host)
        await eventually("It is asked") { host.client.hasActiveForegroundProbeForTesting }
        await quiet(host, 500)
        XCTAssertTrue(host.client.hasActiveForegroundProbeForTesting, "The question stays open")
        XCTAssertFalse(host.bridge.inner.closedSockets.contains(host.socketID))
        host.bridge.core.pen = .init(idleMs: 90_000, uplinkBusy: false)
        await eventually("Once nothing moves it is closed") { host.bridge.inner.closedSockets.contains(host.socketID) }
        host.client.handleSceneDidEnterBackground()
    }

    func testAnUploadIsNeitherClosedNorSharedWithAnotherSocket() async throws {
        let host = try await SlowNetHost()
        host.client.connectionRecovery.link.noteUpload(environmentID: "env-1", begins: true)
        host.client.setForegroundProbeTimeoutForTesting(0.1)
        host.client.handleNetworkPathSatisfied(isExpensive: true)
        await eventually("It is asked") { host.client.hasActiveForegroundProbeForTesting }
        await quiet(host, 500)
        XCTAssertEqual(dials(host), 1)
        XCTAssertFalse(host.bridge.inner.closedSockets.contains(host.socketID))
        host.client.connectionRecovery.link.noteUpload(environmentID: "env-1", begins: false)
        await eventually("Without the upload it is closed") { host.bridge.inner.closedSockets.contains(host.socketID) }
        host.client.handleSceneDidEnterBackground()
    }

    /// How long an answer took behind an upload, a sync or a large page is no reason to call the connection slow for minutes.
    func testOnlyAProbeOnAQuietLinkMeasuresIt() async throws {
        enum Busy: CaseIterable { case nothing, uploadBefore, syncBetween, uploadOfPen, extended }
        for busy in Busy.allCases {
            let host = try await SlowNetHost(), core = host.bridge.core, link = host.client.connectionRecovery.link
            core.grantsPing = true
            host.client.setForegroundProbeTimeoutForTesting(busy == .extended ? 0.1 : 30)
            holdDials(host)
            if busy == .uploadBefore { link.noteUpload(environmentID: "env-1", begins: true) }
            if busy == .uploadOfPen { core.pen = .init(idleMs: 20, uplinkBusy: true) }
            if busy == .extended { core.pen = .init(idleMs: 20, uplinkBusy: false) }
            wake(host)
            await eventually("It pings") { core.pings == 1 }
            switch busy {
            case .uploadBefore: link.noteUpload(environmentID: "env-1", begins: false)
            case .uploadOfPen: core.pen = nil
            case .syncBetween:
                host.client.beginHostSync(environmentID: "env-1", token: "page")
                host.client.endHostSync(environmentID: "env-1", token: "page")
            case .extended: await quiet(host, 300)
            case .nothing: break
            }
            XCTAssertTrue(host.client.hasActiveForegroundProbeForTesting, "\(busy)")
            host.emit(["type": "client_pong", "id": 1, "clientTsMs": 1, "hostTsMs": 2])
            await eventually("The probe ends") { core.pongs == [host.socketID] }
            let isMeasured = core.steps(of: host.socketID).contains { if case .answered = $0 { true } else { false } }
            XCTAssertEqual(isMeasured, busy == .nothing, "\(busy)")
            let own = link.health(environmentID: "env-1", nowMs: LiveGoatCoreClient.epochMs(), isBackgrounded: false)
            XCTAssertEqual(own.phase, .connected, "\(busy)")
            XCTAssertEqual(own.smoothedRttMs != nil, busy == .nothing, "\(busy)")
            host.client.handleSceneDidEnterBackground()
        }
    }

    func testASyncEndsWithItsSocket() async throws {
        let host = try await SlowNetHost(), core = host.bridge.core
        host.client.beginHostSync(environmentID: "env-1", token: "page")
        XCTAssertEqual(core.syncing, [true])
        await host.socketState("disconnected")
        XCTAssertEqual(core.syncing, [true, false])
        host.client.endHostSync(environmentID: "env-1", token: "page")
        XCTAssertEqual(core.syncing, [true, false])
        host.client.handleSceneDidEnterBackground()
    }

    // MARK: Replacements

    /// Rust gives the machine to a socket the moment it connects, and drops what the one before it still brings. When that crosses with
    /// the end of the replacement, the old socket looks open and hears nothing.
    func testAReplacementThatConnectedWhileItWasGivenUpEndsBoth() async throws {
        let host = try await SlowNetHost()
        holdDials(host)
        host.client.handleNetworkPathSatisfied(isExpensive: true)
        await eventually("A second socket is dialed") { dials(host) == 2 }
        let given = try XCTUnwrap(host.bridge.inner.openedSockets.last?.socketID)
        host.answerProbes()
        await eventually("The second one is given up") { host.bridge.inner.closedSockets == [given] }
        await host.socketState("connected", socketID: given)
        XCTAssertTrue(host.bridge.inner.closedSockets.contains(host.socketID), "Nothing it brings arrives any more")
        await eventually("The machine is dialed again") { dials(host) == 3 }
        let next = try XCTUnwrap(host.bridge.inner.openedSockets.last?.socketID)
        XCTAssertNotEqual(next, given)
        await host.socketState("connected", socketID: given)
        XCTAssertNil(host.client.lock.withLock { host.client.socketIDByEnv["env-1"] }, "It is closed for good")
        await host.socketState("connected", socketID: next)
        XCTAssertEqual(host.client.lock.withLock { host.client.socketIDByEnv["env-1"] }, next)
        XCTAssertFalse(host.bridge.inner.closedSockets.contains(next))
        host.client.handleSceneDidEnterBackground()
    }

    /// The machine removed this phone, so it would refuse the second socket too.
    func testARemovedPhoneGivesUpTheSecondSocketToo() async throws {
        let host = try await SlowNetHost(), client = host.client
        holdDials(host)
        client.handleNetworkPathSatisfied(isExpensive: true)
        await eventually("A second socket is dialed") { dials(host) == 2 }
        let next = try XCTUnwrap(host.bridge.inner.openedSockets.last?.socketID)
        host.bridge.inner.triggerWake(with: NativeChangeBatch(changes: [.socketStateChanged(
            environmentID: "env-1", socketID: host.socketID, state: "disconnected", detail: "closeCode=4401 refusalReason=unlisted"
        )], hasMore: false))
        await quiet(host)
        XCTAssertTrue(host.bridge.inner.closedSockets.contains(next))
        XCTAssertNil(client.lock.withLock { client.pendingSocketIDByEnv["env-1"] })
        XCTAssertEqual(client.socketGovernor.replacementSocketCount, 0)
        await host.socketState("connected", socketID: next)
        XCTAssertNil(client.lock.withLock { client.socketIDByEnv["env-1"] })
        XCTAssertTrue(client.lock.withLock { client.revokedEnvIDs.contains("env-1") })
        XCTAssertEqual(dials(host), 2)
        client.handleSceneDidEnterBackground()
    }

    func testANewAddressKeepsASocketThatCannotBeReplacedYet() async throws {
        let host = try await SlowNetHost(), link = host.client.connectionRecovery.link
        link.note(.closed(closeCode: 4430, retryAtMs: nil), environmentID: "env-1", socketID: "beside", nowMs: LiveGoatCoreClient.epochMs())
        host.client.applyMachineDeviceOverrides(changeKind: .directAddresses, affectedEnvironmentID: "env-1")
        await quiet(host)
        XCTAssertEqual(host.client.lock.withLock { host.client.socketIDByEnv["env-1"] }, host.socketID)
        XCTAssertEqual(host.bridge.inner.closedSockets, [])
        link.forget(environmentID: "env-1")
        host.client.applyMachineDeviceOverrides(changeKind: .directAddresses, affectedEnvironmentID: "env-1")
        await quiet(host)
        XCTAssertEqual(host.bridge.inner.closedSockets, [host.socketID], "Otherwise it is dialed at the new address")
        XCTAssertEqual(dials(host), 2)
        host.client.handleSceneDidEnterBackground()
    }

    func testTheOldSocketThatAnswersFirstStays() async throws {
        let host = try await SlowNetHost()
        holdDials(host)
        host.client.handleNetworkPathSatisfied(isExpensive: true)
        await eventually("A second socket is dialed") { dials(host) == 2 }
        let next = try XCTUnwrap(host.bridge.inner.openedSockets.last?.socketID)
        host.answerProbes()
        await eventually("The second one is given up") { host.bridge.inner.closedSockets == [next] }
        XCTAssertEqual(host.bridge.core.steps(of: next), [.connecting, .closed(closeCode: 1006, retryAtMs: nil)], "The machine is still wanted")
        await quiet(host)
        XCTAssertEqual(host.client.lock.withLock { host.client.socketIDByEnv["env-1"] }, host.socketID)
        XCTAssertEqual(host.client.socketGovernor.replacementSocketCount, 0)
        host.client.handleSceneDidEnterBackground()
    }

    /// The old socket answers within a second of the return, as it does for a call that goes on.
    func testAWakeDialsBesideASilentSocketAfterASecond() async throws {
        let host = try await SlowNetHost()
        host.client.setForegroundProbeTimeoutForTesting(30)
        holdDials(host)
        wake(host)
        await quiet(host, 500)
        XCTAssertEqual(dials(host), 1)
        await eventually("After a second there is another") { dials(host) == 2 }
        XCTAssertEqual(host.client.lock.withLock { host.client.socketIDByEnv["env-1"] }, host.socketID)

        let answering = try await SlowNetHost()
        holdDials(answering)
        wake(answering)
        await eventually("It is asked") { answering.client.hasActiveForegroundProbeForTesting }
        answering.answerProbes()
        await quiet(answering, 1_300)
        XCTAssertEqual(dials(answering), 1)
        host.client.handleSceneDidEnterBackground()
        answering.client.handleSceneDidEnterBackground()
    }

    /// The probe of the old socket runs out while the second one is on its way.
    func testADeadSocketStaysUntilItsReplacementDecides() async throws {
        for connects in [true, false] {
            let host = try await SlowNetHost()
            host.client.setForegroundProbeTimeoutForTesting(0.1)
            holdDials(host)
            host.client.handleNetworkPathSatisfied(isExpensive: true)
            await eventually("A second socket is dialed") { dials(host) == 2 }
            await eventually("The probe runs out") { !host.client.hasActiveForegroundProbeForTesting }
            await quiet(host)
            XCTAssertFalse(host.bridge.inner.closedSockets.contains(host.socketID))
            await host.socketState(connects ? "connected" : "disconnected", socketID: host.bridge.inner.openedSockets.last?.socketID)
            await eventually("Now it is closed") { host.bridge.inner.closedSockets.contains(host.socketID) }
            if !connects { await eventually("And dialed again") { dials(host) == 3 } }
            host.client.handleSceneDidEnterBackground()
        }
    }

    func testNothingIsSentAgainWhenTheSocketIsReplaced() async throws {
        let host = try await SlowNetHost()
        host.bridge.inner.rpcResponder = nil
        let secret = Task { try await host.client.performCanonicalRPC(environmentID: "env-1", method: "secret_provide", paramsJSON: "{}") }
        await eventually("It is sent") { host.bridge.sent.contains { $0.kind == "secret_provide" } }
        host.client.handleNetworkPathSatisfied(isExpensive: true)
        do { _ = try await secret.value; XCTFail("The answer is lost") } catch {}
        await quiet(host)
        XCTAssertNotEqual(host.client.lock.withLock { host.client.socketIDByEnv["env-1"] }, host.socketID)
        XCTAssertEqual(host.bridge.sent.filter { $0.kind == "secret_provide" }.count, 1)
        host.client.handleSceneDidEnterBackground()
    }

    func testTheBackgroundKeepsOneSocketAndAsksNothing() async throws {
        let host = try await SlowNetHost()
        holdDials(host)
        host.client.handleNetworkPathSatisfied(isExpensive: true)
        await eventually("A second socket is dialed") { dials(host) == 2 }
        host.client.handleSceneDidEnterBackground()
        XCTAssertEqual(host.client.socketGovernor.replacementSocketCount, 0)
        XCTAssertFalse(host.client.hasActiveForegroundProbeForTesting)
        let asked = host.bridge.rawTexts.count
        host.client.handleNetworkPathSatisfied(isExpensive: true)
        await quiet(host, 1_200)
        XCTAssertEqual(dials(host), 2)
        XCTAssertEqual(host.bridge.rawTexts.count, asked)
    }

    // MARK: The governor

    func testASecondSocketTakesTheSlotOnlyOnceItIsConnected() {
        let governor = LiveMobileSocketGovernor()
        _ = governor.setHomeEnvironmentID("a")
        _ = governor.requestDial(environmentID: "a", socketID: "s1", routeKind: .relay, demand: .homeOrExisting)
        governor.confirmConnected(environmentID: "a", socketID: "s1")
        XCTAssertEqual(
            governor.requestDial(environmentID: "a", socketID: "s2", routeKind: .relay, demand: .homeOrExisting, besideLive: true),
            .allow(role: .home, evicted: [])
        )
        XCTAssertEqual(governor.replacementSocketCount, 1)
        guard case .allow(_, let evicted) = governor.requestDial(
            environmentID: "a", socketID: "s3", routeKind: .relay, demand: .homeOrExisting, besideLive: true
        ) else { return XCTFail("The dial is allowed") }
        XCTAssertEqual(evicted.map(\.socketID), ["s2"], "At most two sockets to one machine")
        governor.confirmConnected(environmentID: "a", socketID: "s3")
        XCTAssertEqual(governor.replacementSocketCount, 0)
        governor.releaseSocket(environmentID: "a", socketID: "s1")
        XCTAssertTrue(governor.isSlotHeld(for: "a"), "The slot belongs to the new one")
        _ = governor.requestDial(environmentID: "a", socketID: "s4", routeKind: .relay, demand: .homeOrExisting, besideLive: true)
        XCTAssertEqual(Set(governor.removeMachine("a").map(\.socketID)), ["s3", "s4"])
    }

    // MARK: The notice

    func testTheScreenSaysSlowOnlyWhenTheLinkIs() async throws {
        let host = try await SlowNetHost(), core = host.bridge.core
        host.client.threadOpens.timing.pageTimeout = .seconds(60)
        host.bridge.savePage("thr-1", SlowNetHost.page(SlowNetHost.messages(1...3)))
        host.bridge.answersPages = false
        let vm = host.screen()
        var now = Date()
        vm.opening.now = { now }
        let load = Task { await vm.load() }
        await eventually("The page is asked for") { !host.bridge.newestPages.isEmpty }
        now += 5
        for phase in [NativeLinkPhase.connected, .syncing, .probing] {
            core.health = NativeLinkHealth(environmentID: "env-1", phase: phase)
            vm.syncSocketStatus()
            XCTAssertEqual(vm.linkState, .syncing)
        }
        core.health = NativeLinkHealth(environmentID: "env-1", phase: .degraded, showSlowNotice: true)
        now += 1
        vm.syncSocketStatus()
        XCTAssertEqual(vm.linkState, .slow)
        XCTAssertEqual(vm.openPresentation(locale: Locale(identifier: "ko")).row?.text, "연결 느림 · 저장된 메시지 표시 중")
        core.health = NativeLinkHealth(environmentID: "env-1", phase: .connected)
        now += 1
        vm.syncSocketStatus()
        XCTAssertEqual(vm.linkState, .syncing)
        load.cancel()
        await load.value
        host.client.handleSceneDidEnterBackground()
    }
}

/// A Rust core with link health, for tests. It leaves every decision to the phone until a test gives it one.
final class LinkCoreDouble: @unchecked Sendable {
    private let lock = NSLock()
    private var storedSteps: [(socketID: String, step: NativeLinkObservation)] = []
    private var storedCalls: [String] = [], storedPongs: [String] = [], storedSyncing: [Bool] = []
    private var storedKeepalive: Bool?, storedAllows = false, storedWakes = 0, storedPings: UInt32 = 0
    private var storedHealth: NativeLinkHealth?, storedDeadline: UInt64?, storedPen: NativePenSocketLinkHealth?, storedGrants = false
    private var storedDue: [(environmentID: String, socketID: String)] = []

    var dueProbes: [(environmentID: String, socketID: String)] {
        get { lock.withLock { storedDue } }
        set { lock.withLock { storedDue = newValue } }
    }
    var calls: [String] { lock.withLock { storedCalls } }
    var pongs: [String] { lock.withLock { storedPongs } }
    var syncing: [Bool] { lock.withLock { storedSyncing } }
    var keepalive: Bool? { lock.withLock { storedKeepalive } }
    var allowsReplacements: Bool { lock.withLock { storedAllows } }
    var wakes: Int { lock.withLock { storedWakes } }
    var pings: UInt32 { lock.withLock { storedPings } }
    var health: NativeLinkHealth? { get { lock.withLock { storedHealth } } set { lock.withLock { storedHealth = newValue } } }
    var deadlineMs: UInt64? { get { lock.withLock { storedDeadline } } set { lock.withLock { storedDeadline = newValue } } }
    var pen: NativePenSocketLinkHealth? { get { lock.withLock { storedPen } } set { lock.withLock { storedPen = newValue } } }
    var grantsPing: Bool { get { lock.withLock { storedGrants } } set { lock.withLock { storedGrants = newValue } } }

    func steps(of socketID: String) -> [NativeLinkObservation] { lock.withLock { storedSteps.filter { $0.socketID == socketID }.map(\.step) } }
    func note(_ call: String) { lock.withLock { storedCalls.append(call) } }
    fileprivate func add(_ step: NativeLinkObservation, _ socketID: String) { lock.withLock { storedSteps.append((socketID, step)) } }
    fileprivate func setKeepalive(_ on: Bool) { lock.withLock { storedKeepalive = on } }
    fileprivate func setAllows(_ on: Bool) { lock.withLock { storedAllows = on } }
    fileprivate func addWake() { lock.withLock { storedWakes += 1 } }
    fileprivate func addPong(_ socketID: String) { lock.withLock { storedPongs.append(socketID) } }
    fileprivate func addSyncing(_ on: Bool) { lock.withLock { storedSyncing.append(on) } }
    fileprivate func takeDue() -> [(environmentID: String, socketID: String)] { lock.withLock { defer { storedDue = [] }; return storedDue } }
    fileprivate func ping() -> UInt32 { lock.withLock { storedPings += 1; return storedPings } }
}

extension SlowNetBridge: NativeLinkHealthBridge {
    var hasCoreLinkHealth: Bool { true }
    func setForegroundKeepaliveEnabled(_ enabled: Bool, nowMs: UInt64) { core.setKeepalive(enabled) }
    func setParallelReplacementEnabled(_ enabled: Bool, nowMs: UInt64) { core.setAllows(enabled) }
    func onForegroundWake(nowMs: UInt64) { core.addWake() }
    func onNetworkPathChange(nowMs: UInt64) { core.note("path") }
    func onInboundProgress(environmentID: String, socketID: String, idleMs: UInt64, uplinkBusy: Bool, nowMs: UInt64) {
        core.note("progress \(socketID) \(idleMs) \(uplinkBusy)")
    }
    func onKeepalivePong(environmentID: String, socketID: String, nowMs: UInt64) { core.addPong(socketID) }
    func setHostSyncing(environmentID: String, syncing: Bool, nowMs: UInt64) { core.addSyncing(syncing) }
    func reportLinkObservation(environmentID: String, socketID: String, observation: NativeLinkObservation, nowMs: UInt64) {
        core.add(observation, socketID)
    }
    func linkHealth(environmentID: String, nowMs: UInt64) -> NativeLinkHealth? { core.health }
    func nextDeadlineMs(nowMs: UInt64) -> UInt64? { core.deadlineMs }
    func takeDueProbes() -> [(environmentID: String, socketID: String)] { core.takeDue() }
    func socketLinkHealth(socketID: String) -> NativePenSocketLinkHealth? { core.pen }
    func isClientPingGranted(socketID: String) -> Bool { core.grantsPing }
    func sendClientPing(socketID: String) -> UInt32? { core.ping() }
    func penRetireStaleTunnels() -> Bool { true }
}
