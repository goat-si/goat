#if canImport(GoatClientCore)
import Foundation
import GoatClientCore
import XCTest
@testable import GoatMobileiOSCore

/// The list by project with the core's own rule and planner, in the Simulator.
@MainActor
final class ThreadsProjectViewCoreTests: XCTestCase {
    private typealias Host = LaunchedHost
    private typealias Store = MainListFillCoreTests.Store

    private static func repository(_ key: String) -> [String: Any] { ["canonicalKey": key, "displayName": key, "name": key.split(separator: "/").last.map(String.init) ?? key] }

    private func makeViewModel() -> ThreadsViewModel {
        let name = "ThreadsProjectViewCoreTests-\(UUID().uuidString)"
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: name) }
        let viewModel = ThreadsViewModel(preferences: ThreadListPreferencesStore(defaults: UserDefaults(suiteName: name)!), tabFilter: ThreadsTabFilterStore())
        viewModel.byProject = true
        return viewModel
    }

    private func layout(_ viewModel: ThreadsViewModel, _ host: Host) async -> ThreadListLayout {
        viewModel.syncMainListFill(client: host.client)
        await viewModel.loadPage { try await host.client.searchThreads(query: $0) }
        let threads = viewModel.listedThreads(workspaceThreads: host.client.frames.liveThreads())
        await viewModel.loadLifecycle(threads: threads, client: host.client)
        return viewModel.layout(threads: threads, selectedThreadID: nil)
    }

    private func headers(_ layout: ThreadListLayout) -> [ThreadProjectHeaderModel] {
        layout.items.compactMap { if case .projectHeader(let header) = $0 { header } else { nil } }
    }

    private func mores(_ layout: ThreadListLayout) -> [ThreadProjectMoreModel] {
        layout.items.compactMap { if case .projectMore(let more) = $0 { more } else { nil } }
    }

    private func rows(_ layout: ThreadListLayout) -> [String] { layout.rows.map { HostScopedThreadID.rawThreadID(from: $0.id) } }

    /// One repository is a project on the paired computer, and a linked one has a thread in its own checkout of it.
    func testARepositoryOnTwoComputersIsOneProject() async throws {
        let host = try await Host.connect()
        await host.sayHello(Host.newHost)
        await host.emit(["type": "projects", "projects": [
            ["id": "p1", "title": "shop", "workspaceRoot": "/Users/a/shop", "repositoryIdentity": Self.repository("github.com/acme/shop"),
             "createdAt": "2026-12-01T08:00:00Z", "updatedAt": "2026-12-01T08:00:00Z"],
        ]])
        func card(_ id: String, _ more: [String: Any]) -> [String: Any] { Host.card(id).merging(more) { $1 } }
        await host.emit(["type": "cards_changed", "subId": "cards", "cards": [
            card("here", ["projectId": "p1", "workspace": ["mode": "local", "root": "/Users/a/shop"], "engine": ["cwd": "/Users/a/shop"]]),
            card("there", ["projectId": "p9", "machine": ["nodeId": "node-b", "name": "Laptop"], "workspace": ["mode": "local", "root": "/home/b/shop"],
                           "engine": ["cwd": "/home/b/shop"], "checkout": ["mainRoot": "/home/b/shop"], "repositoryKey": "github.com/acme/shop"]),
            card("loose", ["engine": ["cwd": "/tmp"], "checkout": [String: Any]()]),
        ]])
        await host.emit(MainListFillTests.rollups([MainListFillTests.project("p1", total: 1), ["groupKey": "other", "kind": "other", "total": 1]]))
        await host.emit(["type": "cards_caught_up", "subId": "cards"])
        let shown = await layout(makeViewModel(), host)
        XCTAssertEqual(headers(shown).map(\.label), ["shop", nil])
        XCTAssertEqual(Set(rows(shown).prefix(2)), ["here", "there"])
        XCTAssertEqual(rows(shown).last, "loose")
    }

    /// Six projects with 50 threads each are read to their end, each with its own Show more, also after a reconnect.
    func testEveryThreadIsReachedInItsProject() async throws {
        let store = Store()
        for index in 0..<6 { store.add(project: "p\(index)", count: 50, from: index * 60) }
        let host = try await Host.connect()
        await host.emit(["type": "projects", "projects": (0..<6).map { ["id": "p\($0)", "title": "Project \($0)", "workspaceRoot": "/w/p\($0)"] }])
        await store.hello(host)
        try await store.serve(host)
        await host.goAway()
        let next = await host.connectAgain()
        await store.hello(next)
        let viewModel = makeViewModel()
        let during = await layout(viewModel, next)
        XCTAssertEqual(headers(during).map(\.count), Array(repeating: 50, count: 6))
        XCTAssertTrue(headers(during).allSatisfy(\.isAtLeast), "the projects are read again")
        try await store.serve(next)
        var shown = await layout(viewModel, next)
        XCTAssertEqual(headers(shown).map(\.label), (0..<6).map { "Project \($0)" }, "the newest first")
        XCTAssertEqual(headers(shown).map(\.isExpanded), [true, true, true, false, false, false])
        XCTAssertFalse(headers(shown).contains(where: \.isAtLeast))
        viewModel.noteClosedProjects(shown.projects?.closedKeys)
        for header in headers(shown).dropFirst(3) { viewModel.toggleProject(header, closedKeys: viewModel.preferences.closedProjects ?? [], client: next.client) }
        for _ in 0..<20 {
            shown = await layout(viewModel, next)
            guard let more = mores(shown).first(where: \.paging.offersMore) else { break }
            XCTAssertEqual(more.paging.label?.hasPrefix("Show "), true)
            viewModel.showMore(of: more, client: next.client)
            try await store.serve(next)
        }
        XCTAssertEqual(rows(shown).count, 300)
        XCTAssertEqual(Set(rows(shown)).count, 300)
        XCTAssertNil(viewModel.paging(layout: shown))
    }

    /// Beyond the limit of the background fill, the next threads of a project come when it is asked for them, and only its own.
    func testAProjectBeyondTheLimitLoadsItsOwnNextThreads() async throws {
        let store = Store()
        store.add(project: "p0", count: 450)
        store.add(project: "p1", count: 250, from: 1_000)
        let host = try await Host.connect()
        await host.emit(["type": "projects", "projects": [["id": "p0", "title": "A", "workspaceRoot": "/w/a"], ["id": "p1", "title": "B", "workspaceRoot": "/w/b"]]])
        await store.hello(host)
        try await store.serve(host)
        let viewModel = makeViewModel()
        var shown = await layout(viewModel, host)
        XCTAssertEqual(headers(shown).map(\.count), [450, 250], "the number is the host's")
        XCTAssertEqual(headers(shown).contains(where: \.isAtLeast), true)
        for _ in 0..<60 {
            guard let more = mores(shown).last(where: { $0.key == headers(shown)[1].key && $0.paging.offersMore }) else { break }
            viewModel.showMore(of: more, client: host.client)
            try await store.serve(host)
            shown = await layout(viewModel, host)
        }
        XCTAssertEqual(rows(shown).count { $0.hasPrefix("p1-") }, 250)
        XCTAssertFalse(headers(shown)[1].isAtLeast)
    }

    /// A page fails in one project. Its rows stay, it alone offers Retry, and Retry finishes it.
    func testAFailedPageStaysInItsProject() async throws {
        let store = Store()
        store.add(project: "p0", count: 5)
        store.add(project: "p1", count: 120, from: 100)
        store.failing = ["project:p1 100"]
        let host = try await Host.connect()
        await host.emit(["type": "projects", "projects": [["id": "p0", "title": "A", "workspaceRoot": "/w/a"], ["id": "p1", "title": "B", "workspaceRoot": "/w/b"]]])
        await store.hello(host)
        try await store.serve(host)
        let viewModel = makeViewModel()
        var shown = await layout(viewModel, host)
        XCTAssertEqual(headers(shown).map(\.isAtLeast), [false, true])
        XCTAssertNil(viewModel.paging(layout: shown), "the project says it itself, or offers the rows it has first")
        for _ in 0..<12 {
            guard let more = mores(shown).last, more.paging.offersMore, !more.paging.failed else { break }
            viewModel.showMore(of: more, client: host.client)
            shown = await layout(viewModel, host)
        }
        XCTAssertEqual(mores(shown).last?.paging.label, "Load failed · Retry")
        XCTAssertEqual(rows(shown).count, 105)
        viewModel.showMore(of: try XCTUnwrap(mores(shown).last), client: host.client)
        try await store.serve(host)
        shown = await layout(viewModel, host)
        XCTAssertEqual(headers(shown).map(\.count), [5, 120])
        XCTAssertEqual(headers(shown).map(\.isAtLeast), [false, false])
    }

    /// A coordinator in a project has its line there too, and the line opens its sheet.
    func testACoordinatorKeepsItsLineInItsProject() async throws {
        let store = Store()
        store.add(project: "p0", count: 3)
        store.groups.append((["groupKey": "thread:p0-1", "kind": "thread", "ownerThreadId": "p0-1", "total": 148], []))
        let host = try await Host.connect()
        await host.emit(["type": "projects", "projects": [["id": "p0", "title": "A", "workspaceRoot": "/w/a"]]])
        await store.hello(host)
        try await store.serve(host)
        let viewModel = makeViewModel()
        let shown = await layout(viewModel, host)
        XCTAssertEqual(rows(shown), ["p0-0", "p0-1", "p0-2"])
        let line = try XCTUnwrap(shown.items.lazy.compactMap { if case .launchGroup(let group) = $0 { group } else { nil } }.first)
        XCTAssertEqual(line.counts.total, 148)
        viewModel.openGroupSheet(line.thread, counts: line.counts, client: host.client)
        XCTAssertNotNil(viewModel.launchedSheets.open)
    }
}
#endif
