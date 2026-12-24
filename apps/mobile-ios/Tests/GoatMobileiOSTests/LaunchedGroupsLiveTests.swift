import Foundation
import XCTest
@testable import GoatMobileiOSCore

/// Thread groups and external jobs through the live client, with a scripted host.
@MainActor
final class LaunchedGroupsLiveTests: XCTestCase {
    private typealias Host = LaunchedHost

    private func shown(_ host: Host) -> [ThreadSummary] { host.client.frames.liveThreads() }
    private func groupCounts(_ host: Host, _ id: String) -> LaunchedGroupCounts? {
        shown(host).first { $0.id == Host.scoped(id) }?.childCounts.group
    }

    // MARK: First request

    func testBeforeTheHostSaysHelloThePhoneSendsNoOptionalField() async throws {
        let host = try await Host.connect()
        let requests = host.cardsRequests()
        XCTAssertFalse(requests.isEmpty)
        for page in requests { XCTAssertEqual(page as NSDictionary, ["kind": "initial", "sort": "settled"]) }
    }

    func testAnOlderHostIsThenAskedForItsLaunchPages() async throws {
        let host = try await Host.connect(capabilities: ["launch_pages/1"])
        XCTAssertEqual(host.cardsRequests().last as NSDictionary?, ["kind": "initial", "sort": "settled", "launchChildren": true])
        await host.sayHello(["launch_pages/1"])
        XCTAssertEqual(host.frames("subscribe_cards").count, 1, "a second hello asks nothing new")
    }

    func testAHostThatSendsOnlyActiveThreadsIsAlwaysAskedWithoutACursor() async throws {
        let host = try await Host.connect(capabilities: Host.newHost)
        let request = try XCTUnwrap(host.frames("subscribe_cards").last)
        XCTAssertTrue(request["after"] is NSNull)
        XCTAssertEqual(request["projectPage"] as? NSDictionary, ["kind": "initial", "zeroIdleChildren": true, "initialBudget": 35])
    }

    func testAThreadThatFinishedWhileThePhoneWasAwayIsNotShownAsRunning() async throws {
        let host = try await Host.connect()
        await host.emit(["type": "cards_changed", "cards": [Host.card("gone", running: true), Host.card("stays", running: true)]])
        await host.sayHello(Host.newHost)
        let subID = try XCTUnwrap(host.frames("subscribe_cards").last?["subId"] as? String)
        await host.emit(["type": "cards_changed", "subId": subID, "cards": [Host.card("stays", running: true)]])
        await host.emit(["type": "cards_caught_up", "subId": subID])
        XCTAssertEqual(shown(host).map(\.id), [Host.scoped("stays")])
    }

    // MARK: Counts

    func testACoordinatorShowsTheNumbersOfItsHost() async throws {
        let host = try await Host.connect(capabilities: Host.newHost)
        await host.emit(["type": "card_changed", "card": Host.card("lead")])
        await host.emit(Host.rollups("lead", total: 1_475, running: 13, unread: 42))
        XCTAssertEqual(groupCounts(host, "lead"), LaunchedGroupCounts(total: 1_475, running: 13, unread: 42))
        await host.emit(["type": "cards_reset"])
        await host.emit(["type": "card_changed", "card": Host.card("lead")])
        XCTAssertNil(groupCounts(host, "lead"))
    }

    // MARK: Pages

    func testTheNextTwentyFiveThreadsComeAfterTheFirstAndStayOutOfTheList() async throws {
        let host = try await Host.connect(capabilities: Host.newHost)
        await host.emit(["type": "card_changed", "card": Host.card("lead")])
        await host.emit(Host.rollups("lead", total: 60))
        let source = try XCTUnwrap(host.client.launchedGroupSources(threadID: Host.scoped("lead"), machineID: Host.env).first)
        let client = host.client

        let first = Task { try await client.loadLaunchedGroupPage(source, cursor: nil) }
        let request = try await host.sheetRequest()
        XCTAssertEqual(request["projectPage"] as? NSDictionary, [
            "kind": "group", "groupKey": "thread:lead", "filter": "all", "limit": 25, "before": NSNull(),
        ])
        try await host.answer(request, cards: (0..<25).map { Host.card("c\($0)", launcher: "lead") }, before: "cur-25", remaining: 35)
        let page = try await first.value
        XCTAssertEqual(page.threads.count, 25)
        XCTAssertEqual(page.nextCursor, "cur-25")
        XCTAssertEqual(page.remaining, 35)

        let second = Task { try await client.loadLaunchedGroupPage(source, cursor: page.nextCursor) }
        let next = try await host.sheetRequest(after: 1)
        XCTAssertEqual((next["projectPage"] as? [String: Any])?["before"] as? String, "cur-25")
        try await host.answer(next, cards: [Host.card("last", launcher: "lead")], before: nil, remaining: 0)
        let end = try await second.value
        XCTAssertEqual(end.threads.map(\.id), [Host.scoped("last")])
        XCTAssertNil(end.nextCursor)

        XCTAssertEqual(shown(host).map(\.id), [Host.scoped("lead")], "threads of a sheet are not in the list")
        XCTAssertEqual(host.frames("unsubscribe").count, 2)
    }

