import Foundation
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The jobs that ended, and reading a whole job.
@MainActor
final class PastJobsTests: XCTestCase {
    private typealias Client = ScriptedGroupsClient
    private typealias Host = LaunchedHost

    private func list(_ ids: [String], next: String? = nil, unread: Int = 0) -> String {
        LiveGoatCoreClientProjections.encodeJSON([
            "jobs": ids.map { Host.job($0, running: 0, unread: unread) }, "total": ids.count, "nextCursor": next ?? NSNull(),
        ])
    }

    private func item(_ id: String, _ environmentID: String = "env", unread: UInt64 = 0) -> ExternalJobItem {
        ExternalJobItem(environmentID: environmentID, job: FfiExternalJob(
            jobId: id, title: "Job \(id)", clientLabel: "Client A", clientKind: "other", repo: nil, branch: nil, updatedAt: "2026-12-24T08:00:00Z",
            status: .done, counts: FfiGroupCounts(total: 4, running: 0, needsYou: 0, unread: unread), failed: 0, unavailable: 0
        ))
    }

    private func ids(_ model: PastJobsModel) -> [String] { model.jobs.map(\.job.jobId) }

    func testPastJobsLoadPageByPageUntilTheEnd() async {
        let client = Client(), model = PastJobsModel(hosts: [PastJobsCount(environmentID: "env", count: 3)], client: client)
        client.queueList(list(["1", "2"], next: "c1"))
        client.queueList(list(["2", "3"]))
        await model.loadMore()
        XCTAssertEqual(ids(model), ["1", "2"])
        XCTAssertTrue(model.hasMore)
        guard let last = model.jobs.last else { return }
        await model.loadMoreIfNeeded(after: last)
        XCTAssertEqual(client.listRequests.map(\.cursor), [nil, "c1"])
        XCTAssertEqual(ids(model), ["1", "2", "3"], "a job that moved between two pages is there once")
        XCTAssertFalse(model.hasMore)
        await model.loadMore()
        XCTAssertEqual(client.listRequests.count, 2)
    }

    func testAFailedPageWaitsForRetryAndHoldsUpNoOtherHost() async {
        let client = Client()
        let model = PastJobsModel(hosts: ["one", "two"].map { PastJobsCount(environmentID: $0, count: 1) }, client: client)
        client.queueListFailure()
        client.queueList(list(["2"]))
        await model.loadMore()
        XCTAssertEqual(client.listRequests.map(\.environmentID), ["one", "two"])
        XCTAssertEqual(ids(model), ["2"])
        XCTAssertTrue(model.loadFailed && model.hasMore && !model.isLoading)
        client.queueList(list(["1"]))
        await model.loadMore()
        XCTAssertEqual(client.listRequests.last?.environmentID, "one")
        XCTAssertEqual(ids(model), ["1", "2"], "host after host")
        XCTAssertFalse(model.loadFailed || model.hasMore)
    }

    func testAnAnswerThatCannotBeReadIsAFailure() async {
        let client = Client(), model = PastJobsModel(hosts: [PastJobsCount(environmentID: "env", count: 1)], client: client)
        client.queueList("{}")
        await model.loadMore()
        XCTAssertTrue(model.loadFailed)
    }

    func testAPastJobOpensOverItsListAndTheListShowsWhatWasReadThere() async throws {
        let client = Client(), store = LaunchedSheetsStore()
        store.openPastJobs([PastJobsCount(environmentID: "env", count: 2)], client: client)
        guard case .pastJobs(let past)? = store.open else { return XCTFail("no list of past jobs") }
        client.queueList(list(["a", "b"], unread: 1))
        await past.loadMore()
        store.openPastJob(try XCTUnwrap(past.jobs.first), client: client)
        let job = try XCTUnwrap(store.pastJob)
        client.queueJob(detail(unread: ["d1"]))
        client.queueJob(detail(unread: []))
        await job.refresh()
        try await job.markAllRead()
        store.pastJob = nil
        guard case .pastJobs(let same)? = store.open else { return XCTFail("the list was closed") }
        XCTAssertTrue(same === past)
        XCTAssertEqual(past.jobs.map(\.job.counts.unread), [0, 1])
        client.jobs = [item("a")]
        store.refreshJobs(from: client)
        XCTAssertEqual(ids(past), ["b"], "a job that runs again is in the thread list")
        store.open = nil
        XCTAssertTrue(past.jobs.isEmpty)
        XCTAssertNil(store.pastJob)
    }

