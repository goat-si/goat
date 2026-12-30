import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// 2,000 threads on two computers, 500 of them unread. Prints what Mark all as read and the list cost, and holds the counts that must not grow.
@MainActor
final class MarkAllReadPerfTests: XCTestCase {
    private typealias Host = LaunchedHost

    private final class Calls: @unchecked Sendable {
        private let lock = NSLock()
        private var methods: [String] = [], marked = 0
        func answer(_ method: String, _ params: String) -> (ok: Bool, resultJSON: String?, errorCode: String?, error: String?) {
            let entries = (LiveGoatCoreClientProjections.parseJSONObject(params)?["entries"] as? [Any])?.count ?? 1
            lock.withLock { methods.append(method); if method.hasPrefix("mark_read") { marked += entries } }
            return (true, #"{"markReadMany":{"failed":[]}}"#, nil, nil)
        }
        var reads: [String] { lock.withLock { methods.filter { $0.hasPrefix("mark_") } } }
        var threads: Int { lock.withLock { marked } }
    }

    private func milliseconds(_ body: () async throws -> Void) async rethrows -> Double {
        let start = ContinuousClock.now
        try await body()
        return (ContinuousClock.now - start) / .milliseconds(1)
    }

    private func median(_ runs: Int, _ body: () async throws -> Void) async rethrows -> Double {
        var times: [Double] = []
        for _ in 0 ..< runs { times.append(try await milliseconds(body)) }
        return times.sorted()[runs / 2]
    }

    func testTwoThousandThreadsWithFiveHundredUnread() async throws {
        let host = try await Host.connect(capabilities: ["launch_pages/1"]), calls = Calls()
        host.fake.rpcStructuredResponder = { calls.answer($0, $1) }
        await host.emit(["type": "host_status", "markReadMany": true, "remoteMarkRead": true])
        let cards = (0 ..< 2_000).map { Host.card("t\($0)", unread: $0 % 4 == 0, seq: 7, node: $0 % 2 == 0 ? nil : "node-linked") }
            .enumerated().map { index, card in index % 8 == 4 ? card.merging(["machine": ["nodeId": "node-linked", "name": "Linked"]]) { $1 } : card }
        let load = await milliseconds {
            for start in stride(from: 0, to: cards.count, by: 200) { await host.emit(["type": "cards_changed", "cards": Array(cards[start ..< start + 200])]) }
        }
        let viewModel = ThreadListFixtures.viewModel()
        let threads = host.client.frames.liveThreads()
        XCTAssertEqual(threads.count, 2_000)
        XCTAssertEqual(threads.count { $0.unreadCount > 0 }, 500)
        viewModel.noteWorkspaceThreads(threads)
        await viewModel.loadLifecycle(threads: threads, client: host.client)
        var input = ThreadListPartitionInput(threads: threads)
        input.lifecycle = viewModel.lifecycle
        input.now = ThreadListFixtures.now
        let layout = await median(15) { _ = ThreadListPartition.build(input) }
        let lifecycle = await median(15) { _ = try? await host.client.loadThreadListLifecycle(threadIDs: threads.map(\.id)) }
        let oneCard = await median(15) {
            await host.emit(["type": "card_changed", "card": Host.card("t1", unread: false, seq: 8, node: "node-linked")])
            _ = host.client.frames.liveThreads()
        }
        let lists = host.cardsRequests().count
        let tap = await milliseconds { await viewModel.markAllRead(threads: threads, client: host.client, refresh: {}) }
        let left = host.client.frames.liveThreads().count { $0.unreadCount > 0 }
        func ms(_ value: Double) -> String { String(format: "%.2f", value) }
        print("PERF load=\(ms(load)) layout=\(ms(layout)) lifecycle=\(ms(lifecycle)) oneCard=\(ms(oneCard)) tap=\(ms(tap)) commands=\(calls.reads.count) threads=\(calls.threads) stillUnread=\(left) listRequests=\(host.cardsRequests().count - lists)")
        XCTAssertLessThanOrEqual(calls.reads.count, 2, "one command for each computer")
        XCTAssertEqual(host.cardsRequests().count, lists, "a tap asks for no list")
    }
}
