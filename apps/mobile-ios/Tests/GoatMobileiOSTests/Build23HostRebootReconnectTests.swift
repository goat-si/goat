import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 23 L7: a paired machine that shuts down and comes back must reconnect on its own, and pull-to-refresh must
/// recover a wedged connection, without a force-kill. The bridge is a fake host the tests stop, wedge and restart.
final class Build23HostRebootReconnectTests: XCTestCase {
    private static let hub = "env-hub-23"
    private static let hubNode = "node-hub-23"
    private static let peer = "11111111-2222-4333-8444-555555555555"
    private static let thread = "thr-23"

    private enum HostMode { case answering, wedged }

    /// What the fake host does with the next dial, switched by a test while the client runs.
    private final class HostSwitch: @unchecked Sendable {
        private let lock = NSLock()
        private var mode: HostMode
        init(_ mode: HostMode) { self.mode = mode }
        func set(_ next: HostMode) { lock.withLock { mode = next } }
        func reply(environmentID: String, request: PenOpenSocketRequest) -> NativeChangeBatch {
            guard lock.withLock({ mode }) == .answering else { return NativeChangeBatch(changes: [], hasMore: false) }
            return NativeChangeBatch(
                changes: [.socketStateChanged(environmentID: environmentID, socketID: request.socketID, state: "connected", detail: nil)],
                hasMore: false
            )
        }
    }

    private func makeClient(
        bridge: FakeNativeClientBridge, host: HostSwitch, backoff: TimeInterval = 60, others: [String] = []
    ) -> LiveGoatCoreClient {
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        store.savePairedMachines(([Self.hub] + others).map {
            PersistedPairedMachineRecord(
                environmentID: $0, nodeID: $0 == Self.hub ? Self.hubNode : "node-\($0)", displayName: "Hub",
                remoteNoisePubB64: Data(repeating: 0x23, count: 32).base64EncodedString(),
                relays: ["https://relay.example.test"], direct: ["100.64.0.23:8787"],
                hostAddress: "100.64.0.23:8787", routeKindRaw: ConnectionRouteKind.penRelay.rawValue
            )
        })
        bridge.openSocketHandler = { envID, request, _ in host.reply(environmentID: envID, request: request) }
        return LiveGoatCoreClient(
            bridge: bridge, identity: .preview, machineStore: store,
            reconnectBaseDelaySeconds: backoff, reconnectMaxDelaySeconds: backoff, enableNetworkMonitor: false
        )
    }

    private func drop(_ bridge: FakeNativeClientBridge, _ environmentID: String = hub, socketID: String, code: UInt16, refusal: String? = nil) {
        let detail = "closeCode=\(code)" + (refusal.map { " refusalReason=\($0)" } ?? "")
        bridge.triggerWake(with: NativeChangeBatch(
            changes: [.socketStateChanged(environmentID: environmentID, socketID: socketID, state: "disconnected", detail: detail)],
            hasMore: false
        ))
    }

    /// Pen's close as the native bridge reports it: the state change, then the listener with the refusal reason. Rust
    /// stores the reason before the state change (pen_bridge.rs), so the client can already read it there.
    private func dropFromPen(_ bridge: FakeNativeClientBridge, socketID: String, code: UInt16, refusal: String?) {
        drop(bridge, socketID: socketID, code: code, refusal: refusal)
        bridge.socketCloseDetailHandler?(Self.hub, socketID, code, "closed", refusal)
    }

    private func settle(_ client: LiveGoatCoreClient) async {
        await client.waitForDrainIdle()
        await client.waitForDrainIdle()
    }

    private func waitUntil(_ what: String, timeout: TimeInterval = 3, _ condition: @escaping @Sendable () -> Bool) async {
        let met = XCTNSPredicateExpectation(predicate: NSPredicate { _, _ in condition() }, object: nil)
        let result = await XCTWaiter().fulfillment(of: [met], timeout: timeout)
        XCTAssertEqual(result, .completed, what)
    }

    private func isOnline(_ client: LiveGoatCoreClient) -> Bool {
        client.lock.withLock { client.connectionStatusByEnv[Self.hub] == .online && client.socketIDByEnv[Self.hub] != nil }
    }

