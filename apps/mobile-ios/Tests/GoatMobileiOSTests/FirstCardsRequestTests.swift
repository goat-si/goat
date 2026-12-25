import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// The cards request of a connection waits for the hello of its host (`LiveGoatCoreClient+FirstCards.swift`).
@MainActor
final class FirstCardsRequestTests: XCTestCase {
    private typealias Host = LaunchedHost

    private func cards(_ host: Host) -> [(socketID: String, cursor: String?, page: NSDictionary?)] {
        host.fake.cardsRequests.map {
            let params = $0.paramsJSON.flatMap(LiveGoatCoreClientProjections.parseJSONObject)
            return ($0.socketID, $0.cursor, params?["projectPage"] as? NSDictionary)
        }
    }
    private let zeroIdle: NSDictionary = ["kind": "initial", "zeroIdleChildren": true, "initialBudget": 35]
    private let plain: NSDictionary = ["kind": "initial", "sort": "settled"]

    func testNothingIsAskedForCardsBeforeTheHelloAndOnceAfterIt() async throws {
        let host = try await Host.connect()
        XCTAssertEqual(host.cardsRequests().count, 0)
        XCTAssertTrue(host.fake.subscribedTopics.contains { $0.topic == "subscribe_inbox" }, "everything else does not wait")

        await host.sayHello(Host.newHost)
        XCTAssertEqual(cards(host).map(\.page), [zeroIdle])
        XCTAssertNil(cards(host).first?.cursor)
        await host.sayHello(Host.newHost)
        XCTAssertEqual(host.cardsRequests().count, 1, "the same hello asks nothing new")
    }

    func testAHostWithoutAHelloIsAskedAfterTheWaitAndALateHelloAsksForMore() async throws {
        let host = try await Host.connect()
        XCTAssertTrue(host.client.sendHeldFirstCards(environmentID: Host.env, socketID: host.socketID), "what the end of the wait does")
        XCTAssertEqual(cards(host).map(\.page), [plain])
        XCTAssertFalse(host.client.sendHeldFirstCards(environmentID: Host.env, socketID: host.socketID), "a socket asks once")

        await host.sayHello(Host.newHost)
        XCTAssertEqual(host.frames("subscribe_cards").map { $0["projectPage"] as? NSDictionary }, [zeroIdle])
    }

    func testTheWaitEndsByItselfAndIsAsLongAsTheHostHasForItsHello() async throws {
        XCTAssertEqual(HeldFirstCards.defaultWaitNanoseconds, 10_000_000_000)
        let host = try await Host.connect()
        await host.goAway()
        host.client.heldFirstCards.wait = 1_000_000
        let next = await host.connectAgain()
        for _ in 0..<2_000 where cards(next).isEmpty {
            // discipline-allow: test-fixed-sleep bounded poll of the requests sent
            try await Task.sleep(for: .milliseconds(2))
        }
        XCTAssertEqual(cards(next).map(\.socketID), [next.socketID])
        XCTAssertEqual(cards(next).first?.page, plain)
    }

    func testASocketThatClosedAsksNothing() async throws {
        let host = try await Host.connect()
        await host.goAway()
        XCTAssertFalse(host.client.sendHeldFirstCards(environmentID: Host.env, socketID: host.socketID))
        let next = await host.connectAgain()
        XCTAssertFalse(host.client.sendHeldFirstCards(environmentID: Host.env, socketID: host.socketID), "the old socket holds nothing")
        await next.sayHello(["launch_pages/1"])
        XCTAssertEqual(cards(next).map(\.socketID), [next.socketID])
    }

    func testAnOlderHostStillGetsTheCursorAfterItsHello() async throws {
        let host = try await Host.connect(capabilities: ["launch_pages/1"])
        await host.emit(["type": "cards_changed", "cards": [Host.card("one")]])
        await host.emit(["type": "cards_caught_up", "cursor": ["epoch": "e1", "cardSeq": 42] as [String: Any]])
        await host.goAway()
        let next = await host.connectAgain()
        XCTAssertEqual(cards(next).count, 1)
        await next.sayHello(["launch_pages/1"])
        let request = try XCTUnwrap(cards(next).last)
        XCTAssertTrue(request.cursor?.contains("\"cardSeq\":42") == true)
        XCTAssertNil(request.page, "a request for changes has no page")
    }
}
