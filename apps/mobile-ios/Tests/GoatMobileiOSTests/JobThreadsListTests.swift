import Foundation
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Threads of external jobs in the thread list. They stand behind their job, by the rules of the core.
@MainActor
final class JobThreadsListTests: XCTestCase {
    private typealias F = ThreadListFixtures
    private typealias Host = LaunchedHost

    /// The rules for a host that runs the job "active" and has ended ones.
    private func places(revision: UInt64 = 1) -> ExternalJobPlaces {
        let held = ExternalJobsHandle()
        held.setSupported(supported: true)
        XCTAssertNotNil(held.applyFrameJson(frameJson: LiveGoatCoreClientProjections.encodeJSON(Host.jobsFrame([Host.job("active")], past: 4))))
        return ExternalJobPlaces(revision: revision, jobs: ["hub": held])
    }

    private func thread(_ id: String, job: String? = nil, by launcher: String? = nil, _ status: ThreadListStatus = .ready, unread: Int = 0,
                        pinned: Bool = false, title: String? = nil) -> ThreadSummary {
        ThreadSummary(
            id: id, title: title ?? "Thread \(id)", projectName: "goat", machineName: "Studio", previewText: "", runState: status.runState,
            unreadCount: unread, isPinned: pinned, machineID: "mac-studio", status: status,
            launchOrigin: launcher.map { ThreadLaunchOrigin(kind: "launch", threadID: $0, via: "thread_launch") },
            externalJob: job.map { ExternalJobRef(environmentID: "hub", jobID: $0) }
        )
    }

    private func layout(_ threads: [ThreadSummary], kept: String? = nil, selected: String? = nil, places: ExternalJobPlaces? = nil,
                        search: String = "") -> ThreadListLayout {
        var input = ThreadListPartitionInput(threads: threads)
        input.jobRows = JobThreadRows(places: places ?? self.places(), keptThreadID: kept)
        input.selectedThreadID = selected
        input.searchQuery = search
        return ThreadListPartition.build(input)
    }

    private func rows(_ layout: ThreadListLayout) -> [String] { layout.rows.map(\.id).sorted() }

    func testAThreadOfAJobHasNoRowOfItsOwn() {
        let threads = [
            thread("plain"), thread("runs", job: "active", .working), thread("done", job: "active", unread: 1), thread("old", job: "ended"),
            thread("woke", job: "ended", .working), thread("asks", job: "ended", .approval), thread("pinned", job: "active", pinned: true),
        ]
        let shown = layout(threads)
        XCTAssertEqual(rows(shown), ["asks", "pinned", "plain", "woke"], "what works without a known job stays visible")
        XCTAssertFalse(shown.priorityThreadIDs.contains("runs"))
        XCTAssertEqual(rows(layout(threads, places: ExternalJobPlaces())).count, 7, "nothing is hidden before a host has named its jobs")
        XCTAssertEqual(rows(layout([thread("old", job: "ended")], search: "old")), ["old"], "search finds them")
    }

    func testAThreadInAGroupStaysThereAndNothingIsLostWithAHiddenThread() {
        let shown = layout([
            thread("lead"), thread("helper", job: "active", by: "lead"), thread("job-lead", job: "active"),
            thread("own-work", by: "job-lead"), thread("job-work", job: "active", by: "job-lead"), thread("deep", by: "job-work"),
        ], selected: "own-work")
        XCTAssertEqual(rows(shown), ["deep", "lead", "own-work"])
        let lines = shown.items.compactMap { if case .launchGroup(let group) = $0 { "\(group.parentID) \(group.counts.total)" } else { nil } }
        XCTAssertEqual(lines, ["lead 1"])
    }

    func testTheThreadOnScreenKeepsItsRow() {
        let threads = [thread("open", job: "active", .working), thread("plain")]
        XCTAssertEqual(rows(layout(threads, kept: "open", selected: "open")), ["open", "plain"])
    }

    func testOpeningAThreadFromItsJobGivesItNoRow() async {
        func list(_ viewModel: ThreadsViewModel, _ selected: String?) -> [String] {
            rows(viewModel.resolveRenderSnapshot(
                active: true, workspaceThreads: [thread("open", job: "active", .working), thread("plain", .working)], machines: [], bots: [],
                selectedThreadID: selected
            ).layout)
        }
        let client = ScriptedGroupsClient(), viewModel = F.viewModel()
        await viewModel.loadPage { _ in ThreadPageResult(items: [], nextCursor: nil, hasMore: false, totalCount: 0) }
        viewModel.launchedSheets.refreshJobs(from: client)
        XCTAssertEqual(list(viewModel, "open"), ["open", "plain"])
        client.places = places()
        viewModel.launchedSheets.refreshJobs(from: client)
        XCTAssertEqual(list(viewModel, "open"), ["open", "plain"], "it had a row")
        XCTAssertEqual(list(viewModel, nil), ["plain"], "after Back")
        XCTAssertEqual(list(viewModel, "open"), ["plain"], "opened from the job sheet")
    }

