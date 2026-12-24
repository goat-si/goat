import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// What Mark all as read sends, and what it leaves unread.
@MainActor
final class LaunchedReadsTests: XCTestCase {
    private typealias Host = LaunchedHost

    private final class Calls: @unchecked Sendable {
        private let lock = NSLock()
        private var stored: [(method: String, params: [String: Any])] = []
        var refusal: String?
        var all: [(method: String, params: [String: Any])] { lock.withLock { stored } }
        func record(_ method: String, _ params: String) -> (ok: Bool, resultJSON: String?, errorCode: String?, error: String?) {
            lock.withLock { stored.append((method, LiveGoatCoreClientProjections.parseJSONObject(params) ?? [:])) }
            return refusal.map { (false, nil, $0, "The group changed.") } ?? (true, "{}", nil, nil)
        }
        func named(_ method: String) -> [[String: Any]] { all.filter { $0.method == method }.map(\.params) }
    }

    private func calls(_ host: Host) -> Calls {
        let calls = Calls()
        host.fake.rpcStructuredResponder = { calls.record($0, $1) }
        return calls
    }

    private func isUnread(_ host: Host, _ id: String) -> Bool {
        (host.client.frames.liveThreads().first { $0.id == Host.scoped(id) }?.unreadCount ?? 0) > 0
    }

    private func viewModel(_ host: Host) async -> (ThreadsViewModel, [ThreadSummary]) {
        let viewModel = ThreadListFixtures.viewModel()
        let threads = host.client.frames.liveThreads()
        viewModel.noteWorkspaceThreads(threads)
        await viewModel.loadLifecycle(threads: threads, client: host.client)
        return (viewModel, threads)
    }

    func testNewsThatArrivesAfterTheTapStaysUnread() async throws {
        let host = try await Host.connect(capabilities: ["launch_pages/1"]), calls = calls(host)
        await host.emit(["type": "card_changed", "card": Host.card("a", unread: true, seq: 7)])
        let read = try XCTUnwrap(host.client.noteReads(threadIDs: [Host.scoped("a")], targets: [:]).first)
        await host.emit(["type": "card_changed", "card": Host.card("a", unread: true, seq: 9)])
        try await read.send(nil)
        XCTAssertEqual(calls.named("mark_read").map { $0["seq"] as? Int }, [7])
        XCTAssertTrue(isUnread(host, "a"))
    }

    func testAThreadWithoutAKnownPlaceIsNotReadBlindly() async throws {
        let host = try await Host.connect(capabilities: ["launch_pages/1"]), calls = calls(host)
        var card = Host.card("a", unread: true)
        card["appliedSeq"] = nil
        await host.emit(["type": "card_changed", "card": card])
        do {
            try await host.client.markThreadRead(threadID: Host.scoped("a"), visitedAt: nil)
            XCTFail("a guessed number would hide news the person never saw")
        } catch {}
        XCTAssertTrue(calls.named("mark_read").isEmpty)
        XCTAssertTrue(isUnread(host, "a"))
    }

    func testMarkAllAsReadReadsAWholeGroupWithOneCall() async throws {
        let host = try await Host.connect(capabilities: Host.newHost), calls = calls(host)
        await host.emit(["type": "cards_changed", "cards": [Host.card("lead"), Host.card("c", unread: true, launcher: "lead")]])
        await host.emit(Host.rollups("lead", total: 900, unread: 42, latestSeq: 77))
        let (viewModel, threads) = await viewModel(host)
        XCTAssertTrue(viewModel.canMarkAllRead(threads: threads))
        await viewModel.markAllRead(threads: threads, client: host.client, refresh: {})
        XCTAssertEqual(calls.named("mark_group_read").map { $0 as NSDictionary }, [["groupKey": "thread:lead", "untilSeq": 77, "epoch": "e1"]])
        XCTAssertTrue(calls.named("mark_read").isEmpty)
        XCTAssertFalse(isUnread(host, "c"))
        XCTAssertNil(viewModel.alert)
    }

    func testAnOlderHostIsReadThreadByThread() async throws {
        let host = try await Host.connect(capabilities: ["launch_pages/1"]), calls = calls(host)
        await host.emit(["type": "cards_changed", "cards": [
            Host.card("lead"), Host.card("c", unread: true, seq: 3, launcher: "lead"), Host.card("d", unread: true, seq: 4, launcher: "lead"),
        ]])
        let (viewModel, threads) = await viewModel(host)
        await viewModel.markAllRead(threads: threads, client: host.client, refresh: {})
        XCTAssertTrue(calls.named("mark_group_read").isEmpty)
        XCTAssertEqual(calls.named("mark_read").compactMap { $0["seq"] as? Int }.sorted(), [3, 4])
    }

    func testARefusedGroupReadIsReportedAndSentAgainOnlyByANewTap() async throws {
        let host = try await Host.connect(capabilities: Host.newHost), calls = calls(host)
        await host.emit(["type": "cards_changed", "cards": [Host.card("lead"), Host.card("c", unread: true, launcher: "lead")]])
        await host.emit(Host.rollups("lead", total: 900, unread: 42))
        let (viewModel, threads) = await viewModel(host)
        calls.refusal = "invalid_request"
        await viewModel.markAllRead(threads: threads, client: host.client, refresh: {})
        XCTAssertEqual(calls.named("mark_group_read").count, 1)
        XCTAssertNotNil(viewModel.alert)
        XCTAssertNotNil(viewModel.priorityHolds[Host.scoped("lead")], "the row stays in Priority")
        XCTAssertTrue(isUnread(host, "c"))
        calls.refusal = nil
        await viewModel.markAllRead(threads: threads, client: host.client, refresh: {})
        XCTAssertEqual(calls.named("mark_group_read").count, 2)
    }
}
