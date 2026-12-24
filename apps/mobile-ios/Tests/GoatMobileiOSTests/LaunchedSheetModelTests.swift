import Foundation
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// What the sheets of a coordinator and of a job show while they load.
@MainActor
final class LaunchedSheetModelTests: XCTestCase {
    private typealias Client = ScriptedGroupsClient

    private func sheet(_ client: Client, _ counts: LaunchedGroupCounts) -> GroupSheetModel {
        GroupSheetModel(thread: Client.thread("lead").thread, counts: counts, client: client)
    }

    private func ids(_ model: GroupSheetModel) -> [String] { model.threads.map(\.id) }

    func testTheSheetOpensOnWhatMattersNow() {
        XCTAssertEqual(GroupSheetModel.firstFilter(LaunchedGroupCounts(total: 9, running: 1, unread: 4)), .running)
        XCTAssertEqual(GroupSheetModel.firstFilter(LaunchedGroupCounts(total: 9, needsYou: 1)), .running)
        XCTAssertEqual(GroupSheetModel.firstFilter(LaunchedGroupCounts(total: 9, unread: 4)), .unread)
        XCTAssertEqual(GroupSheetModel.firstFilter(LaunchedGroupCounts(total: 9)), .all)
    }

    func testScrollingToTheEndLoadsTheNextPageOnce() async {
        let client = Client()
        client.queue(LaunchedGroupPage(threads: (0..<25).map { Client.thread("a\($0)", at: Double(100 - $0)) }, nextCursor: "c1", remaining: 5))
        client.queue(LaunchedGroupPage(threads: (0..<5).map { Client.thread("b\($0)", at: Double(50 - $0)) }))
        let model = sheet(client, LaunchedGroupCounts(total: 30))
        await model.loadMore()
        XCTAssertEqual(model.threads.count, 25)
        XCTAssertTrue(model.hasMore)
        await model.loadMoreIfNeeded(after: model.threads[0])
        XCTAssertEqual(client.requests.count, 1, "the first row is far from the end")
        await model.loadMoreIfNeeded(after: model.threads[24])
        XCTAssertEqual(client.requests.map(\.cursor), [nil, "c1"])
        XCTAssertEqual(model.threads.count, 30)
        XCTAssertFalse(model.hasMore)
    }

    func testUnreadGoesOnUntilItHasAsManyAsTheLineSays() async {
        let client = Client()
        client.queue(LaunchedGroupPage(threads: [Client.thread("a")], nextCursor: "c1", remaining: 9))
        client.queue(LaunchedGroupPage(threads: [Client.thread("b", unread: true)], nextCursor: "c2", remaining: 8))
        client.queue(LaunchedGroupPage(threads: [Client.thread("c", unread: true)], nextCursor: "c3", remaining: 7))
        let model = sheet(client, LaunchedGroupCounts(total: 10, unread: 2))
        await model.loadMore()
        XCTAssertEqual(Set(ids(model)), ["b", "c"])
        XCTAssertEqual(client.requests.count, 3)
        XCTAssertTrue(model.hasMore)
    }

    func testRunningThreadsThatAreAllHereAskForNothingMore() async {
        let client = Client(), model = sheet(client, LaunchedGroupCounts(total: 90, running: 1, needsYou: 1))
        let live = [Client.thread("a", .working), Client.thread("b", .approval)]
        model.takeLive(live, coordinator: nil, counts: nil, nested: [:])
        await model.loadMoreIfNeeded(after: live[0])
        XCTAssertFalse(model.isShort)
        XCTAssertEqual(ids(model), ["b", "a"])
        XCTAssertTrue(client.requests.isEmpty)
        model.filter = .all
        await model.loadMoreIfNeeded(after: live[0])
        XCTAssertEqual(client.requests.count, 1)
    }

    func testAFailedPageOffersRetryAndKeepsItsPlace() async {
        let client = Client()
        client.queue(LaunchedGroupPage(threads: [Client.thread("a")], nextCursor: "c1", remaining: 1))
        client.queueFailure()
        client.queue(LaunchedGroupPage(threads: [Client.thread("b", at: -1)]))
        let model = sheet(client, LaunchedGroupCounts(total: 2))
        await model.loadMore()
        await model.loadMore()
        XCTAssertTrue(model.loadFailed)
        XCTAssertEqual(ids(model), ["a"])
        await model.loadMore()
        XCTAssertEqual(client.requests.map(\.cursor), [nil, "c1", "c1"])
        XCTAssertFalse(model.loadFailed)
        XCTAssertEqual(ids(model), ["a", "b"])
    }

    func testThreadsOnASecondMachineFollowThoseOfTheFirst() async {
        let client = Client()
        client.sources = [Client.source("here", total: 1), Client.source("there", total: 1)]
        client.queue(LaunchedGroupPage(threads: [Client.thread("a")]))
        client.queue(LaunchedGroupPage(threads: [Client.thread("b", at: -1)]))
        let model = sheet(client, LaunchedGroupCounts(total: 2))
        await model.loadMore()
        XCTAssertTrue(model.hasMore)
        await model.loadMore()
        XCTAssertEqual(client.requests.map(\.source), client.sources)
        XCTAssertEqual(ids(model), ["a", "b"])
        XCTAssertFalse(model.hasMore)
    }