    func testAnOlderHostPagesThroughTheThreadsItHoldsBack() async throws {
        let host = try await Host.connect(capabilities: ["launch_pages/1"])
        await host.emit(["type": "cards_changed", "cards": [Host.card("lead"), Host.card("c0", launcher: "lead")]])
        let source = try XCTUnwrap(host.client.launchedGroupSources(threadID: Host.scoped("lead"), machineID: Host.env).first)
        let client = host.client
        let load = Task { try await client.loadLaunchedGroupPage(source, cursor: "older") }
        let request = try await host.sheetRequest()
        XCTAssertEqual(request["projectPage"] as? NSDictionary, ["kind": "children", "parentThreadId": "lead", "before": "older"])
        try await host.answer(request, cards: [Host.card("c1", launcher: "lead")], before: "oldest", remaining: 3)
        let page = try await load.value
        XCTAssertEqual(page.nextCursor, "oldest")
    }

    func testASheetThatClosesStopsWaitingForItsPage() async throws {
        let host = try await Host.connect(capabilities: Host.newHost)
        await host.emit(["type": "card_changed", "card": Host.card("lead")])
        await host.emit(Host.rollups("lead", total: 60))
        let source = try XCTUnwrap(host.client.launchedGroupSources(threadID: Host.scoped("lead"), machineID: Host.env).first)
        let client = host.client
        let load = Task { try await client.loadLaunchedGroupPage(source, cursor: nil) }
        let request = try await host.sheetRequest()
        load.cancel()
        do { _ = try await load.value; XCTFail("the page was not awaited any more") } catch { XCTAssertTrue(error is CancellationError) }
        try await host.answer(request, cards: [Host.card("late", launcher: "lead")], before: nil, remaining: 0)
        XCTAssertEqual(shown(host).map(\.id), [Host.scoped("lead")])
    }

    // MARK: Jobs

    private func job(_ id: String, needsYou: Int = 0) -> [String: Any] {
        ["jobId": id, "jobKey": id, "grouping": "session", "title": "Job \(id)", "active": true, "createdAt": "2026-12-24T07:00:00Z",
         "originClient": ["key": "k", "label": "Client A", "kind": "other", "transport": "mcp"], "updatedAt": "2026-12-24T08:00:00Z",
         "totalThreads": 4, "runningThreads": 1, "needsYouThreads": needsYou, "doneThreads": 2, "failedThreads": 0, "unreadThreads": 0,
         "prCount": 0, "artifactCount": 0]
    }

    func testJobsShowOnlyFromAHostThatHasThem() async throws {
        let host = try await Host.connect(capabilities: Host.newHost)
        await host.emit(["type": "host_status"])
        XCTAssertTrue(host.frames("subscribe_external_jobs").isEmpty, "an older host is not asked")
        let jobs: [String: Any] = ["type": "external_jobs", "subId": "j", "active": [job("a"), job("b", needsYou: 1)], "activeTotal": 2,
                                   "pastTotal": 0, "changedJobIds": []]
        await host.emit(jobs)
        XCTAssertTrue(host.client.activeExternalJobs().isEmpty)

        await host.emit(["type": "host_status", "externalJobs": true])
        await host.emit(["type": "host_status", "externalJobs": true])
        XCTAssertEqual(host.frames("subscribe_external_jobs").count, 1)
        await host.emit(jobs)
        XCTAssertEqual(host.client.activeExternalJobs().map(\.job.jobId), ["b", "a"], "a job that needs the person is first")
        XCTAssertEqual(host.client.activeExternalJobs().first?.job.clientLabel, "Client A")
    }
}
