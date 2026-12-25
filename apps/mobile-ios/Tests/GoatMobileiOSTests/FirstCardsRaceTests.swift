import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// The hello of a host and the change to connected arrive on two threads. Each test stops one of them at one exact place, so
/// the order does not depend on the speed of the machine.
@MainActor
final class FirstCardsRaceTests: XCTestCase {
    private typealias Host = LaunchedHost

    /// Lets one thread wait for another, never for good.
    private final class Gate: @unchecked Sendable {
        private let semaphore = DispatchSemaphore(value: 0)
        private let lock = NSLock()
        private var isUsed = false

        func open() { semaphore.signal() }
        @discardableResult func pass() -> Bool { semaphore.wait(timeout: .now() + 20) == .success }
        /// True for the first caller only.
        func isFirst() -> Bool { lock.withLock { defer { isUsed = true }; return !isUsed } }
    }

    private struct SendFailed: Error {}

    /// A client whose first connection is gone. The next one has the ID `next`.
    private func disconnectedHost() async throws -> (host: Host, next: String) {
        let host = try await Host.connect()
        await host.goAway()
        host.client.heldFirstCards.wait = 600_000_000_000 // The end of the wait must not hide a request that was lost.
        return (host, host.socketID + "-next")
    }

    /// The hello of the new connection, on a thread of its own as in the app. Opens each gate once it is handled.
    private nonisolated static func hello(_ fake: FakeNativeClientBridge, socketID: String, then done: Gate...) {
        let frame = LiveGoatCoreClientProjections.encodeJSON([
            "type": "phone_hello", "host": ["id": Host.node, "name": "Studio"], "capabilities": Host.newHost,
            "scopes": ["orchestration:read", "orchestration:operate"],
        ])
        Thread.detachNewThread {
            fake.emitInboundFrame(environmentID: Host.env, socketID: socketID, rawJSON: frame)
            done.forEach { $0.open() }
        }
    }

    private nonisolated static func wait(for gate: Gate) { XCTAssertTrue(gate.pass()) }

    /// Waits up to 10 s for a cards request.
    private func requested(_ host: Host) async {
        for _ in 0..<1_000 where host.cardsRequests().isEmpty {
            // discipline-allow: test-fixed-sleep bounded poll of the requests sent
            try? await Task.sleep(for: .milliseconds(10))
        }
    }

    /// The whole hello is handled after the socket is connected and before its request is held.
    func testAHelloBeforeTheRequestIsHeldAsksOnceAndAnyAnswerOfTheHostCounts() async throws {
        let (host, socketID) = try await disconnectedHost()
        let fake = host.fake, gap = Gate(), helloDone = Gate()
        fake.beforeSend = { type, _ in
            guard type == "set_client_presence", gap.isFirst() else { return }
            Self.hello(fake, socketID: socketID, then: helloDone)
            helloDone.pass()
        }
        let next = await host.connectAgain()

        XCTAssertFalse(gap.isFirst(), "the hello came in the gap")
        XCTAssertEqual(next.cardsRequests().count, 1)
        XCTAssertEqual(fake.cardsRequests.map(\.socketID), [socketID], "the request goes the way that is tried again")
        XCTAssertEqual(next.frames("subscribe_cards").count, 0)

        await next.emit(["type": "cards_caught_up", "subId": "sub-cards"])
        let snapshot = try await host.client.loadWorkspaceSnapshot()
        XCTAssertFalse(snapshot.isBotsSyncing, "the list is complete")
    }

    /// The hello sends the request itself. While that is on its way the held request is dropped as a second one, then the send fails.
    func testARequestWhoseSendFailedIsSentAgain() async throws {
        let (host, socketID) = try await disconnectedHost()
        let fake = host.fake, gap = Gate(), firstSend = Gate(), sendingOrDone = Gate(), mayFail = Gate(), helloDone = Gate()
        host.client.lock.withLock { host.client.subscriptionRetryDelaysNs = [0, 1_000_000] }
        fake.beforeSend = { type, isTopic in
            if type == "set_client_presence", gap.isFirst() {
                Self.hello(fake, socketID: socketID, then: sendingOrDone, helloDone)
                sendingOrDone.pass()
            } else if type == "subscribe_cards", firstSend.isFirst() {
                if !isTopic {
                    sendingOrDone.open()
                    mayFail.pass()
                }
                throw SendFailed()
            }
        }
        let next = await host.connectAgain()
        mayFail.open()
        Self.wait(for: helloDone)

        XCTAssertFalse(firstSend.isFirst(), "one send failed")
        await requested(next)
        XCTAssertEqual(next.cardsRequests().count, 1, "the list was asked for after the failed send")
    }