    func testTheLineCountsTheEndedJobsInView() {
        let client = Client(), viewModel = ThreadListFixtures.viewModel()
        client.past = [PastJobsCount(environmentID: "env", count: 4), PastJobsCount(environmentID: "env-2", count: 3)]
        viewModel.launchedSheets.refreshJobs(from: client)
        XCTAssertEqual(viewModel.shownPastJobs, client.past)
        XCTAssertEqual(LaunchedText.pastJobs(4, Locale(identifier: "en")), "4 past jobs")
        XCTAssertEqual(LaunchedText.pastJobs(1, Locale(identifier: "en")), "1 past job")
        XCTAssertEqual(LaunchedText.pastJobs(1_400, Locale(identifier: "ko")), "지난 작업 1,400개")
        viewModel.selectMachine("env")
        XCTAssertEqual(viewModel.shownPastJobs, [client.past[0]])
        viewModel.selectMachine(nil)
        viewModel.selectProject("goat")
        XCTAssertTrue(viewModel.shownPastJobs.isEmpty, "jobs have no project")
        viewModel.selectProject(nil)
        viewModel.openSearch(entryOffset: nil)
        viewModel.searchQuery = "a"
        XCTAssertTrue(viewModel.shownPastJobs.isEmpty)
    }

    // MARK: Reading a job

    private func detail(unread: [String]) -> String {
        LiveGoatCoreClientProjections.encodeJSON([
            "job": Host.job("a", running: 0, unread: unread.count), "activeThreads": [], "completedThreads": ["d1", "d2"].map { ["id": $0, "unread": unread.contains($0)] as [String: Any] },
            "completedNextCursor": NSNull(), "pullRequests": [], "artifacts": [],
        ])
    }

    func testReadingAJobTakesOneRequest() async throws {
        let client = Client(), model = JobSheetModel(item: item("a", unread: 1), client: client)
        client.queueJob(detail(unread: ["d1"]))
        await model.refresh()
        XCTAssertTrue(model.canMarkAllRead)
        XCTAssertEqual(model.completed.map(\.isUnread), [true, false])
        client.queueJobFailure()
        try await model.markAllRead()
        XCTAssertEqual(client.jobReads, ["a"])
        XCTAssertEqual(model.completed.map(\.isUnread), [false, false], "also when the sheet could not load again")
        XCTAssertFalse(model.canMarkAllRead)
        // The host has read them, and then a thread has news. Neither changes `updatedAt`.
        client.queueJob(detail(unread: []))
        await model.refresh()
        XCTAssertFalse(model.canMarkAllRead)
        client.queueJob(detail(unread: ["d2"]))
        await model.refresh()
        XCTAssertTrue(model.canMarkAllRead, "news after the tap")
    }

    func testAJobThatCouldNotBeReadStaysUnread() async {
        let client = Client(), model = JobSheetModel(item: item("a", unread: 1), client: client)
        client.queueJob(detail(unread: ["d1"]))
        await model.refresh()
        client.readFailure = GoatCoreError.rpcFailure(message: "no answer")
        do { try await model.markAllRead(); XCTFail("the failure was lost") } catch {}
        XCTAssertTrue(model.canMarkAllRead)
        XCTAssertEqual(model.completed.map(\.isUnread), [true, false])
    }

    func testTheHostIsAskedForPastJobsAndToReadAJob() async throws {
        let host = try await Host.connect(capabilities: Host.newHost)
        await host.emit(["type": "cards_changed", "cards": [Host.card("d1", unread: true)]])
        let answer = LiveGoatCoreClientProjections.encodeJSON(["externalJobList": ["jobs": [Host.job("a", running: 0)], "total": 1]])
        host.fake.rpcStructuredResponder = { method, _ in (true, method == "external_job_list" ? answer : "{}", nil, nil) }
        let model = PastJobsModel(hosts: [PastJobsCount(environmentID: Host.env, count: 1)], client: host.client)
        await model.loadMore()
        XCTAssertEqual(ids(model), ["a"])
        let seen = host.client.launchedThreads(cards: [LiveGoatCoreClientProjections.encodeJSON(Host.card("d1", unread: true))], environmentID: Host.env)
        let failed = try await host.client.markExternalJobRead(environmentID: Host.env, jobID: "a", seen: seen.compactMap(\.read))
        XCTAssertEqual(failed, [])
        let calls = host.fake.recordedRPCs.filter { $0.method.hasPrefix("external_job") }
        XCTAssertEqual(calls.map(\.method), ["external_job_list", "external_job_mark_read"])
        let params = calls.map { LiveGoatCoreClientProjections.parseJSONObject($0.paramsJSON) as NSDictionary? }
        XCTAssertEqual(params, [["state": "past", "limit": 25] as NSDictionary, ["jobId": "a"] as NSDictionary])
        XCTAssertEqual(host.client.frames.liveThreads().map(\.unreadCount), [0])
    }
}
