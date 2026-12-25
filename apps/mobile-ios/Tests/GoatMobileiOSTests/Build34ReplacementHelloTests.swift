import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Build 34 keeps two sockets to one machine for a moment. The machine says hello once on each. What it said on the new one must
/// outlive the close of the old one, or the phone asks for its lists as it would ask an old host, for as long as the socket lives.
@MainActor
final class Build34ReplacementHelloTests: XCTestCase {
    private typealias Host = LaunchedHost

    /// A second socket that is on its way beside the open one.
    private func beside(_ host: Host) -> Host {
        let next = Host(client: host.client, fake: host.fake, socketID: host.socketID + "-next")
        host.client.lock.withLock { host.client.pendingSocketIDByEnv[Host.env] = next.socketID }
        return next
    }

    private func socket(_ host: Host) -> String? { host.client.lock.withLock { host.client.socketIDByEnv[Host.env] } }

    /// Its hello arrives before the client hears that it is connected, and makes it the machine's socket.
    private func takeOver(_ next: Host) async {
        await next.sayHello(Host.newHost)
        await eventually("The new socket carries the machine") { socket(next) == next.socketID }
        await next.client.waitForDrainIdle()
    }

    private func assertItsHelloIsKnown(_ host: Host, file: StaticString = #filePath, line: UInt = #line) {
        let frames = host.client.frames
        XCTAssertTrue(frames.fleetPages.supportsZeroIdle(for: Host.env), "cards", file: file, line: line)
        XCTAssertTrue(frames.botSettings.snapshot(for: Host.env).phoneHelloReceived, "bots and settings", file: file, line: line)
        XCTAssertNotNil(frames.livePreview.currentSessionGeneration(for: Host.env), "previews", file: file, line: line)
    }

    /// What each socket asked for in its first cards request, which goes out as a topic.
    private func firstPages(_ host: Host) -> [NSDictionary] {
        host.fake.subscribedTopics.filter { $0.topic == "subscribe_cards" }
            .compactMap { $0.paramsJSON.flatMap(LiveGoatCoreClientProjections.parseJSONObject)?["projectPage"] as? NSDictionary }
    }

    /// The old socket closes after the new one's hello was read and before that socket carries the machine.
    func testTheHelloOfTheNewSocketOutlivesTheCloseOfTheOldOne() async throws {
        let host = try await Host.connect(capabilities: Host.newHost), next = beside(host), client = host.client, old = host.socketID
        let carryOn = client.frames.onPhoneHello
        client.frames.onPhoneHello = { environmentID, socketID in
            client.teardownLiveSocketForReconnect(environmentID: environmentID, socketID: old, reason: "test")
            carryOn?(environmentID, socketID)
        }
        let asked = firstPages(host).count
        await takeOver(next)
        await eventually("It asks for its cards") { firstPages(host).count > asked }
        assertItsHelloIsKnown(next)
        let expected = LiveFleetCardPagesStore()
        expected.updateCapabilitiesFromPhoneHello(Host.newHost, environmentID: Host.env)
        XCTAssertEqual(
            firstPages(host).dropFirst(asked).map { $0 },
            [try XCTUnwrap(LiveGoatCoreClientProjections.parseJSONObject(expected.firstPageJSON(for: Host.env))) as NSDictionary],
            "Its first cards request asks for what the host can do"
        )
    }

    /// The old socket is gone from the client at once, and what belonged to it is cleaned up a moment later. The new one can be up by then.
    func testACloseThatIsCleanedUpLateTakesNothingFromTheNewSocket() async throws {
        let host = try await Host.connect(capabilities: Host.newHost), client = host.client
        client.lock.withLock { _ = client.socketIDByEnv.removeValue(forKey: Host.env) }
        let next = await host.connectAgain()
        await next.sayHello(Host.newHost)
        await eventually("Its hello is read") { client.frames.livePreview.currentSessionGeneration(for: Host.env) == 2 }
        let read = Task { try await client.performCanonicalRPC(environmentID: Host.env, method: "secret_list", paramsJSON: "{}") }
        await eventually("It is sent") { client.lock.withLock { !client.pendingRPCs.isEmpty } }
        client.performSocketClosedTeardown(environmentID: Host.env, socketID: host.socketID, wasActive: true, closeCode: 1006, isRevoked: false)
        assertItsHelloIsKnown(next)
        XCTAssertEqual(client.lock.withLock { client.pendingRPCs.count }, 1, "It waits on the new socket")
        await next.emit(["type": "card_changed", "card": Host.card("held")])
        await next.emit(["type": "cards_caught_up", "subId": "c"])
        await eventually("Its cards show") { client.frames.liveThreads().contains { $0.id == Host.scoped("held") } }
        read.cancel()
        _ = try? await read.value
    }