    /// The send of the hello has failed before the request is held, so the held request is no second one.
    func testARequestHeldAfterAFailedSendGoesOut() async throws {
        let (host, socketID) = try await disconnectedHost()
        let fake = host.fake, gap = Gate(), firstSend = Gate(), helloDone = Gate()
        host.client.lock.withLock { host.client.subscriptionRetryDelaysNs = [0, 1_000_000] }
        fake.beforeSend = { type, _ in
            if type == "set_client_presence", gap.isFirst() {
                Self.hello(fake, socketID: socketID, then: helloDone)
                helloDone.pass()
            } else if type == "subscribe_cards", firstSend.isFirst() {
                throw SendFailed()
            }
        }
        let next = await host.connectAgain()

        XCTAssertFalse(firstSend.isFirst(), "one send failed")
        await requested(next)
        XCTAssertEqual(next.cardsRequests().count, 1)
    }

    /// The hello is handled after the socket is connected and before the phone looks for one.
    func testAHelloRightAfterTheChangeToConnectedAsksOnce() async throws {
        let (host, socketID) = try await disconnectedHost()
        let fake = host.fake, gap = Gate(), helloDone = Gate()
        // A relayed thread is open, so the new socket first asks for its machine.
        _ = host.client.socketGovernor.threadInterest.add(.init(hostEnvironmentID: Host.env, nodeID: "node-far", name: "Far")) { _ in }
        fake.beforeSend = { type, _ in
            guard type == "open_machine", gap.isFirst() else { return }
            Self.hello(fake, socketID: socketID, then: helloDone)
            helloDone.pass()
        }
        let next = await host.connectAgain()

        XCTAssertFalse(gap.isFirst(), "the hello came in the gap")
        XCTAssertEqual(next.cardsRequests().count, 1)
    }

    /// The wait is over and the request without a hello is on its way when the hello comes after all.
    func testAHelloWhileTheRequestIsBeingSentAsksForMoreOnce() async throws {
        let (host, socketID) = try await disconnectedHost()
        let fake = host.fake, gap = Gate(), helloDone = Gate()
        let next = await host.connectAgain()
        fake.beforeSend = { type, isTopic in
            guard type == "subscribe_cards", isTopic, gap.isFirst() else { return }
            Self.hello(fake, socketID: socketID, then: helloDone)
            helloDone.pass()
        }
        XCTAssertTrue(host.client.sendHeldFirstCards(environmentID: Host.env, socketID: socketID))

        XCTAssertFalse(gap.isFirst(), "the hello came in the gap")
        XCTAssertEqual(next.cardsRequests().map { $0["zeroIdleChildren"] as? Bool }, [nil, true])
        // Only the second request counts from now on.
        await next.emit(["type": "cards_caught_up", "subId": "sub-cards"])
        XCTAssertEqual(next.frames("unsubscribe").compactMap { $0["subId"] as? String }, ["sub-cards"])
        await next.emit(["type": "cards_caught_up", "subId": fake.cardsSubID])
        let snapshot = try await host.client.loadWorkspaceSnapshot()
        XCTAssertFalse(snapshot.isBotsSyncing)
    }

