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
}