    func testAThreadKeepsItsRowWhereItsJobHasNone() async {
        let client = ScriptedGroupsClient(), viewModel = F.viewModel()
        await viewModel.loadPage { _ in ThreadPageResult(items: [], nextCursor: nil, hasMore: false, totalCount: 0) }
        client.places = places()
        viewModel.launchedSheets.refreshJobs(from: client)
        let threads = [thread("runs", job: "active", .working), thread("plain", .working)]
        func list() -> [String] { rows(viewModel.layout(threads: threads, selectedThreadID: nil)) }
        XCTAssertEqual(list(), ["plain"])
        viewModel.selectMachine("mac-studio")
        XCTAssertEqual(list(), ["plain", "runs"], "the job is on the machine that sent the card")
        viewModel.selectMachine(nil)
        viewModel.selectProject("goat")
        XCTAssertEqual(list(), ["plain", "runs"], "jobs have no project")
    }

    func testTheLargeListLeavesThemOutToo() async {
        let many = (0..<300).map { thread("t\($0)", job: "active", $0 == 0 ? .ready : .working) } + [thread("plain", .working)]
        let client = ScriptedGroupsClient(), viewModel = F.viewModel()
        await viewModel.loadPage { _ in ThreadPageResult(items: [], nextCursor: nil, hasMore: false, totalCount: 0) }
        client.places = places()
        viewModel.launchedSheets.refreshJobs(from: client)
        func snapshot() -> ThreadsViewModel.ActiveRenderSnapshot {
            viewModel.resolveRenderSnapshot(active: true, workspaceThreads: many, machines: [], bots: [], selectedThreadID: nil)
        }
        _ = snapshot()
        await viewModel.waitForBackgroundProjectionIdle()
        XCTAssertEqual(rows(snapshot().layout), ["plain"])
    }

    // MARK: Cards

    func testTheCardNamesTheJobOfTheHostThatSentIt() async throws {
        let host = try await Host.connect(capabilities: Host.newHost)
        var here = Host.card("here"), there = Host.card("there")
        here["externalJobId"] = "active"
        there["externalJobId"] = "active"
        there["machine"] = ["nodeId": "node-other", "name": "Other"]
        await host.emit(["type": "cards_changed", "cards": [here, there, Host.card("plain")]])
        let threads = Dictionary(uniqueKeysWithValues: host.client.frames.liveThreads().map { (HostScopedThreadID.rawThreadID(from: $0.id), $0) })
        let job = ExternalJobRef(environmentID: Host.env, jobID: "active")
        XCTAssertEqual(threads["here"]?.externalJob, job)
        XCTAssertEqual(threads["there"]?.externalJob, job)
        XCTAssertNotEqual(threads["there"]?.machineID, Host.env)
        XCTAssertNil(threads["plain"]?.externalJob)

        await host.emit(["type": "host_status", "externalJobs": true])
        await host.emit(Host.jobsFrame([Host.job("active")], past: 4))
        let places = host.client.externalJobPlaces()
        XCTAssertEqual(rows(layout(Array(threads.values), places: places)).count, 1)
        XCTAssertEqual(host.client.pastExternalJobs(), [PastJobsCount(environmentID: Host.env, count: 4)])
        await host.emit(Host.jobsFrame([], past: 5))
        XCTAssertNotEqual(host.client.externalJobPlaces(), places, "the list is built again")
        let connected = host.client.externalJobPlaces()
        XCTAssertEqual(rows(layout(Array(threads.values), places: connected)).count, 1, "its job has ended")
        host.client.frames.groupsAndJobs.disconnect(environmentID: Host.env, catalog: host.client.frames.catalog)
        XCTAssertNotEqual(host.client.externalJobPlaces(), connected)
        XCTAssertEqual(rows(layout(Array(threads.values), places: host.client.externalJobPlaces())).count, 3, "not certain while offline")
        await host.emit(["type": "host_status"])
        XCTAssertEqual(rows(layout(Array(threads.values), places: host.client.externalJobPlaces())).count, 3)
        XCTAssertTrue(host.client.pastExternalJobs().isEmpty)
    }

    func testTheSavedFirstScreenAndCopiesKeepTheJob() throws {
        let job = thread("t", job: "active")
        XCTAssertEqual(job.copying(unreadCount: 3).externalJob, job.externalJob)
        let machine = MachineSummary(id: "mac-studio", name: "Studio", transportLabel: "Pen", status: .online, activeThreadCount: 1)
        let saved = NativeHotShellSnapshot.build(from: WorkspaceSnapshot(
            accountInitials: "J", activeMachine: machine, machines: [machine], bots: [], threads: [job, thread("plain")], inboxItems: [], librarySections: []
        ))
        let read = try JSONDecoder().decode(NativeHotShellSnapshot.self, from: JSONEncoder().encode(saved))
        let threads = try XCTUnwrap(read.toColdWorkspaceSnapshot()).threads
        XCTAssertEqual(threads.first { $0.id == "t" }?.externalJob, job.externalJob)
        XCTAssertNil(threads.first { $0.id == "plain" }?.externalJob)
    }
}