    func testAThreadChangesInTheOpenSheet() async {
        let client = Client(), model = sheet(client, LaunchedGroupCounts(total: 2, running: 1))
        model.takeLive([Client.thread("a", .working), Client.thread("b")], coordinator: nil, counts: nil, nested: [:])
        XCTAssertEqual(ids(model), ["a"])
        model.takeLive([Client.thread("a", seq: 6)], coordinator: nil, counts: LaunchedGroupCounts(total: 1), nested: [:])
        XCTAssertEqual(ids(model), [])
        model.filter = .all
        XCTAssertEqual(ids(model), ["a"], "a thread that was deleted leaves the sheet")
        XCTAssertEqual(model.counts.total, 1)
    }

    func testAThreadThatWasReadLeavesUnreadUnlessItHasNews() async {
        let client = Client(), model = sheet(client, LaunchedGroupCounts(total: 2, unread: 2))
        model.takeLive([Client.thread("a", unread: true), Client.thread("b", unread: true)], coordinator: nil, counts: nil, nested: [:])
        let seen = model.unreadThreads
        model.takeLive([Client.thread("a", unread: true), Client.thread("b", unread: true, seq: 9)], coordinator: nil, counts: nil, nested: [:])
        model.noteRead(seen)
        XCTAssertEqual(ids(model), ["b"])
    }

    func testClosingTheSheetDropsItsThreads() async {
        let client = Client(), store = LaunchedSheetsStore()
        client.queue(LaunchedGroupPage(threads: [Client.thread("a")], nextCursor: "c1", remaining: 9))
        let model = sheet(client, LaunchedGroupCounts(total: 10))
        store.open = .group(model)
        await model.loadMore()
        XCTAssertEqual(ids(model), ["a"])
        store.open = nil
        XCTAssertEqual(ids(model), [])
        await model.loadMore()
        XCTAssertEqual(client.requests.count, 1)
    }

    // MARK: Job sheet

    private func detail(active: [[String: Any]] = [], done: [String], next: String?) -> String {
        LiveGoatCoreClientProjections.encodeJSON([
            "job": ["jobId": "j", "jobKey": "j", "grouping": "session", "title": "Ship the release", "active": true,
                    "originClient": ["key": "k", "label": "Client A", "kind": "other", "transport": "mcp"], "createdAt": "2026-12-24T07:00:00Z",
                    "updatedAt": "2026-12-24T09:00:00Z", "totalThreads": 30, "runningThreads": 1, "needsYouThreads": 1, "doneThreads": 28,
                    "failedThreads": 0, "unreadThreads": 0, "prCount": 1, "artifactCount": 1] as [String: Any],
            "activeThreads": active, "activeTruncated": false, "completedThreads": done.map { ["id": $0] },
            "completedNextCursor": next ?? NSNull(),
            "pullRequests": [["threadId": "x", "pullRequest": ["number": 12, "url": "https://example.com/pull/12", "state": "open", "title": "Fix"]]],
            "artifacts": [["artifactId": "art", "title": "Notes", "kind": "markdown", "threadId": "x"]],
        ])
    }

    private func jobSheet(_ client: Client) -> JobSheetModel {
        JobSheetModel(item: ExternalJobItem(environmentID: "env", job: FfiExternalJob(
            jobId: "j", title: "Ship", clientLabel: "Client A", clientKind: "other", repo: nil, branch: nil, updatedAt: "2026-12-24T08:00:00Z",
            status: .running, counts: FfiGroupCounts(total: 30, running: 1, needsYou: 0, unread: 0), failed: 0, unavailable: 0
        )), client: client)
    }

    func testAJobShowsWhatNeedsThePersonThenWhatRunsThenWhatIsDone() async {
        let client = Client(), model = jobSheet(client)
        client.queueJob(detail(active: [["id": "run"], ["id": "ask", "openAsks": 1]], done: ["d1", "d2"], next: "p2"))
        client.queueJob(detail(done: ["d3"], next: nil))
        await model.refresh()
        XCTAssertEqual(model.needsYou.map(\.id), ["ask"])
        XCTAssertEqual(model.running.map(\.id), ["run"])
        XCTAssertEqual(model.completed.map(\.id), ["d1", "d2"])
        XCTAssertEqual(model.pullRequests.map(\.number), [12])
        XCTAssertEqual(model.artifacts.map(\.title), ["Notes"])
        XCTAssertEqual(model.job.status, .needsYou)
        await model.loadMoreIfNeeded(after: model.completed[1])
        XCTAssertEqual(model.completed.map(\.id), ["d1", "d2", "d3"])
        XCTAssertEqual(model.needsYou.map(\.id), ["ask"], "a further page leaves the other sections")
        XCTAssertEqual(client.jobRequests.last.flatMap(LiveGoatCoreClientProjections.parseJSONObject) as NSDictionary?, ["jobId": "j", "completedCursor": "p2"])
    }

    func testAJobThatCouldNotLoadOffersRetry() async {
        let client = Client(), model = jobSheet(client)
        client.queueJobFailure()
        client.queueJob(detail(done: ["d1"], next: nil))
        await model.refresh()
        XCTAssertTrue(model.loadFailed)
        XCTAssertEqual(model.job.title, "Ship", "the row's facts stay")
        await model.retry()
        XCTAssertFalse(model.loadFailed)
        XCTAssertEqual(model.completed.map(\.id), ["d1"])
    }

    func testARequestIsShownWithTheThreadThatAsked() {
        func item(_ id: String, _ thread: String, _ machine: String) -> InboxDecisionItem {
            InboxDecisionItem(id: id, threadID: thread, kind: .approval, title: "Run it?", summary: "", requiresBiometricApproval: false, machineID: machine)
        }
        let items = [item("1", "ask", "env"), item("2", "other", "env"), item("3", "ask", "elsewhere")]
        XCTAssertEqual(JobSheetModel.requests(of: Client.thread("ask"), in: items).map(\.id), ["1"])
    }
}
