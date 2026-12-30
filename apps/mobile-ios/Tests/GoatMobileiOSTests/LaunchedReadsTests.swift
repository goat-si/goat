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
        /// The answers of `mark_read_many` in order. The last one stays.
        var batchAnswers: [(ok: Bool, resultJSON: String?, errorCode: String?, error: String?)] = []
        var all: [(method: String, params: [String: Any])] { lock.withLock { stored } }
        func record(_ method: String, _ params: String) -> (ok: Bool, resultJSON: String?, errorCode: String?, error: String?) {
            let batch = lock.withLock { () -> (ok: Bool, resultJSON: String?, errorCode: String?, error: String?)? in
                stored.append((method, LiveGoatCoreClientProjections.parseJSONObject(params) ?? [:]))
                guard method == "mark_read_many", let answer = batchAnswers.first else { return nil }
                if batchAnswers.count > 1 { batchAnswers.removeFirst() }
                return answer
            }
            if let batch { return batch }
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
        let read = try XCTUnwrap(host.client.noteReads(threadIDs: [Host.scoped("a")], sequences: [:], targets: [:]).first)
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

    // MARK: News that arrived and was not drawn yet

    func testMarkAllAsReadEndsWhereTheCountsOnScreenEnd() async throws {
        let host = try await Host.connect(capabilities: Host.newHost), calls = calls(host)
        await host.emit(["type": "cards_changed", "cards": [
            Host.card("lead"), Host.card("c", unread: true, launcher: "lead"), Host.card("d", unread: true, launcher: "lead"),
        ]])
        await host.emit(Host.rollups("lead", total: 900, unread: 42, latestSeq: 77))
        let (viewModel, drawn) = await viewModel(host)
        await host.emit(["type": "card_changed", "card": Host.card("c", unread: true, seq: 9, launcher: "lead")])
        await host.emit(Host.rollups("lead", total: 900, unread: 43, latestSeq: 900))
        await viewModel.markAllRead(threads: drawn, client: host.client, refresh: {})
        XCTAssertEqual(calls.named("mark_group_read").map { $0["untilSeq"] as? Int }, [77])
        XCTAssertTrue(isUnread(host, "c"), "it has news that was not on screen")
        XCTAssertFalse(isUnread(host, "d"))
    }

    func testASingleThreadIsReadUpToItsCardOnScreen() async throws {
        let host = try await Host.connect(capabilities: ["launch_pages/1"]), calls = calls(host)
        await host.emit(["type": "cards_changed", "cards": [Host.card("a", unread: true, seq: 7), Host.card("b", unread: true, seq: 3)]])
        let (viewModel, drawn) = await viewModel(host)
        await host.emit(["type": "cards_changed", "cards": [Host.card("a", unread: true, seq: 9), Host.card("b", unread: true, seq: 6)]])
        await viewModel.markAllRead(threads: drawn, client: host.client, refresh: {})
        XCTAssertEqual(calls.named("mark_read").compactMap { $0["seq"] as? Int }.sorted(), [3, 7])
        XCTAssertTrue(isUnread(host, "a") && isUnread(host, "b"))
        let row = try XCTUnwrap(drawn.first { $0.id == Host.scoped("a") })
        await viewModel.markRead(row, visitedAt: nil, client: host.client, refresh: {})
        XCTAssertEqual(calls.named("mark_read").last?["seq"] as? Int, 7, "the action of one row ends there too")
    }

    func testTheNewestKnownPlaceStandsInOnlyForACardThatNamedNone() async throws {
        let host = try await Host.connect(capabilities: ["launch_pages/1"]), calls = calls(host)
        await host.emit(["type": "card_changed", "card": Host.card("a", unread: true).filter { $0.key != "appliedSeq" }])
        let (viewModel, drawn) = await viewModel(host)
        await host.emit(["type": "card_changed", "card": Host.card("a", unread: true, seq: 8)])
        await viewModel.markAllRead(threads: drawn, client: host.client, refresh: {})
        XCTAssertEqual(calls.named("mark_read").map { $0["seq"] as? Int }, [8])
    }

    func testTheSheetReadsUpToTheCountsItShows() async throws {
        let host = try await Host.connect(capabilities: Host.newHost), calls = calls(host)
        await host.emit(["type": "cards_changed", "cards": [Host.card("lead"), Host.card("c", unread: true, launcher: "lead")]])
        await host.emit(Host.rollups("lead", total: 900, unread: 42, latestSeq: 77))
        let (viewModel, drawn) = await viewModel(host)
        let lead = try XCTUnwrap(drawn.first { $0.id == Host.scoped("lead") })
        let model = GroupSheetModel(thread: lead, counts: try XCTUnwrap(lead.childCounts.group), client: host.client)
        await viewModel.syncGroupSheet(model, client: host.client)
        await host.emit(Host.rollups("lead", total: 901, unread: 43, latestSeq: 900))
        await viewModel.markGroupRead(model, client: host.client, refresh: {})
        XCTAssertEqual(calls.named("mark_group_read").map { $0["untilSeq"] as? Int }, [77])
        XCTAssertTrue(calls.named("mark_read").isEmpty)
    }

    // MARK: Hosts that can not be asked

    func testAGroupIsNotReadBeforeTheHostSaysHelloAgain() async throws {
        let host = try await Host.connect(capabilities: Host.newHost), calls = calls(host)
        await host.emit(["type": "cards_changed", "cards": [Host.card("lead"), Host.card("c", unread: true, launcher: "lead")]])
        await host.emit(Host.rollups("lead", total: 900, unread: 42))
        let (viewModel, drawn) = await viewModel(host)
        await host.goAway()
        for next in [host, await host.connectAgain()] {
            viewModel.alert = nil
            await viewModel.markAllRead(threads: drawn, client: next.client, refresh: {})
            XCTAssertNotNil(viewModel.alert)
        }
        XCTAssertTrue(calls.named("mark_group_read").isEmpty && calls.named("mark_read").isEmpty)
        XCTAssertFalse(isUnread(host, "c"), "it is on this phone, so its read waits for the computer")
    }

    func testSavedCountsCanNotBeRead() async throws {
        var children = ThreadChildCounts()
        children.group = LaunchedGroupCounts(total: 900, unread: 42)
        let lead = try JSONDecoder().decode(ThreadChildCounts.self, from: JSONEncoder().encode(children))
        let model = GroupSheetModel(thread: ThreadListFixtures.thread("lead").copying(childCounts: lead), counts: try XCTUnwrap(lead.group), client: nil)
        let viewModel = ThreadListFixtures.viewModel()
        await viewModel.markGroupRead(model, client: PreviewGoatCoreClient(), refresh: {})
        XCTAssertNotNil(viewModel.alert)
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

    // MARK: Coordinators inside coordinators

    /// A thread of a thread, on one machine. Each coordinator has its own group.
    private func nested(_ host: Host, leadRuns: Bool = false, unreadLead: Int = 1) async {
        await host.emit(["type": "cards_changed", "cards": [
            Host.card("lead", running: leadRuns), Host.card("mid", unread: true, launcher: "lead"), Host.card("leaf", unread: true, launcher: "mid"),
        ]])
        var frame = Host.rollups("lead", total: 9, unread: unreadLead, latestSeq: 70)
        let mid = Host.rollups("mid", total: 5, unread: 3, latestSeq: 60)
        frame["rows"] = (frame["rows"] as? [Any] ?? []) + (mid["rows"] as? [Any] ?? [])
        await host.emit(frame)
    }

    func testMarkAllAsReadReadsTheGroupOfEveryCoordinatorUnderARow() async throws {
        let host = try await Host.connect(capabilities: Host.newHost), calls = calls(host)
        await nested(host)
        let (viewModel, threads) = await viewModel(host)
        let plan = viewModel.priorityMarkAllPlan(threads: threads)
        XCTAssertEqual(plan.groups.map { $0.children.map(\.id) }, [[Host.scoped("mid")], [Host.scoped("leaf")]], "each group covers its own children")
        await viewModel.markAllRead(threads: threads, client: host.client, refresh: {})
        XCTAssertEqual(calls.named("mark_group_read").map { $0["groupKey"] as? String }, ["thread:lead", "thread:mid"])
        XCTAssertEqual(calls.named("mark_group_read").map { $0["untilSeq"] as? Int }, [70, 60])
        XCTAssertTrue(calls.named("mark_read").isEmpty)
        XCTAssertFalse(isUnread(host, "mid") || isUnread(host, "leaf"))
    }

    func testAThreadUnderACoordinatorWithoutUnreadCountsIsReadByItself() async throws {
        let host = try await Host.connect(capabilities: Host.newHost), calls = calls(host)
        await host.emit(["type": "cards_changed", "cards": [
            Host.card("lead"), Host.card("mid", launcher: "lead"), Host.card("leaf", unread: true, launcher: "mid"),
        ]])
        await host.emit(Host.rollups("lead", total: 9, unread: 2, latestSeq: 70))
        let (viewModel, threads) = await viewModel(host)
        await viewModel.markAllRead(threads: threads, client: host.client, refresh: {})
        XCTAssertEqual(calls.named("mark_group_read").map { $0["groupKey"] as? String }, ["thread:lead"])
        XCTAssertEqual(calls.named("mark_read").map { $0["threadId"] as? String }, ["leaf"], "the group of lead does not cover it")
    }

    func testAFailedReadOfAnInnerGroupBringsItsRowBack() async throws {
        let host = try await Host.connect(capabilities: Host.newHost), calls = calls(host)
        await nested(host)
        let (viewModel, threads) = await viewModel(host)
        calls.refusal = "invalid_request"
        await viewModel.markAllRead(threads: threads, client: host.client, refresh: {})
        XCTAssertNotNil(viewModel.priorityHolds[Host.scoped("lead")])
        XCTAssertNil(viewModel.priorityHolds[Host.scoped("mid")], "it has no row in Priority")
    }

    func testClearReadThreadsReadsWhatARunningCoordinatorStarted() async throws {
        let host = try await Host.connect(capabilities: Host.newHost), calls = calls(host)
        await nested(host, leadRuns: true)
        let (viewModel, threads) = await viewModel(host)
        XCTAssertTrue(viewModel.canClearRead(threads: threads))
        let plan = viewModel.priorityClearPlan(threads: threads)
        XCTAssertEqual(plan.releaseIDs, [], "the running row stays")
        XCTAssertEqual(plan.markReadIDs, [])
        await viewModel.clearReadThreads(threads: threads, client: host.client, refresh: {})
        XCTAssertEqual(calls.named("mark_group_read").map { $0["groupKey"] as? String }, ["thread:lead", "thread:mid"])
    }

    // MARK: - Many threads in one call

    /// A host that takes many reads in one call, with unread threads.
    private func batchingHost(_ ids: [String]) async throws -> (Host, Calls, [String]) {
        let host = try await Host.connect(capabilities: ["launch_pages/1"]), calls = calls(host)
        await host.emit(["type": "host_status", "markReadMany": true])
        for start in stride(from: 0, to: ids.count, by: 200) {
            await host.emit(["type": "cards_changed", "cards": ids[start ..< min(start + 200, ids.count)].map { Host.card($0, unread: true, seq: 7) }])
        }
        return (host, calls, ids.map { Host.scoped($0) })
    }

    private func entries(_ calls: Calls) -> [[[String: Any]]] { calls.named("mark_read_many").compactMap { $0["entries"] as? [[String: Any]] } }

    func testManyThreadsGoInOneCallAndOnlyTheOneThatFailedComesBack() async throws {
        let ids = (1 ... 600).map { "t\($0)" }
        let (host, calls, scoped) = try await batchingHost(ids)
        calls.batchAnswers = [(true, #"{"markReadMany":{"failed":[{"threadId":"t2","code":"not_found","reason":"thread_not_found"}]}}"#, nil, nil)]
        let viewModel = ThreadListFixtures.viewModel()
        let failed = await viewModel.send(viewModel.noteReads(of: scoped, sequences: [:], client: host.client), visitedAt: nil, refresh: {})
        XCTAssertEqual(failed, [Host.scoped("t2")])
        XCTAssertNotNil(viewModel.alert)
        XCTAssertEqual(entries(calls).map(\.count), [500, 100])
        XCTAssertEqual(entries(calls).first?.first?["seq"] as? Int, 7)
        XCTAssertTrue(calls.named("mark_read").isEmpty)
        XCTAssertTrue(isUnread(host, "t2"))
        XCTAssertFalse(isUnread(host, "t1"))
        XCTAssertFalse(isUnread(host, "t600"))
    }

    func testNewsThatArrivesAfterTheTapStaysUnreadInOneCall() async throws {
        let (host, calls, scoped) = try await batchingHost(["a", "b"])
        calls.batchAnswers = [(true, #"{"markReadMany":{"failed":[]}}"#, nil, nil)]
        let reads = host.client.noteReads(threadIDs: scoped, sequences: [:], targets: [:])
        await host.emit(["type": "card_changed", "card": Host.card("b", unread: true, seq: 9)])
        XCTAssertEqual(reads.count, 1)
        try await reads.first?.send(nil)
        XCTAssertEqual(entries(calls).first?.compactMap { $0["seq"] as? Int }, [7, 7])
        XCTAssertFalse(isUnread(host, "a"))
        XCTAssertTrue(isUnread(host, "b"))
    }

    /// The native client passes on the code of a refusal and never its reason.
    func testAnOlderMachineThatRefusesTheCallGetsOneReadPerThreadFromThenOn() async throws {
        let (host, calls, scoped) = try await batchingHost(["a", "b", "c"])
        calls.batchAnswers = [(false, nil, "failed_precondition", "Update GOAT 2 on Studio")]
        for _ in 0 ..< 2 {
            for read in host.client.noteReads(threadIDs: scoped, sequences: [:], targets: [:]) { try await read.send(nil) }
        }
        XCTAssertEqual(entries(calls).count, 1)
        XCTAssertEqual(calls.named("mark_read").count, 6)
        XCTAssertFalse(isUnread(host, "a"))
    }

    func testAnAnswerThatDoesNotSayWhichThreadsWereReadLeavesThemUnread() async throws {
        let (host, _, scoped) = try await batchingHost(["a", "b"])
        do {
            try await host.client.noteReads(threadIDs: scoped, sequences: [:], targets: [:]).first?.send(nil)
            XCTFail("nothing says that these were read")
        } catch {}
        XCTAssertTrue(isUnread(host, "a"))
        XCTAssertTrue(isUnread(host, "b"))
    }

    func testAFullQueueSendsTheCallAgain() async throws {
        let (host, calls, scoped) = try await batchingHost(["a", "b"])
        host.client.markReadBackpressureRetryDelaysNs = [1_000_000]
        calls.batchAnswers = [(false, nil, nil, "outbound queue full"), (true, #"{"markReadMany":{"failed":[]}}"#, nil, nil)]
        try await host.client.noteReads(threadIDs: scoped, sequences: [:], targets: [:]).first?.send(nil)
        XCTAssertEqual(entries(calls).count, 2)
        XCTAssertFalse(isUnread(host, "a"))
    }
}