    /// The first send fails. While its next try waits, the hello comes and asks for more, and the older request goes out last.
    func testAHelloBeforeTheNextTryOfAFailedSendLeavesOneRequestThatCounts() async throws {
        let (host, socketID) = try await disconnectedHost()
        let fake = host.fake, failed = Gate(), secondTry = Gate(), mayRetry = Gate()
        host.client.lock.withLock { host.client.subscriptionRetryDelaysNs = [0] }
        let next = await host.connectAgain()
        fake.beforeSend = { type, isTopic in
            guard type == "subscribe_cards", isTopic else { return }
            if failed.isFirst() { throw SendFailed() }
            if secondTry.isFirst() { mayRetry.pass() }
        }
        XCTAssertTrue(host.client.sendHeldFirstCards(environmentID: Host.env, socketID: socketID))
        XCTAssertEqual(next.cardsRequests().count, 0, "the send failed")
        await next.sayHello(Host.newHost)
        XCTAssertEqual(next.frames("subscribe_cards").count, 1)
        mayRetry.open()
        for _ in 0..<1_000 where fake.cardsRequests.isEmpty {
            // discipline-allow: test-fixed-sleep bounded poll of the requests sent
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTAssertEqual(fake.cardsRequests.count, 1, "the older request went out after the newer one")

        // The host answers both. The list of the older one is not shown, and the host is told to end it once.
        await next.emit(["type": "cards_changed", "subId": "sub-cards", "cards": [Host.card("old")]])
        await next.emit(["type": "cards_caught_up", "subId": "sub-cards"])
        let early = try await host.client.loadWorkspaceSnapshot()
        XCTAssertTrue(early.isBotsSyncing)
        XCTAssertEqual(early.threads.count, 0)
        XCTAssertEqual(next.frames("unsubscribe").compactMap { $0["subId"] as? String }, ["sub-cards"])
        await next.emit(["type": "cards_changed", "subId": fake.cardsSubID, "cards": [Host.card("new")]])
        await next.emit(["type": "cards_caught_up", "subId": fake.cardsSubID])
        let snapshot = try await host.client.loadWorkspaceSnapshot()
        XCTAssertFalse(snapshot.isBotsSyncing)
        XCTAssertEqual(snapshot.threads.map(\.id), [Host.scoped("new")])
    }

    /// The first connection of the app. A thread is opened after the socket took over and before the first requests are put together.
    func testAThreadOpenedDuringTheFirstConnectionDoesNotReplaceTheFirstRequests() async throws {
        let gap = Gate(), opened = Gate()
        let host = try await Host.connect { client, fake in
            _ = client.socketGovernor.threadInterest.add(.init(hostEnvironmentID: Host.env, nodeID: "node-far", name: "Far")) { _ in }
            fake.beforeSend = { type, _ in
                guard type == "open_machine", gap.isFirst() else { return }
                Thread.detachNewThread {
                    client.ensureThreadSubscribed(environmentID: Host.env, rawThreadID: "one")
                    opened.open()
                }
                opened.pass()
            }
        }
        XCTAssertFalse(gap.isFirst(), "the thread was opened in the gap")
        await host.sayHello(Host.newHost)

        let topics = host.fake.subscribedTopics.map(\.topic)
        XCTAssertEqual(Set(topics), [
            "subscribe_thread", "subscribe_cards", "subscribe_projects", "subscribe_providers", "subscribe_inbox", "subscribe_fleet_summary",
            "subscribe_host_status", "subscribe_settings",
        ])
        XCTAssertEqual(topics.count, 8, "each once")
    }

    /// The same with cards from an earlier connection: the phone asks for what changed since then.
    func testAThreadAloneInTheKeptListDoesNotCostTheCursor() async throws {
        let host = try await Host.connect(capabilities: ["launch_pages/1"])
        await host.emit(["type": "cards_changed", "cards": [Host.card("one")]])
        await host.emit(["type": "cards_caught_up", "cursor": ["epoch": "e1", "cardSeq": 42] as [String: Any]])
        await host.goAway()
        host.client.frames.rpcSession.clearEnvironment(Host.env)
        _ = try host.client.frames.rpcSession.registerSubscription(
            scopeID: "thread::\(Host.env)::one", environmentID: Host.env, socketID: host.socketID, topic: "subscribe_thread",
            paramsJSON: #"{"threadId":"one"}"#
        )
        let next = await host.connectAgain()
        await next.sayHello(["launch_pages/1"])

        let requests = host.fake.cardsRequests.filter { $0.socketID == next.socketID }
        XCTAssertEqual(requests.count, 1)
        XCTAssertTrue(requests.first?.cursor?.contains("\"cardSeq\":42") == true)
        XCTAssertEqual(host.fake.subscribedTopics.count { $0.topic == "subscribe_thread" }, 1, "the thread is followed again")
    }
}