    /// Cards of a list that nobody asked for are dropped. The list of the old socket is not the one to compare with.
    func testTheCardsOfTheNewSocketAreTaken() async throws {
        let host = try await Host.connect(capabilities: Host.newHost), next = beside(host)
        await takeOver(next)
        await next.emit(["type": "cards_changed", "subId": "cards-next", "cards": [Host.card("fresh")]])
        await eventually("The card shows") { host.client.frames.liveThreads().contains { $0.id == Host.scoped("fresh") } }
        XCTAssertFalse(host.frames("unsubscribe").contains { $0["subId"] as? String == "cards-next" })
    }

    /// A cleanup that is running ends before the next socket stores anything, and one that comes later does not run.
    func testOnlyTheSocketThatHasTheStateCleansItUp() async {
        let owners = LiveConnectionOwners(), order = Order()
        owners.claim(environmentID: "a", socketID: "s1")
        let claimed = expectation(description: "The next socket has the state")
        let started = DispatchSemaphore(value: 0), hasState = DispatchSemaphore(value: 0)
        XCTAssertTrue(owners.release(environmentID: "a", socketID: "s1") {
            DispatchQueue.global().async {
                started.signal()
                owners.claim(environmentID: "a", socketID: "s2")
                order.add("claimed")
                hasState.signal()
                claimed.fulfill()
            }
            XCTAssertEqual(started.wait(timeout: .now() + 10), .success)
            XCTAssertEqual(hasState.wait(timeout: .now() + 0.1), .timedOut, "It waits for the cleanup")
            order.add("cleaned")
        })
        await fulfillment(of: [claimed], timeout: 5)
        XCTAssertEqual(order.all, ["cleaned", "claimed"])
        XCTAssertFalse(owners.release(environmentID: "a", socketID: "s1") { XCTFail("s2 has it") })
        XCTAssertTrue(owners.release(environmentID: "b", socketID: "s1") {}, "Another machine has its own")
        XCTAssertTrue(owners.release(environmentID: "a", socketID: nil) {}, "A machine that removed this phone loses all")
    }

    private final class Order: @unchecked Sendable {
        private let lock = NSLock()
        private var stored: [String] = []
        var all: [String] { lock.withLock { stored } }
        func add(_ step: String) { lock.withLock { stored.append(step) } }
    }

    func testWithoutAnotherSocketTheHelloGoesWithItsOwn() async throws {
        let host = try await Host.connect(capabilities: Host.newHost), frames = host.client.frames
        assertItsHelloIsKnown(host)
        await host.goAway()
        XCTAssertNil(socket(host))
        XCTAssertFalse(frames.fleetPages.supportsZeroIdle(for: Host.env))
        XCTAssertFalse(frames.botSettings.snapshot(for: Host.env).phoneHelloReceived)
    }

    /// The dial is given up while its hello is read. Neither socket is left, so nothing that either said counts.
    func testTheHelloOfADialThatWasGivenUpGoesWithIt() async throws {
        let host = try await Host.connect(capabilities: Host.newHost), next = beside(host), client = host.client, frames = client.frames
        let carryOn = frames.onPhoneHello
        frames.onPhoneHello = { environmentID, socketID in
            client.cancelReplacement(environmentID: environmentID)
            carryOn?(environmentID, socketID)
        }
        host.fake.openSocketHandler = { _, _, _ in nil }
        await next.sayHello(Host.newHost)
        await eventually("The old one ends too") { socket(host) == nil }
        XCTAssertTrue(host.fake.closedSockets.contains(next.socketID))
        await eventually("Cards") { !frames.fleetPages.supportsZeroIdle(for: Host.env) }
        await eventually("Bots and settings") { !frames.botSettings.snapshot(for: Host.env).phoneHelloReceived }
        client.handleSceneDidEnterBackground()
    }
}
