import Foundation
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The sheet of one job: its reads, its cards and the first frame of a connection.
@MainActor
final class JobSheetTests: XCTestCase {
    private typealias Host = LaunchedHost
    private typealias Client = ScriptedGroupsClient

    private func thread(_ id: String, unread: Bool = false, asks: Bool = false, seq: Int = 5) -> [String: Any] {
        ["id": id, "unread": unread, "openAsks": asks ? 1 : 0, "appliedSeq": seq]
    }

    private func detail(_ done: [[String: Any]], active: [[String: Any]] = [], unread: Int = 0, truncated: Bool = false, next: String? = nil) -> String {
        LiveGoatCoreClientProjections.encodeJSON([
            "job": Host.job("a", running: 0, unread: unread), "activeThreads": active, "activeTruncated": truncated, "completedThreads": done,
            "completedNextCursor": next ?? NSNull(), "pullRequests": [], "artifacts": [],
        ])
    }

    private func item(unread: UInt64 = 0, updatedAt: String = "2026-12-24T08:00:00Z") -> ExternalJobItem {
        ExternalJobItem(environmentID: "env", job: FfiExternalJob(
            jobId: "a", title: "Job a", clientLabel: "Client A", clientKind: "other", repo: nil, branch: nil, updatedAt: updatedAt,
            status: .done, counts: FfiGroupCounts(total: 4, running: 0, needsYou: 0, unread: unread), failed: 0, unavailable: 0
        ))
    }

    // MARK: Reading

    /// `updatedAt` stays the same all the time, as the contract says.
    func testNewsAfterAReadShowBecauseTheCountsChanged() async throws {
        let client = Client(), model = JobSheetModel(item: item(unread: 1), client: client)
        client.queueJob(detail([thread("d1", unread: true), thread("d2")], unread: 1))
        await model.refresh()
        client.queueJob(detail([thread("d1", unread: true), thread("d2")], unread: 1))
        try await model.markAllRead()
        XCTAssertEqual(model.counts.unread, 0, "the host still sends the count from before the read")
        client.queueJob(detail([thread("d1"), thread("d2")]))
        await model.refresh()
        client.queueJob(detail([thread("d1"), thread("d2", unread: true, seq: 9)], unread: 1))
        await model.refresh()
        XCTAssertEqual(model.counts.unread, 1)
        XCTAssertTrue(model.canMarkAllRead)
        XCTAssertEqual(model.completed.map(\.isUnread), [false, true])
    }

    func testARowFromBeforeTheReadDoesNotBringTheCountBack() async throws {
        let client = Client(), row = item(unread: 1), model = JobSheetModel(item: row, client: client)
        client.queueJob(detail([thread("d1", unread: true)], unread: 1))
        await model.refresh()
        client.queueJob(detail([thread("d1")]))
        try await model.markAllRead()
        model.take(row)
        XCTAssertEqual(model.counts.unread, 0)
        model.take(item(unread: 2))
        XCTAssertEqual(model.counts.unread, 2, "a new row of the list has news")
    }

    func testAThreadTheHostCouldNotReachStaysUnreadAndIsReported() async {
        let client = Client(), model = JobSheetModel(item: item(unread: 2), client: client)
        let cards = [thread("d1", unread: true), thread("d2", unread: true)]
        client.queueJob(detail(cards, unread: 2))
        client.queueJob(detail(cards, unread: 1))
        await model.refresh()
        client.readFailures = [JobReadFailure(threadID: "d2", message: "macmini is offline.")]
        do {
            try await model.markAllRead()
            XCTFail("the failure was not reported")
        } catch { XCTAssertTrue(GoatCoreError.userFacingMessage(for: error, fallback: "").contains("macmini is offline.")) }
        XCTAssertEqual(model.completed.map(\.isUnread), [false, true])
        XCTAssertGreaterThan(model.counts.unread, 0)
    }