    private func socketID(_ client: LiveGoatCoreClient) -> String? { client.lock.withLock { client.socketIDByEnv[Self.hub] } }

    private static func threadSubscriptions(_ bridge: FakeNativeClientBridge) -> Int {
        bridge.subscribedTopics.filter { $0.topic == "subscribe_thread" && ($0.paramsJSON ?? "").contains(thread) }.count
    }

    // MARK: - Pull-to-refresh

    func testPullWhileBackedOffRedialsNowAndResubscribesWorkspaceAndOpenThread() async throws {
        let bridge = FakeNativeClientBridge(), host = HostSwitch(.answering)
        let client = makeClient(bridge: bridge, host: host)
        _ = try await client.loadWorkspaceSnapshot()
        await settle(client)
        client.focusThreadSurface(threadID: HostScopedThreadID.format(environmentID: Self.hub, threadID: Self.thread), machineID: Self.hub)

        drop(bridge, socketID: try XCTUnwrap(socketID(client)), code: 1006)
        await settle(client)
        XCTAssertTrue(client.hasPendingReconnectTimerForTesting, "The drop leaves a 60 s backoff timer")
        XCTAssertFalse(isOnline(client))
        bridge.subscribedTopics.removeAll()

        await client.forceReconnectAndRefresh()
        await settle(client)
        bridge.sayHello(environmentID: Self.hub, socketID: try XCTUnwrap(socketID(client)))
        await settle(client)

        XCTAssertEqual(bridge.openedSockets.count, 2, "A pull must not wait for the backoff timer")
        XCTAssertTrue(isOnline(client))
        XCTAssertFalse(client.hasPendingReconnectTimerForTesting)
        let topics = Set(bridge.subscribedTopics.map(\.topic))
        XCTAssertTrue(topics.isSuperset(of: ["subscribe_cards", "subscribe_inbox", "subscribe_fleet_summary", "subscribe_thread"]), "\(topics)")
    }

    func testPullReplacesAWedgedDial() async throws {
        let bridge = FakeNativeClientBridge(), host = HostSwitch(.wedged)
        let client = makeClient(bridge: bridge, host: host)
        client.setConnectionRecoveryIntervalsForTesting(freshDialGrace: 0)
        _ = try await client.loadWorkspaceSnapshot()
        await settle(client)
        let wedged = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        host.set(.answering)

        await client.forceReconnectAndRefresh()
        await settle(client)

        XCTAssertTrue(bridge.closedSockets.contains(wedged), "The wedged dial must be cancelled")
        XCTAssertEqual(bridge.openedSockets.count, 2)
        XCTAssertTrue(isOnline(client))
    }

    func testPullReplacesAHalfOpenSocketAndClearsTheOfflineState() async throws {
        let bridge = FakeNativeClientBridge(), host = HostSwitch(.answering)
        let client = makeClient(bridge: bridge, host: host)
        client.setForegroundProbeTimeoutForTesting(0.05)
        let workspace = await WorkspaceViewModel(client: client, identity: .preview)
        await workspace.refresh()
        await settle(client)
        let dead = try XCTUnwrap(socketID(client))

        // The host rebooted without a close: the socket still reads as connected and never answers.
        await workspace.forceReconnectAndRefresh()
        await settle(client)

        XCTAssertTrue(bridge.closedSockets.contains(dead), "The dead socket must be torn down before the redial")
        XCTAssertEqual(bridge.openedSockets.count, 2)
        XCTAssertNotEqual(socketID(client), dead)
        let status = await workspace.machines.first?.status
        XCTAssertEqual(status, .online)
    }

