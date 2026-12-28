import Foundation
import XCTest
@testable import GoatMobileiOSCore
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// The list by project, with a scripted rule. Which project a thread belongs to is the core's part, and ThreadsProjectViewCoreTests runs it.
@MainActor
final class ThreadsProjectViewTests: XCTestCase {
    private static let day: TimeInterval = 1_798_000_000

    /// A project's threads by its id, and the others without a project.
    private static let rule: ProjectSectionsRule = { projects, threads, _, _, _ in
        var sections = projects.map { project in
            FfiProjectSection(
                key: "k-\(project.id)", kind: .project, label: project.title, machineName: nil, pathHint: nil,
                projects: [FfiSectionProjectRef(nodeId: project.nodeId, projectId: project.id)],
                threadIds: threads.filter { $0.projectId == project.id && !$0.isSnoozed }.map(\.id)
            )
        }
        let others = threads.filter { $0.projectId == nil && !$0.isSnoozed }.map(\.id)
        if !others.isEmpty {
            sections.append(FfiProjectSection(key: "folder:none", kind: .noProject, label: "", machineName: nil, pathHint: nil, projects: [], threadIds: others))
        }
        return sections
    }

    private func thread(_ id: String, project: String, status: ThreadListStatus = .ready, unread: Int = 0, pinned: Bool = false, minutesAgo: Double = 0) -> ThreadSummary {
        ThreadSummary(
            id: id, title: id, projectName: project, machineName: "m", previewText: "", runState: status.runState, unreadCount: unread, isPinned: pinned,
            machineID: "m", status: status, projectID: project, updatedAt: Date(timeIntervalSince1970: Self.day - minutesAgo * 60)
        )
    }

    private func group(_ project: String?, total: UInt64, _ state: FfiFillState = .done) -> MainListGroupFills.Group {
        let key = project.map { "project:\($0)" } ?? "other"
        return .init(
            id: FfiFillGroupId(hostId: "m", nodeId: nil, groupKey: key), machineID: "m",
            row: FfiMainGroup(groupKey: key, kind: project == nil ? .other : .project, projectId: project, botId: nil, ownerThreadId: nil,
                              counts: FfiGroupCounts(total: total, running: 0, needsYou: 0, unread: 0), latestActivityMs: nil, latestSeq: 1),
            state: state, isStale: false
        )
    }

    private func view(_ projects: [String], _ groups: [MainListGroupFills.Group] = [], isLoading: Bool = false) -> ThreadProjectView {
        var view = ThreadProjectView()
        view.facts = ProjectSectionFacts(projects: projects.map {
            ProjectSectionProject(place: ProjectOnMachine(machineID: "m", projectID: $0), workspaceRoot: "/\($0)", card: ProjectSectionCard(title: $0.uppercased()))
        }, homeID: "m")
        view.fill = MainListGroupFills(groups: groups, machines: ["m"], topLevel: ["m"], isLoading: isLoading)
        return view
    }

    private func build(_ threads: [ThreadSummary], _ view: ThreadProjectView, edit: (inout ThreadListPartitionInput) -> Void = { _ in }) -> ThreadListLayout {
        var input = ThreadListPartitionInput(threads: threads)
        input.lifecycle.capabilities = ["m": [.settlement, .snooze]]
        (input.projectView, input.projectSectionsRule) = (view, Self.rule)
        input.now = Date(timeIntervalSince1970: Self.day)
        edit(&input)
        return ThreadListPartition.build(input)
    }

    /// The list as words: a project by its name and number, a thread by its id.
    private func words(_ layout: ThreadListLayout) -> [String] {
        layout.items.map { item in
            switch item {
            case .pinnedHeader: "Pinned"
            case .priorityHeader: "Priority"
            case .threadsDivider: "Threads"
            case .row(let row): row.id
            case .launchGroup(let group): "line of \(group.id)"
            case .shelfHeader(let shelf, let count, _): "\(shelf.rawValue) \(count)"
            case .projectHeader(let header): "\(header.isExpanded ? "v" : ">") \(header.label ?? "-") \(header.count)\(header.isAtLeast ? "+" : "")"
            case .projectMore(let more): more.paging.label ?? "less"
            }
        }
    }

    func testPinnedStandsOnTopThenTheProjectsThenSnoozed() {
        let layout = build([
            thread("pin", project: "a", pinned: true), thread("run", project: "b", status: .working), thread("idle", project: "a"), thread("loose", project: ""),
            thread("sleeps", project: "a"),
        ], view(["a", "b"])) {
            $0.lifecycle.lifecycles = ["sleeps": ThreadListLifecycle(snoozedUntil: Date(timeIntervalSince1970: Self.day + 600))]
            $0.preferences.snoozedShelfExpanded = true
        }
        XCTAssertEqual(words(layout), ["Pinned", "pin", "v A 1", "idle", "v B 1", "run", "v - 1", "loose", "Snoozed 1", "sleeps"])
        XCTAssertEqual(layout.priorityThreadIDs, [], "this view has no Priority")
    }

