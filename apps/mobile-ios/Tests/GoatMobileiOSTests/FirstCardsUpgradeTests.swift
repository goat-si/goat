import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// The first request went out without a hello, and the hello came after all and asks for more. Until that second request is really
/// sent, the first one is the only one, and its answers count (`LiveGoatCoreClient+FirstCards.swift`).
@MainActor
final class FirstCardsUpgradeTests: XCTestCase {
    private typealias Host = LaunchedHost

    private struct SendFailed: Error {}

    /// The wait for the hello is over, and the host has begun to answer.
    private func askedWithoutHello() async throws -> Host {
        let host = try await Host.connect()
        host.fake.shellCards = ["first", "saved"].map {
            NativeShellCardRecord(
                environmentID: Host.env, threadID: $0, title: "", projectName: "", previewText: "", status: "running", running: true, needsYou: false,
                archived: false, pinned: false, ownedAgent: false, unreadCount: 0, updatedAtMs: 1
            )
        }
        XCTAssertTrue(host.client.sendHeldFirstCards(environmentID: Host.env, socketID: host.socketID))
        await host.emit(["type": "cards_changed", "subId": "sub-cards", "cards": [Host.card("first", running: true)]])
        return host
    }

    private func shown(_ host: Host) -> [String] { host.client.frames.liveThreads().map(\.id).sorted() }
    private func saved(_ host: Host) -> [String] { host.fake.shellCards.map(\.threadID).sorted() }

    /// Hands frames to the client on a thread of their own, as they arrive in the app, and waits until they are handled.
    private nonisolated static func receive(_ texts: [String], _ fake: FakeNativeClientBridge, socketID: String) {
        let done = DispatchSemaphore(value: 0)
        Thread.detachNewThread {
            for text in texts { fake.emitInboundFrame(environmentID: Host.env, socketID: socketID, rawJSON: text) }
            done.signal()
        }
        XCTAssertEqual(done.wait(timeout: .now() + 20), .success)
    }

    func testASecondRequestThatCouldNotBeSentCostsNoThreads() async throws {
        let host = try await askedWithoutHello()
        host.fake.beforeSend = { type, _ in if type == "subscribe_cards" { throw SendFailed() } }
        await host.sayHello(Host.newHost)
        host.fake.beforeSend = nil
        XCTAssertEqual(host.frames("subscribe_cards").count, 0)

        await host.emit(["type": "cards_changed", "subId": "sub-cards", "cards": [Host.card("second")]])
        await host.emit(["type": "cards_caught_up", "subId": "sub-cards", "cursor": ["epoch": "e", "cardSeq": 1] as [String: Any]])
        XCTAssertEqual(shown(host), ["first", "second"].map(Host.scoped))
        XCTAssertEqual(saved(host), ["first", "saved"], "nobody asked for a list of the active threads alone")
    }

    func testAnAnswerDuringASecondRequestThatFailsDoesNotEndTheFirst() async throws {
        let host = try await askedWithoutHello(), fake = host.fake, socketID = host.socketID
        let during = LiveGoatCoreClientProjections.encodeJSON(["type": "cards_changed", "subId": "sub-cards", "cards": [Host.card("during")]])
        fake.beforeSend = { type, _ in
            guard type == "subscribe_cards" else { return }
            Self.receive([during], fake, socketID: socketID)
            throw SendFailed()
        }
        await host.sayHello(Host.newHost)
        fake.beforeSend = nil
        XCTAssertEqual(host.frames("unsubscribe").count, 0, "the first request is the only one left")
        await host.emit(["type": "cards_changed", "subId": "sub-cards", "cards": [Host.card("after")]])
        XCTAssertEqual(shown(host), ["after", "during", "first"].map(Host.scoped))
    }

    /// The host can answer before the call that sends the request returns.
    func testTheAnswerToTheSecondRequestCountsAlreadyDuringItsSend() async throws {
        let host = try await askedWithoutHello(), fake = host.fake, socketID = host.socketID
        let frames = [
            ["type": "cards_changed", "subId": "sub-cards", "cards": [Host.card("late", running: true)]],
            ["type": "cards_changed", "subId": "SECOND", "cards": [Host.card("running", running: true)]],
            ["type": "cards_caught_up", "subId": "sub-cards"],
        ].map(LiveGoatCoreClientProjections.encodeJSON)
        fake.beforeSend = { type, _ in
            guard type == "subscribe_cards" else { return }
            let subID = LiveGoatCoreClientProjections.parseJSONObject(fake.rawTextBeingSent)?["subId"] as? String ?? ""
            Self.receive(frames.map { $0.replacingOccurrences(of: "SECOND", with: subID) }, fake, socketID: socketID)
        }
        await host.sayHello(Host.newHost)
        fake.beforeSend = nil
        XCTAssertEqual(shown(host), ["first", "late", "running"].map(Host.scoped), "the end of the first answer says nothing about the second")

        await host.emit(["type": "cards_caught_up", "subId": fake.cardsSubID, "cursor": ["epoch": "e", "cardSeq": 1] as [String: Any]])
        XCTAssertEqual(shown(host), [Host.scoped("running")], "the runs that the second answer left out are finished")
        XCTAssertEqual(saved(host), [])
        XCTAssertEqual(host.frames("unsubscribe").compactMap { $0["subId"] as? String }, ["sub-cards"])
    }

    /// The hello comes while the held request is put together, at any point of it.
    func testARequestHasTheFieldsOfTheHelloOrTheCursor() async throws {
        let host = try await Host.connect()
        let client = host.client, socketID = host.socketID, pages = client.frames.fleetPages, end = DispatchSemaphore(value: 0)
        let cursor = #"{"epoch":"e1","cardSeq":42}"#, flips = Flips()
        Thread.detachNewThread {
            while !flips.isOver {
                pages.updateCapabilitiesFromPhoneHello(Host.newHost, environmentID: Host.env, socketID: socketID)
                pages.updateCapabilitiesFromPhoneHello([], environmentID: Host.env, socketID: socketID)
            }
            end.signal()
        }
        for _ in 0..<3_000 {
            client.heldFirstCards.hold(environmentID: Host.env, socketID: socketID, cursor: cursor)
            client.sendHeldFirstCards(environmentID: Host.env, socketID: socketID)
        }
        flips.isOver = true
        Self.wait(for: end)
        let requests = host.fake.cardsRequests
        XCTAssertEqual(requests.count, 3_000)
        XCTAssertEqual(requests.count { $0.cursor == nil && $0.paramsJSON?.contains("zeroIdleChildren") != true }, 0, "every thread again")
    }

    private nonisolated static func wait(for end: DispatchSemaphore) { XCTAssertEqual(end.wait(timeout: .now() + 20), .success) }

    private final class Flips: @unchecked Sendable {
        private let lock = NSLock()
        private var over = false
        var isOver: Bool {
            get { lock.withLock { over } }
            set { lock.withLock { over = newValue } }
        }
    }
}