    func testTheFailuresOfAJobReadComeFromTheAnswerOfTheHost() async throws {
        let host = try await Host.connect(capabilities: Host.newHost)
        await host.emit(["type": "cards_changed", "cards": [Host.card("here", unread: true), Host.card("there", unread: true, node: "node-b")]])
        host.fake.rpcStructuredResponder = { _, _ in
            (true, #"{"externalJobAction":{"jobId":"a","affected":1,"failed":[{"threadId":"there","machine":{"nodeId":"node-b","name":"macmini"},"message":"macmini is offline."}]}}"#, nil, nil)
        }
        let seen = host.client.readTargets(threadIDs: host.client.frames.liveThreads().map(\.id))
        let failed = try await host.client.markExternalJobRead(environmentID: Host.env, jobID: "a", seen: Array(seen.values))
        XCTAssertEqual(failed, [JobReadFailure(threadID: HostScopedThreadID.format(environmentID: "node-b", threadID: "there"), message: "macmini is offline.")])
        let unread = host.client.frames.liveThreads().filter { $0.unreadCount > 0 }.map { HostScopedThreadID.rawThreadID(from: $0.id) }
        XCTAssertEqual(unread, ["there"])
    }

    // MARK: Changes

    func testTheFirstFrameOfAConnectionRefreshesEveryOpenJob() async throws {
        let host = try await Host.connect(capabilities: Host.newHost), client = Client(), store = LaunchedSheetsStore()
        let watch = NotificationCenter.default.addObserver(forName: .goatLiveExternalJobsDidChange, object: nil, queue: nil) { note in
            nonisolated(unsafe) let note = note
            MainActor.assumeIsolated { store.jobsChanged(note) }
        }
        defer { NotificationCenter.default.removeObserver(watch) }
        func answered(_ count: Int) async throws {
            for _ in 0..<500 where client.jobRequests.count < count { try await Task.sleep(for: .milliseconds(2)) } // discipline-allow: test-fixed-sleep bounded poll
            XCTAssertEqual(client.jobRequests.count, count)
        }
        // A job that ended. It is in no list of active jobs.
        let past = ExternalJobItem(environmentID: Host.env, job: item().job)
        store.openPastJobs([PastJobsCount(environmentID: Host.env, count: 1)], client: client)
        store.openPastJob(past, client: client)
        for _ in 0..<3 { client.queueJob(detail([thread("d1")])) }

        await host.emit(["type": "host_status", "externalJobs": true])
        await host.emit(Host.jobsFrame([]))
        try await answered(1)
        await host.emit(Host.jobsFrame([]))
        await host.emit(Host.jobsFrame([], changed: ["other"]))
        try await answered(1)
        await host.goAway()
        let next = await host.connectAgain()
        await next.sayHello(Host.newHost)
        await next.emit(["type": "host_status", "externalJobs": true])
        await next.emit(Host.jobsFrame([]))
        try await answered(2)
    }

    // MARK: Cards

    func testEveryCardIsReadOnceAndAwayFromTheMainActor() async {
        let client = Client(), model = JobSheetModel(item: item(), client: client)
        client.queueJob(detail([thread("d1"), thread("d2")], next: "p2"))
        client.queueJob(detail([thread("d3")]))
        client.queueJob(detail([thread("d1", seq: 6), thread("d2"), thread("d3")]))
        await model.refresh()
        await model.loadMore()
        XCTAssertEqual(client.parsed.sorted(), ["d1", "d2", "d3"])
        await model.refresh()
        XCTAssertEqual(client.parsed.sorted(), ["d1", "d1", "d2", "d3"], "only the card that changed")
        XCTAssertFalse(client.parsedOnMain)
        XCTAssertEqual(model.completed.map(\.sequence), [6, 5, 5])
    }

    func testCardsThatAreReadSlowlyDoNotReplaceNewerOnes() async {
        let client = Client(), model = JobSheetModel(item: item(), client: client), gate = DispatchSemaphore(value: 0)
        client.onParse = { if $0 == "old" { _ = gate.wait(timeout: .now() + 10) } }
        client.queueJob(detail([thread("old")]))
        client.queueJob(detail([thread("new")]))
        let older = Task { await model.refresh() }
        for _ in 0..<5_000 where !client.parsed.contains("old") { await Task.yield(); try? await Task.sleep(for: .milliseconds(1)) } // discipline-allow: test-fixed-sleep bounded poll
        await model.refresh()
        XCTAssertEqual(model.completed.first?.id, "new")
        let shown = model.completed.map(\.id)
        gate.signal()
        await older.value
        XCTAssertEqual(model.completed.map(\.id), shown)
    }

    // MARK: Sections

    func testTheNoteAboutMoreThreadsShowsWithoutARunningOne() async {
        let client = Client(), model = JobSheetModel(item: item(), client: client)
        client.queueJob(detail([thread("d1")], active: [thread("ask", asks: true)], truncated: true))
        await model.refresh()
        XCTAssertEqual(model.sections, [.needsYou, .moreActive, .completed])
    }
}