    func testAClosedProjectKeepsItsRunningAndWaitingThreadsInSight() throws {
        var view = view(["a"])
        view.closedKeys = ["k-a"]
        let layout = build([
            thread("idle", project: "a"), thread("news", project: "a", unread: 1), thread("run", project: "a", status: .working), thread("ask", project: "a", status: .input),
        ], view)
        XCTAssertEqual(words(layout), ["> A 4", "ask", "run"])
        guard case .projectHeader(let header) = layout.items[0] else { return XCTFail("no header") }
        XCTAssertEqual(header.counts, LaunchedGroupCounts(total: 4, running: 1, needsYou: 1, unread: 1))
        XCTAssertEqual(LaunchedText.news(header.counts, Locale(identifier: "ko")), "확인 필요 1개 · 실행 중 1개 · 안 읽음 1개")
    }

    func testAProjectWithoutALoadedThreadShowsTheHostsNumber() {
        let layout = build([thread("one", project: "a")], view(["a", "b"], [group("a", total: 1), group("b", total: 40, .reading)], isLoading: true))
        XCTAssertEqual(words(layout), ["v A 1", "one", "v B 40+", "Loading"])
        // Pinned and snoozed threads are in the host's number and not in the project.
        let pinned = build([thread("pin", project: "b", pinned: true)], view(["b"], [group("b", total: 40, .open)]))
        XCTAssertEqual(words(pinned), ["Pinned", "pin", "v B 39+", "Show 20 more"])
    }

    /// The number after the rows is the one in the header less the rows on screen, also while most threads are not here yet.
    func testWhatIsLeftAddsUpToTheNumberInTheHeader() throws {
        let threads = (0..<300).map { thread("t\($0)", project: "a", minutesAgo: Double($0)) }
            + [thread("run", project: "a", status: .working), thread("news", project: "a", unread: 1)]
        for (total, state, limit) in [(480, FfiFillState.open, nil), (480, .open, 290), (480, .open, 310), (302, .done, nil)] as [(UInt64, FfiFillState, Int?)] {
            var view = view(["a"], [group("a", total: total, state)])
            view.limits = limit.map { ["k-a": $0] } ?? [:]
            let layout = build(threads, view)
            guard case .projectHeader(let header) = layout.items[0], case .projectMore(let more) = layout.items.last else { return XCTFail("no numbers") }
            let left = header.count - layout.rows.count
            XCTAssertEqual(header.count, Int(total))
            XCTAssertEqual(more.paging.remainingLabel, "\(left)\(state == .done ? "" : "+") left", "\(layout.rows.count) rows of \(total)")
            XCTAssertEqual(more.paging.label, "Show 20 more")
        }
        // The open thread stands below the first ten. It is on screen, so it is not left.
        var whole = view(["a"], [group("a", total: 302)])
        whole.limits = [:]
        let layout = build(threads, whole) { $0.selectedThreadID = "t200" }
        guard case .projectHeader(let header) = layout.items[0], case .projectMore(let more) = layout.items.last else { return XCTFail("no numbers") }
        XCTAssertTrue(layout.rows.contains { $0.id == "t200" })
        XCTAssertEqual(more.paging.remainingLabel, "\(header.count - layout.rows.count) left")
    }

    func testAFailedPageShowsInItsOwnProjectOnly() {
        let layout = build([thread("one", project: "a"), thread("two", project: "b")], view(["a", "b"], [group("a", total: 1), group("b", total: 40, .failed)]))
        XCTAssertEqual(words(layout), ["v A 1", "one", "v B 40+", "two", "Load failed · Retry"])
        XCTAssertEqual(layout.projects?.showsFailure, true, "so the end of the list does not say it again")
    }

    func testThreadsOfNoListedProjectAreOfferedAtTheEnd() {
        let layout = build([thread("one", project: "a")], view(["a"], [group("a", total: 1), group("unknown", total: 5, .open)]))
        XCTAssertEqual(layout.projects?.hasMoreOutside, true)
        XCTAssertEqual(build([thread("one", project: "a")], view(["a"], [group("a", total: 1)])).projects?.hasMoreOutside, false)
    }

    func testALongListStartsWithThreeOpenProjects() {
        let ids = ["a", "b", "c", "d", "e"]
        let threads = ids.flatMap { id in (0..<8).map { thread("\(id)\($0)", project: id, minutesAgo: Double($0)) } }
        let layout = build(threads, view(ids))
        XCTAssertEqual(words(layout).filter { $0.hasPrefix("v") || $0.hasPrefix(">") }, ["v A 8", "v B 8", "v C 8", "> D 8", "> E 8"])
        XCTAssertEqual(layout.projects?.closedKeys, ["k-d", "k-e"])
        XCTAssertEqual(build(Array(threads.prefix(24)), view(ids)).projects?.closedKeys, [], "a short list is all open")
        var chosen = view(ids)
        chosen.closedKeys = ["k-a"]
        XCTAssertEqual(build(threads, chosen).projects?.closedKeys, ["k-a"], "the person's choice counts")
    }

