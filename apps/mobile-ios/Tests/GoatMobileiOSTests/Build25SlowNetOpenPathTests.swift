import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// The incident on Build 23: a thread opened on LTE stayed blank for 15 s and then showed "RPC 'read_page' timed out". These
/// tests use only what Build 24 has too, so they can be run against its sources.
@MainActor
final class Build25SlowNetOpenPathTests: XCTestCase {
    func testAConnectedTimeoutKeepsTheSavedMessages() async throws {
        let host = try await SlowNetHost()
        host.bridge.savePage("thr-1", SlowNetHost.page(SlowNetHost.messages(1...3)))
        host.bridge.answersPages = false
        let vm = host.screen()
        await vm.load()
        XCTAssertEqual(vm.messages.map(\.body), ["Message 1", "Message 2", "Message 3"], "The saved messages stay when the page does not come")
    }

    func testSavedMessagesShowBeforeTheMachineAnswers() async throws {
        let host = try await SlowNetHost()
        host.bridge.savePage("thr-1", SlowNetHost.page(SlowNetHost.messages(1...3)))
        host.bridge.setLog(SlowNetHost.messages(1...4))
        host.bridge.answersPages = false
        let vm = host.screen()
        let load = Task { await vm.load() }
        await eventually("The saved messages show") { vm.messages.count == 3 }
        await eventually("The page is asked for") { host.bridge.newestPages.count == 1 }
        host.bridge.answerHeldPages()
        await load.value
        XCTAssertEqual(vm.messages.count, 4, "The new page joins the saved one")
    }

    func testThePageIsAskedBeforeTheReplayAndIsSmall() async throws {
        let host = try await SlowNetHost()
        host.bridge.setLog(SlowNetHost.messages(1...10))
        await host.screen().load()
        let order = host.bridge.sent.map(\.kind).filter { $0 == "read_page" || $0 == "subscribe_thread" }
        XCTAssertEqual(order.prefix(2), ["read_page", "subscribe_thread"])
        XCTAssertEqual(host.bridge.newestPages.first?.value("limit") as? Int, 30)
        let subscribe = try XCTUnwrap(host.bridge.subscribed.first)
        XCTAssertEqual(subscribe.value("compactWindow") as? Bool, true)
        XCTAssertEqual(subscribe.value("acceptBatches") as? Bool, true)
        XCTAssertNil(subscribe.value("foldSettledTurns"))
    }

    func testAnEvictedThreadSubscribesAgainWhenItIsOpened() async throws {
        let host = try await SlowNetHost()
        for index in 1...5 { host.client.ensureThreadSubscribed(environmentID: "env-1", rawThreadID: "thr-\(index)") }
        XCTAssertEqual(host.client.lock.withLock { host.client.subscribedThreadsByEnv["env-1"] }, ["thr-2", "thr-3", "thr-4", "thr-5"])
        host.client.ensureThreadSubscribed(environmentID: "env-1", rawThreadID: "thr-1")
        XCTAssertEqual(host.bridge.subscribed.filter { $0.value("threadId") as? String == "thr-1" }.count, 2)
    }

    func testRetryKeepsASlowSocketThatStillDelivers() async throws {
        let host = try await SlowNetHost()
        host.bridge.answersPages = false
        let feed = Task {
            while !Task.isCancelled {
                host.sendCard(["appliedSeq": Int.random(in: 10...1_000)], thread: "thr-other")
                try? await Task.sleep(for: .milliseconds(20))  // discipline-allow: test-fixed-sleep the pace of the frames under test
            }
        }
        let recovered = await host.client.recoverThreadConnection(
            threadID: SlowNetHost.threadID, machineID: "env-1", probeTimeout: .milliseconds(300), dialTimeout: .milliseconds(300)
        )
        feed.cancel()
        XCTAssertTrue(recovered)
        XCTAssertFalse(host.bridge.inner.closedSockets.contains(host.socketID), "Frames still arrive on this socket")
    }

    func testAShorterFirstPageKeepsWhatAnOfflineOpenShows() async throws {
        let host = try await SlowNetHost()
        host.bridge.setLog(SlowNetHost.messages(1...120))
        let vm = host.screen()
        await vm.load()
        await eventually("Older messages fill in") { vm.messages.count == 100 }
        await eventually("The filled page is saved") {
            ThreadHistoryPageMerger.extractPageMeta(from: host.bridge.savedPage("thr-1")).lines.count == 100
        }
    }
}