    func testPullKeepsASocketThatAnswers() async throws {
        let bridge = FakeNativeClientBridge(), host = HostSwitch(.answering)
        let client = makeClient(bridge: bridge, host: host)
        client.setForegroundProbeTimeoutForTesting(5)
        _ = try await client.loadWorkspaceSnapshot()
        await settle(client)
        let live = try XCTUnwrap(socketID(client))

        async let pull: Void = client.forceReconnectAndRefresh()
        await waitUntil("The pull probes the socket") { bridge.rawFramesSent.contains { $0.text.contains("probe-fg-") } }
        bridge.emitInboundFrame(environmentID: Self.hub, socketID: live, rawJSON: #"{"type":"host_status"}"#)
        await pull

        XCTAssertEqual(socketID(client), live, "A healthy socket keeps its turns and calls")
        XCTAssertEqual(bridge.openedSockets.count, 1)
    }

    // MARK: - Liveness while the app stays open

    func testHalfOpenSocketIsFoundAndReplacedWithoutAnyUserAction() async throws {
        let bridge = FakeNativeClientBridge(), host = HostSwitch(.answering)
        let client = makeClient(bridge: bridge, host: host)
        client.setConnectionRecoveryIntervalsForTesting(heartbeat: 0.05, heartbeatProbeTimeout: 0.05)
        _ = try await client.loadWorkspaceSnapshot()
        await settle(client)
        let dead = try XCTUnwrap(bridge.openedSockets.first?.socketID)

        await waitUntil("The heartbeat replaces a silent socket") { bridge.closedSockets.contains(dead) && bridge.openedSockets.count >= 2 }
        client.handleSceneDidEnterBackground()
    }

    /// The 0/N watchdog only runs with no socket at all, so a second machine that is online must not hide a stuck home dial.
    func testWedgedHomeDialIsReplacedWhileAnotherMachineIsOnline() async throws {
        let bridge = FakeNativeClientBridge(), host = HostSwitch(.wedged)
        let client = makeClient(bridge: bridge, host: host)
        client.setForegroundWatchdogIntervalsForTesting(interval: 60, pendingDialTimeout: 0.05)
        client.setConnectionRecoveryIntervalsForTesting(heartbeat: 0.1, heartbeatProbeTimeout: 5)
        client.lock.withLock { client.socketIDByEnv["env-other"] = "sock-other"; client.connectionStatusByEnv["env-other"] = .online }
        _ = try await client.loadWorkspaceSnapshot()
        await settle(client)
        let wedged = try XCTUnwrap(bridge.openedSockets.first?.socketID)

        await waitUntil("The heartbeat cancels the stuck dial") { bridge.closedSockets.contains(wedged) }
        XCTAssertTrue(client.hasPendingReconnectTimerForTesting, "and leaves a redial scheduled")
        client.handleSceneDidEnterBackground()
    }

    func testBackgroundStopsTheHeartbeat() async throws {
        let bridge = FakeNativeClientBridge(), host = HostSwitch(.answering)
        let client = makeClient(bridge: bridge, host: host)
        _ = try await client.loadWorkspaceSnapshot()
        await settle(client)
        XCTAssertTrue(client.hasConnectionHeartbeatForTesting)
        client.handleSceneDidEnterBackground()
        XCTAssertFalse(client.hasConnectionHeartbeatForTesting)
    }

    // MARK: - 4401 while the host restarts

    func testOnlyAnUnlistedRefusalIsPermanent() throws {
        let bridge = FakeNativeClientBridge()
        let client = makeClient(bridge: bridge, host: HostSwitch(.answering))
        func code(_ detail: String?) -> UInt16? {
            client.effectiveSocketCloseCode(environmentID: Self.hub, socketID: "pen-\(Self.hub)-1", detail: detail)
        }
        XCTAssertEqual(code("closeCode=4401"), 1006, "A live session ended by a host restart")
        XCTAssertEqual(code("closeCode=4401 refusalReason=unregistered"), 1006, "GOAT there is restarting")
        XCTAssertEqual(code("closeCode=4401 refusalReason=unlisted"), 4401, "The machine removed this phone")
        XCTAssertEqual(code("closeCode=4404"), 4404)
        XCTAssertNil(code(nil))
    }

    func testADialRefusedAsUnlistedStaysPermanent() async throws {
        let bridge = FakeNativeClientBridge(), host = HostSwitch(.wedged)
        let client = makeClient(bridge: bridge, host: host)
        _ = try await client.loadWorkspaceSnapshot()
        await settle(client)
        let dial = try XCTUnwrap(bridge.openedSockets.first?.socketID)
        dropFromPen(bridge, socketID: dial, code: 4401, refusal: "unlisted")
        await settle(client)
        XCTAssertEqual(client.effectiveSocketCloseCode(environmentID: Self.hub, socketID: dial, detail: "closeCode=4401"), 4401)

        await client.forceReconnectAndRefresh()
        await settle(client)
        XCTAssertEqual(bridge.openedSockets.count, 1, "A removed phone must pair again")
        XCTAssertEqual(client.lock.withLock { client.connectionStatusByEnv[Self.hub] }, .authExpired)
    }

    func testPullRecoversAHostThatClosedWith4401WhileRestarting() async throws {
        let bridge = FakeNativeClientBridge(), host = HostSwitch(.answering)
        let client = makeClient(bridge: bridge, host: host)
        _ = try await client.loadWorkspaceSnapshot()
        await settle(client)
        dropFromPen(bridge, socketID: try XCTUnwrap(socketID(client)), code: 4401, refusal: nil)
        await settle(client)

        await client.forceReconnectAndRefresh()
        await settle(client)
        XCTAssertEqual(bridge.openedSockets.count, 2)
        XCTAssertTrue(isOnline(client))
    }

    func testAHostThatClosesWith4401WhileRestartingIsRedialedWithoutAnyUserAction() async throws {
        let bridge = FakeNativeClientBridge(), host = HostSwitch(.answering)
        let client = makeClient(bridge: bridge, host: host, backoff: 0.02)
        _ = try await client.loadWorkspaceSnapshot()
        await settle(client)
        dropFromPen(bridge, socketID: try XCTUnwrap(socketID(client)), code: 4401, refusal: nil)
        await waitUntil("The client redials on its own") { bridge.openedSockets.count == 2 }
        await settle(client)
        XCTAssertTrue(isOnline(client))
    }

    func testForegroundRecoversAHostThatRefusedAsUnregistered() async throws {
        let bridge = FakeNativeClientBridge(), host = HostSwitch(.wedged)
        let client = makeClient(bridge: bridge, host: host)
        _ = try await client.loadWorkspaceSnapshot()
        await settle(client)
        dropFromPen(bridge, socketID: try XCTUnwrap(bridge.openedSockets.first?.socketID), code: 4401, refusal: "unregistered")
        await settle(client)
        host.set(.answering)

        client.handleSceneDidEnterBackground()
        client.handleSceneDidBecomeActive()
        await settle(client)
        XCTAssertTrue(isOnline(client))
    }

    func testEveryRedialClearsTheRustRevocationLatchFirst() async throws {
        let bridge = FakeNativeClientBridge(), host = HostSwitch(.answering)
        let client = makeClient(bridge: bridge, host: host)
        let cleared = LockedValue<[Int]>([])
        client.setRevocationClearerForTesting { _ in cleared.withValue { $0.append(bridge.openedSockets.count) } }
        _ = try await client.loadWorkspaceSnapshot()
        await settle(client)
        drop(bridge, socketID: try XCTUnwrap(socketID(client)), code: 1006)
        await settle(client)
        await client.forceReconnectAndRefresh()
        XCTAssertEqual(cleared.withValue { $0 }, [0, 1], "Cleared before each of the two dials")
    }

    // MARK: - 4430, the relay's data cap

    func testNoRetryDialsWithinAMinuteOfTheDataCap() async throws {
        let bridge = FakeNativeClientBridge(), host = HostSwitch(.answering)
        let client = makeClient(bridge: bridge, host: host, backoff: 0.01)
        client.setConnectionRecoveryIntervalsForTesting(settleDeadline: 0.05)
        _ = try await client.loadWorkspaceSnapshot()
        await settle(client)
        drop(bridge, socketID: try XCTUnwrap(socketID(client)), code: 4430)
        await settle(client)
        await client.forceReconnectAndRefresh()
        client.handleNetworkPathSatisfied(isExpensive: false)
        client.handleSceneDidEnterBackground()
        client.handleSceneDidBecomeActive()
        _ = try await client.reconnectMachine(id: Self.hub)
        client.runForegroundReconnectWatchdogTickForTesting()
        client.explicitDialPairedMachineIfNeeded(environmentID: Self.hub)
        await settle(client)
        XCTAssertEqual(bridge.openedSockets.count, 1)
        XCTAssertEqual(client.lock.withLock { client.reconnectWorkItemByEnv.count }, 1, "One wake")
        XCTAssertEqual(client.lock.withLock { client.connectionStatusByEnv[Self.hub] }, .offline)
        client.handleSceneDidEnterBackground()
    }

    func testTheDataCapEndsWithOneDialAlsoForAMachineThatIsNotTheHome() async throws {
        let other = "env-other-23"
        for (environmentID, asksAgain, leaves) in [(Self.hub, false, false), (other, false, false), (other, true, true)] {
            let bridge = FakeNativeClientBridge(), host = HostSwitch(.answering), name = "\(environmentID) leaves \(leaves)", floor = leaves ? 2 : 0.6
            let client = makeClient(bridge: bridge, host: host, others: [other])
            client.connectionRecovery.updateIntervals { $0.dataCapFloor = floor }
            _ = try await client.loadWorkspaceSnapshot()
            await settle(client)
            client.explicitDialPairedMachineIfNeeded(environmentID: environmentID)
            await settle(client)
            if !asksAgain { client.focusThreadSurface(threadID: HostScopedThreadID.format(environmentID: environmentID, threadID: Self.thread), machineID: environmentID) }
            let closed = ContinuousClock.now
            drop(bridge, environmentID, socketID: try XCTUnwrap(client.lock.withLock { client.socketIDByEnv[environmentID] }), code: 4430)
            await settle(client)
            if asksAgain { client.explicitDialPairedMachineIfNeeded(environmentID: environmentID) }
            if leaves {
                client.handleSceneDidEnterBackground()
                await waitUntil("The wait ends while the app is away") { client.connectionRecovery.dataCapRemaining(environmentID: environmentID) == nil }
                client.handleSceneDidBecomeActive()
            }
            await waitUntil("\(name): it is dialed") { client.lock.withLock { client.socketIDByEnv[environmentID] != nil } }
            XCTAssertGreaterThanOrEqual((ContinuousClock.now - closed) / .seconds(1), floor, name)
            await settle(client)
            XCTAssertEqual(bridge.openedSockets.filter { $0.nodeID == (environmentID == other ? "node-\(other)" : Self.hubNode) }.count, 2, name)
            client.handleSceneDidEnterBackground()
        }
    }

    func testTheEndOfTheDataCapLeavesTheSlotToTheMachineInUse() async throws {
        let capped = "env-capped-23", other = "env-other-23"
        for (isFocused, isOtherOpen) in [(false, false), (true, true)] {
            let bridge = FakeNativeClientBridge(), host = HostSwitch(.answering)
            let client = makeClient(bridge: bridge, host: host, others: [capped, other])
            client.connectionRecovery.updateIntervals { $0.dataCapFloor = 0.3 }
            func socket(_ id: String) -> String? { client.lock.withLock { client.socketIDByEnv[id] } }
            _ = try await client.loadWorkspaceSnapshot()
            client.explicitDialPairedMachineIfNeeded(environmentID: capped)
            await settle(client)
            if isFocused { client.socketGovernor.focusMachine(capped) }
            drop(bridge, capped, socketID: try XCTUnwrap(socket(capped)), code: 4430)
            await settle(client)
            if isOtherOpen { client.explicitDialPairedMachineIfNeeded(environmentID: other) }
            await settle(client)
            let kept = socket(other)
            XCTAssertEqual(kept != nil, isOtherOpen)
            await waitUntil("The timer fires") { !client.hasPendingReconnectTimerForTesting }
            await settle(client)
            XCTAssertEqual(socket(other), kept)
            XCTAssertNil(socket(capped), "Nobody looks at it")
            client.handleSceneDidEnterBackground()
        }
    }

    func testTheDataCapOfAnOldSocketOrAnotherMachineHoldsNothing() async throws {
        let bridge = FakeNativeClientBridge(), host = HostSwitch(.answering)
        let client = makeClient(bridge: bridge, host: host, others: ["env-other-23"])
        client.connectionRecovery.updateIntervals { $0.settleDeadline = 0.05 }
        _ = try await client.loadWorkspaceSnapshot()
        await settle(client)
        let old = try XCTUnwrap(socketID(client))
        drop(bridge, "env-other-23", socketID: "gone", code: 4430)
        for (count, code) in [(2, 1006), (3, 1006)] as [(Int, UInt16)] {
            drop(bridge, socketID: try XCTUnwrap(socketID(client)), code: code)
            await settle(client)
            drop(bridge, socketID: old, code: 4430)
            await settle(client)
            await client.forceReconnectAndRefresh()
            await settle(client)
            XCTAssertEqual(bridge.openedSockets.count, count)
        }
        client.handleSceneDidEnterBackground()
    }

    // MARK: - Relayed machine restart

    private func openPeerThread(_ client: LiveGoatCoreClient, _ bridge: FakeNativeClientBridge) async throws -> String {
        _ = try await client.loadWorkspaceSnapshot()
        await settle(client)
        let socket = try XCTUnwrap(socketID(client))
        emitFleet(bridge, socket: socket, seq: 1, peerState: "online")
        client.focusThreadSurface(threadID: HostScopedThreadID.format(environmentID: Self.peer, threadID: Self.thread), machineID: Self.peer)
        client.resubscribeFocusedThreadIfNeeded(environmentID: Self.hub)
        XCTAssertEqual(Self.threadSubscriptions(bridge), 1)
        return socket
    }

    private func emitFleet(_ bridge: FakeNativeClientBridge, socket: String, seq: Int, peerState: String) {
        bridge.emitInboundFrame(
            environmentID: Self.hub, socketID: socket,
            rawJSON: #"{"type":"fleet_summary","seq":\#(seq),"homeNodeId":"\#(Self.hub)","machines":[{"machine":{"nodeId":"\#(Self.peer)","name":"Mac mini"},"state":"\#(peerState)","enabled":true,"hidden":false}]}"#
        )
    }

    private func emitUnreachable(_ bridge: FakeNativeClientBridge, socket: String) {
        bridge.emitInboundFrame(
            environmentID: Self.hub, socketID: socket,
            rawJSON: #"{"type":"error","subId":"sub-peer","code":"remote_unreachable","message":"Mac mini is offline or unreachable"}"#
        )
    }

    func testOpenPeerThreadResubscribesAfterTheHubGivesUp() async throws {
        let bridge = FakeNativeClientBridge(), host = HostSwitch(.answering)
        let client = makeClient(bridge: bridge, host: host)
        client.setConnectionRecoveryIntervalsForTesting(threadRetryBase: 0.02)
        let socket = try await openPeerThread(client, bridge)
        emitUnreachable(bridge, socket: socket)
        await waitUntil("The open thread subscribes again") { Self.threadSubscriptions(bridge) >= 2 }
        XCTAssertEqual(bridge.openedSockets.count, 1, "The hub's own socket is healthy")
    }

    func testPeerBackOnlineResubscribesTheOpenThreadAtOnce() async throws {
        let bridge = FakeNativeClientBridge(), host = HostSwitch(.answering)
        let client = makeClient(bridge: bridge, host: host)
        client.setConnectionRecoveryIntervalsForTesting(threadRetryBase: 60)
        let socket = try await openPeerThread(client, bridge)
        emitUnreachable(bridge, socket: socket)
        emitFleet(bridge, socket: socket, seq: 2, peerState: "offline")
        await settle(client)
        XCTAssertEqual(Self.threadSubscriptions(bridge), 1, "Nothing to retry while the machine is away")

        emitFleet(bridge, socket: socket, seq: 3, peerState: "online")
        await settle(client)
        XCTAssertEqual(Self.threadSubscriptions(bridge), 2, "The machine came back")
    }

    /// A relayed bot chat is on screen without being the focused thread; its stream reloads on this notification.
    func testARelayedBotChatIsToldToReloadAfterTheHubGivesUp() async throws {
        let bridge = FakeNativeClientBridge(), host = HostSwitch(.answering)
        let client = makeClient(bridge: bridge, host: host)
        client.setConnectionRecoveryIntervalsForTesting(threadRetryBase: 0.02)
        _ = try await client.loadWorkspaceSnapshot()
        await settle(client)
        client.ensureThreadSubscribed(environmentID: Self.hub, rawThreadID: "bot-chat", remoteMachineWire: ["nodeId": Self.peer, "name": "Mac mini"])
        let told = expectation(forNotification: .goatLiveThreadDidChange, object: nil) {
            $0.userInfo?["rawThreadId"] as? String == "bot-chat" && $0.userInfo?["environmentId"] as? String == Self.peer
        }
        emitUnreachable(bridge, socket: try XCTUnwrap(socketID(client)))
        await fulfillment(of: [told], timeout: 3)
        client.ensureThreadSubscribed(environmentID: Self.hub, rawThreadID: "bot-chat", remoteMachineWire: ["nodeId": Self.peer, "name": "Mac mini"])
        XCTAssertEqual(bridge.subscribedTopics.filter { ($0.paramsJSON ?? "").contains("bot-chat") }.count, 2, "Its reload subscribes again")
    }

    func testAnotherMachinesFailureLeavesTheOpenThreadAlone() async throws {
        let bridge = FakeNativeClientBridge(), host = HostSwitch(.answering)
        let client = makeClient(bridge: bridge, host: host)
        client.setConnectionRecoveryIntervalsForTesting(threadRetryBase: 0.02)
        let socket = try await openPeerThread(client, bridge)
        let away = "99999999-2222-4333-8444-555555555555"
        bridge.emitInboundFrame(
            environmentID: Self.hub, socketID: socket,
            rawJSON: #"{"type":"fleet_delta","seq":2,"updated":[{"machine":{"nodeId":"\#(away)","name":"Studio"},"state":"offline","enabled":true}],"removed":[]}"#
        )
        client.ensureThreadSubscribed(environmentID: Self.hub, rawThreadID: "thr-away", remoteMachineWire: ["nodeId": away, "name": "Studio"])
        let retried = expectation(forNotification: .goatLiveThreadDidChange, object: nil) { $0.userInfo?["rawThreadId"] as? String == "thr-away" }
        bridge.emitInboundFrame(
            environmentID: Self.hub, socketID: socket,
            rawJSON: #"{"type":"error","subId":"sub-away","code":"remote_unreachable","message":"Studio is offline or unreachable"}"#
        )
        await fulfillment(of: [retried], timeout: 3)
        await settle(client)
        XCTAssertEqual(Self.threadSubscriptions(bridge), 1, "The open thread's own subscription is still running")
    }

    /// The old socket's close can arrive after its replacement is already being dialed.
    func testALateCloseOfTheOldSocketDoesNotHideAStuckRedial() async throws {
        let bridge = FakeNativeClientBridge(), host = HostSwitch(.answering)
        let client = makeClient(bridge: bridge, host: host)
        client.setForegroundProbeTimeoutForTesting(0.02)
        client.setConnectionRecoveryIntervalsForTesting(freshDialGrace: 0.01, settleDeadline: 0.2)
        _ = try await client.loadWorkspaceSnapshot()
        await settle(client)
        let old = try XCTUnwrap(socketID(client))
        host.set(.wedged)
        await client.forceReconnectAndRefresh()
        XCTAssertEqual(bridge.openedSockets.count, 2)
        let stuck = try XCTUnwrap(bridge.openedSockets.last?.socketID)
        drop(bridge, socketID: old, code: 1006)
        await settle(client)

        host.set(.answering)
        await client.forceReconnectAndRefresh()
        await settle(client)
        XCTAssertTrue(bridge.closedSockets.contains(stuck), "The next pull still sees the stuck dial")
        XCTAssertTrue(isOnline(client))
    }

    func testPullResubscribesAPeerThreadWaitingForItsRetry() async throws {
        let bridge = FakeNativeClientBridge(), host = HostSwitch(.answering)
        let client = makeClient(bridge: bridge, host: host)
        client.setForegroundProbeTimeoutForTesting(5)
        client.setConnectionRecoveryIntervalsForTesting(settleDeadline: 0.1, threadRetryBase: 60)
        let socket = try await openPeerThread(client, bridge)
        emitUnreachable(bridge, socket: socket)
        await settle(client)
        await client.forceReconnectAndRefresh()
        XCTAssertEqual(Self.threadSubscriptions(bridge), 2)
    }
}

/// A saved computer list the phone could not read at startup must survive the next pairing (SL-04).
final class Build23UnreadMachineListTests: XCTestCase {
    private final class LockableKeychain: KeychainStorageBackend, @unchecked Sendable {
        let inner = InMemoryKeychainForRealHub()
        let locked = LockedValue(false)
        func copyMatching(_ query: LegacyKeychainLookupQuery) -> KeychainLookupOutcome {
            locked.withValue { $0 } ? .interactionNotAllowed : inner.copyMatching(query)
        }
        func upsert(_ item: NativeKeychainWriteItem) -> OSStatus { inner.upsert(item) }
        func addIfAbsent(_ item: NativeKeychainWriteItem) -> OSStatus { inner.addIfAbsent(item) }
        func delete(_ query: LegacyKeychainLookupQuery) -> OSStatus { inner.delete(query) }
    }