    func testTheOpenThreadStaysInAClosedProject() {
        var view = view(["a"])
        view.closedKeys = ["k-a"]
        XCTAssertEqual(words(build([thread("one", project: "a"), thread("two", project: "a")], view) { $0.selectedThreadID = "two" }), ["> A 2", "two"])
    }

    func testTheFiltersLeaveOutOtherProjects() {
        let threads = [thread("one", project: "a"), thread("two", project: "b")]
        XCTAssertEqual(words(build(threads, view(["a", "b", "c"])) { $0.projectName = "m:a" }), ["v A 1", "one"])
        XCTAssertEqual(words(build(threads, view(["a", "b"])) { $0.machineID = "other" }), [])
        XCTAssertEqual(words(build(threads, view(["a", "b"])) { $0.searchQuery = "one" }).contains("v A 1"), false, "search is one flat list")
    }

    // MARK: - The view model

    private func makeViewModel(_ defaults: UserDefaults) -> ThreadsViewModel {
        let viewModel = ThreadsViewModel(preferences: ThreadListPreferencesStore(defaults: defaults), tabFilter: ThreadsTabFilterStore())
        viewModel.projectSectionsRule = Self.rule
        viewModel.projectFacts = view(["a"]).facts
        return viewModel
    }

    func testTheChosenViewIsThereAfterARestartAndSwitchingKeepsEveryRow() throws {
        let name = "ThreadsProjectViewTests-\(UUID().uuidString)", defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        let threads = (0..<25).map { thread("t\($0)", project: "a", minutesAgo: Double($0)) }
        let viewModel = makeViewModel(defaults), client = PreviewGoatCoreClient()
        func rows() -> [String] { viewModel.layout(threads: threads, selectedThreadID: nil).rows.map(\.id) }
        func header() throws -> ThreadProjectHeaderModel {
            try XCTUnwrap(viewModel.layout(threads: threads, selectedThreadID: nil).items.lazy.compactMap { if case .projectHeader(let header) = $0 { header } else { nil } }.first)
        }
        func more() throws -> ThreadProjectMoreModel {
            try XCTUnwrap(viewModel.layout(threads: threads, selectedThreadID: nil).items.lazy.compactMap { if case .projectMore(let more) = $0 { more } else { nil } }.first)
        }
        let before = viewModel.layout(threads: threads, selectedThreadID: nil)
        XCTAssertNil(before.projects)

        viewModel.byProject = true
        XCTAssertEqual(rows().count, 10)
        viewModel.showMore(of: try more(), client: client)
        XCTAssertEqual(rows().count, 25)
        XCTAssertNil(viewModel.paging(layout: viewModel.layout(threads: threads, selectedThreadID: nil)), "each project has its own last row")
        viewModel.toggleProject(try header(), closedKeys: [], client: client)
        XCTAssertEqual(rows(), [])

        let restarted = makeViewModel(defaults)
        XCTAssertEqual(restarted.byProject, true)
        XCTAssertEqual(restarted.layout(threads: threads, selectedThreadID: nil).projects?.closedKeys, ["k-a"])

        viewModel.toggleProject(try header(), closedKeys: ["k-a"], client: client)
        XCTAssertEqual(rows().count, 10, "a project starts short again")
        viewModel.byProject = false
        XCTAssertEqual(viewModel.layout(threads: threads, selectedThreadID: nil), before)
    }

    func testAShortNameForTheFirstClosedProjectsIsSavedOnce() throws {
        let name = "ThreadsProjectViewTests-\(UUID().uuidString)", defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        let viewModel = makeViewModel(defaults)
        viewModel.noteClosedProjects([])
        XCTAssertNil(viewModel.preferences.closedProjects)
        viewModel.noteClosedProjects(["k-d"])
        viewModel.noteClosedProjects(["k-e"])
        XCTAssertEqual(viewModel.preferences.closedProjects, ["k-d"])
    }

    func testWithoutTheRuleThereIsNoChoice() throws {
        let name = "ThreadsProjectViewTests-\(UUID().uuidString)", defaults = try XCTUnwrap(UserDefaults(suiteName: name))
        defer { defaults.removePersistentDomain(forName: name) }
        let viewModel = makeViewModel(defaults)
        viewModel.byProject = true
        viewModel.projectSectionsRule = nil
        XCTAssertNil(viewModel.byProject)
        XCTAssertNil(viewModel.projectView)
    }

    func testJobsStandAboveTheProjectsWithoutATitle() {
        let layout = build([thread("one", project: "a")], view(["a"]))
        let job = ExternalJobItem(environmentID: "m", job: FfiExternalJob(
            jobId: "j", title: "Job", clientLabel: "Client A", clientKind: "other", repo: nil, branch: nil, updatedAt: "2026-12-24T08:00:00Z",
            status: .running, counts: FfiGroupCounts(total: 4, running: 1, needsYou: 0, unread: 0), failed: 0, unavailable: 0
        ))
        let items = ThreadsListDisplayItems.build(items: layout.items, pending: [], jobs: [job])
        guard items.count == 3, case .externalJob = items[0], case .projectHeader = items[1], case .row = items[2] else { return XCTFail("\(items.map(\.id))") }
    }
}