    private func record(_ id: String) -> PersistedPairedMachineRecord {
        PersistedPairedMachineRecord(
            environmentID: id, nodeID: "node-\(id)", displayName: id, remoteNoisePubB64: "bm9pc2U", relays: [], direct: ["127.0.0.1:1"],
            hostAddress: "127.0.0.1:1", routeKindRaw: ConnectionRouteKind.directLAN.rawValue
        )
    }

    /// A store whose startup read failed over a saved list of A and B.
    private func storeWithUnreadList() -> (NativePairedMachineStore, LockableKeychain) {
        let keychain = LockableKeychain()
        NativePairedMachineStore(backend: keychain).savePairedMachines([record("A"), record("B")])
        keychain.locked.withValue { $0 = true }
        let store = NativePairedMachineStore(backend: keychain)
        XCTAssertEqual(store.persistedMachinesKeyLookup(), .interactionNotAllowed)
        return (store, keychain)
    }

    private func saved(_ keychain: LockableKeychain) -> Set<String> {
        keychain.locked.withValue { $0 = false }
        return Set(NativePairedMachineStore(backend: keychain).loadPairedMachines().map(\.environmentID))
    }

    func testPairingAfterAFailedStartupReadKeepsTheSavedComputers() {
        let (store, keychain) = storeWithUnreadList()
        keychain.locked.withValue { $0 = false }
        store.savePairedMachines([record("C")])
        XCTAssertEqual(saved(keychain), ["A", "B", "C"])
        store.savePairedMachines([])
        XCTAssertEqual(saved(keychain), ["A", "B"], "Removing the new computer still removes it")
    }

    func testNothingIsWrittenWhileTheSavedListStaysUnreadable() {
        let (store, keychain) = storeWithUnreadList()
        store.savePairedMachines([record("C")])
        XCTAssertNotEqual(store.lastWriteStatus, errSecSuccess)
        XCTAssertEqual(saved(keychain), ["A", "B"])
    }

    func testASuccessfulRetryHandsTheListBackToTheClient() {
        let (store, keychain) = storeWithUnreadList()
        keychain.locked.withValue { $0 = false }
        guard case .found = store.persistedMachinesKeyLookup() else { return XCTFail("The retry reads the list") }
        store.savePairedMachines([record("A")])
        XCTAssertEqual(saved(keychain), ["A"], "A computer the person removed stays removed")
    }
}

private final class LockedValue<Value>: @unchecked Sendable {
    private let lock = NSLock()
    private var value: Value
    init(_ value: Value) { self.value = value }
    @discardableResult
    func withValue<Result>(_ body: (inout Value) -> Result) -> Result { lock.withLock { body(&value) } }
}
