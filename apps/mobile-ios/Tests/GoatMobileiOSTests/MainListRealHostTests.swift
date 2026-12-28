#if canImport(GoatClientCore)
import Foundation
import GoatClientCore
import XCTest
@testable import GoatMobileiOSCore

/// The whole thread list against a real host with many threads, over the real transport, queues and store.
///
/// Runs only when GOAT_LIST_HOST_JSON names the file that the seeded scratch host wrote. The host answers steps through files.
@MainActor
final class MainListRealHostTests: XCTestCase {
    private struct Seed: Decodable { let environmentId: String, steps: String, lead: String, leaving: String, childrenCount: Int, orphans: [String], deletable: [String] }
    private struct Answer: Decodable { var listed: [String]?, pairUrl: String?, error: String? }

    private struct Timeout: Error { let what: String }

    private var seed: Seed!
    private var client: LiveGoatCoreClient!
    private var steps = 0

    private func log(_ text: String) { print("LISTHOST", ISO8601DateFormatter().string(from: Date()), text) }

    private func until(_ what: String, seconds: Double = 60, _ holds: () async throws -> Bool) async throws {
        let end = Date().addingTimeInterval(seconds)
        while try await !holds() {
            guard Date() < end else { throw Timeout(what: what) }
            // discipline-allow: test-fixed-sleep bounded poll of a real host in another process
            try await Task.sleep(for: .milliseconds(20))
        }
    }

    /// Asks the host for a step and returns the threads that it lists afterwards.
    private func ask(_ step: String, ids: [String] = []) async throws -> Answer {
        steps += 1
        let folder = URL(fileURLWithPath: seed.steps), name = "\(UUID().uuidString)-\(steps)"
        try JSONSerialization.data(withJSONObject: ["do": step, "ids": ids]).write(to: folder.appendingPathComponent("\(name).new"))
        try FileManager.default.moveItem(at: folder.appendingPathComponent("\(name).new"), to: folder.appendingPathComponent("\(name).ask"))
        let done = folder.appendingPathComponent("\(name).done")
        try await until("host step \(step)") { FileManager.default.fileExists(atPath: done.path) }
        let answer = try JSONDecoder().decode(Answer.self, from: Data(contentsOf: done))
        if let error = answer.error { throw Timeout(what: "\(step): \(error)") }
        return answer
    }

    private var held: Set<String> { Set(client.frames.liveThreads().map { HostScopedThreadID.rawThreadID(from: $0.id) }) }
    private var fill: MainListFill { client.mainListFill(machineID: nil) }

    private func makeViewModel(byProject: Bool) -> ThreadsViewModel {
        let name = "MainListRealHostTests-\(UUID().uuidString)"
        addTeardownBlock { UserDefaults.standard.removePersistentDomain(forName: name) }
        let viewModel = ThreadsViewModel(preferences: ThreadListPreferencesStore(defaults: UserDefaults(suiteName: name)!), tabFilter: ThreadsTabFilterStore())
        if byProject { viewModel.byProject = true } else { viewModel.preferences.toggle(.settled) }
        return viewModel
    }

    private func layout(_ viewModel: ThreadsViewModel) async -> ThreadListLayout {
        viewModel.syncMainListFill(client: client)
        await viewModel.loadPage { try await self.client.searchThreads(query: $0) }
        let threads = viewModel.listedThreads(workspaceThreads: client.frames.liveThreads())
        await viewModel.loadLifecycle(threads: threads, client: client)
        return viewModel.layout(threads: threads, selectedThreadID: nil)
    }

    private func rows(_ layout: ThreadListLayout) -> [String] { layout.rows.map { HostScopedThreadID.rawThreadID(from: $0.id) } }

    /// Opens everything and taps Show more until none is left.
    private func rowsToTheEnd(_ viewModel: ThreadsViewModel, _ what: String) async throws -> (rows: [String], layout: ThreadListLayout) {
        var shown = await layout(viewModel), taps = 0
        if let projects = shown.projects {
            viewModel.noteClosedProjects(projects.closedKeys)
            for case .projectHeader(let header) in shown.items where !header.isExpanded {
                viewModel.toggleProject(header, closedKeys: viewModel.preferences.closedProjects ?? [], client: client)
            }
            shown = await layout(viewModel)
        }
        while taps < 200 {
            let more = shown.items.lazy.compactMap { if case .projectMore(let more) = $0, more.paging.offersMore { more } else { nil } }.first
            if let more { viewModel.showMore(of: more, client: client) }
            else if viewModel.paging(layout: shown)?.offersMore == true { viewModel.showMore(client: client) }
            else { break }
            taps += 1
            try await until("\(what): page \(taps)") { !self.fill.isLoading }
            shown = await layout(viewModel)
        }
        log("\(what): \(rows(shown).count) rows after \(taps) taps, shelf \(shown.settledCount)")
        return (rows(shown), shown)
    }

    private func check(_ expected: Set<String>, _ what: String) async throws {
        for (view, sort) in [(false, ThreadListSort.lastActivity), (false, .created), (true, .lastActivity)] {
            let viewModel = makeViewModel(byProject: view)
            viewModel.sort = sort
            let name = "\(what), \(view ? "by project" : "\(sort)")"
            let (rows, layout) = try await rowsToTheEnd(viewModel, name)
            XCTAssertEqual(rows.count, Set(rows).count, "\(name): twice")
            XCTAssertEqual(expected.subtracting(rows).count, 0, "\(name): missing")
            XCTAssertEqual(Set(rows).subtracting(expected).count, 0, "\(name): too many")
            XCTAssertNotEqual(viewModel.paging(layout: layout)?.offersMore, true, "\(name): the end")
            if view {
                for case .projectHeader(let header) in layout.items { XCTAssertFalse(header.isAtLeast, "\(name): \(header.label ?? "no project") has a plus") }
            }
        }
        XCTAssertTrue(fill.isComplete, "\(what): complete")
    }

    /// Runs a step while the rows are watched. Returns the most that were missing at a time.
    private func watching(_ stay: Set<String>, _ body: () async throws -> Void) async throws -> Int {
        let watch = Task { @MainActor () -> Int in
            var most = 0
            while !Task.isCancelled {
                most = max(most, stay.subtracting(held).count)
                // discipline-allow: test-fixed-sleep samples the list while a real host answers
                try? await Task.sleep(for: .milliseconds(5))
            }
            return most
        }
        do { try await body() } catch { watch.cancel(); throw error }
        watch.cancel()
        return await watch.value
    }

    private func goAway() async throws {
        client.quiesceBackgroundSockets(keepActiveMachine: false, reason: "test")
        try await until("the connection to end") { self.client.lock.withLock { self.client.socketIDByEnv.isEmpty } }
    }

    private func comeBack() async throws {
        client.handleSceneDidBecomeActive()
        try await until("the connection") { self.client.lock.withLock { !self.client.socketIDByEnv.isEmpty } }
    }

    /// The first pages are here, and nothing more comes on its own.
    private func untilFilled(_ expected: Set<String>) async throws {
        try await until("the fill, \(held.count) held") {
            let fill = self.fill
            return fill.isUsed && !fill.isLoading && !fill.hasFailed && (fill.isComplete || fill.canLoadMore)
        }
    }

    func testEveryThreadIsListedOverARealConnection() async throws {
        guard let path = ProcessInfo.processInfo.environment["GOAT_LIST_HOST_JSON"], !path.isEmpty else { throw XCTSkip("Set GOAT_LIST_HOST_JSON to run it.") }
        seed = try JSONDecoder().decode(Seed.self, from: Data(contentsOf: URL(fileURLWithPath: path)))
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent("list-host-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: folder) }
        let store = NativePairedMachineStore(backend: InMemoryKeychainForRealHub())
        try launch(folder, store)
        let invite = try await ask("invite")
        var listed = Set(try XCTUnwrap(invite.listed))
        let started = Date()
        _ = try await client.pairMachine(input: .pairingURI(try XCTUnwrap(invite.pairUrl)))
        log("paired after \(Date().timeIntervalSince(started)) s")
        try await until("the first answer") { !self.client.frames.caughtUpCardEnvironments().isEmpty }
        log("first answer after \(Date().timeIntervalSince(started)) s, \(held.count) held")
        try await untilFilled(listed)
        log("filled after \(Date().timeIntervalSince(started)) s, \(held.count) held of \(listed.count), complete \(fill.isComplete)")
        try await check(listed, "cold start")

        var missing = try await watching(listed) {
            try await self.goAway()
            try await self.comeBack()
            let back = Date()
            try await self.untilFilled(listed)
            self.log("filled again after \(Date().timeIntervalSince(back)) s, complete \(self.fill.isComplete)")
        }
        XCTAssertEqual(missing, 0, "a reconnect takes no row away")
        try await check(listed, "reconnect")

        let gone = Set(seed.deletable.prefix(3))
        missing = try await watching(listed.subtracting(gone)) {
            try await self.goAway()
            let answer = try await self.ask("delete", ids: Array(gone))
            listed = Set(try XCTUnwrap(answer.listed))
            try await self.comeBack()
            try await self.untilFilled(listed)
            try await self.check(listed, "deleted while away")
        }
        XCTAssertEqual(missing, 0, "only the deleted threads go")
        XCTAssertTrue(held.isDisjoint(with: gone))

        missing = try await watching(listed.subtracting([seed.leaving])) {
            let answer = try await self.ask("archive", ids: [self.seed.leaving])
            listed = Set(try XCTUnwrap(answer.listed))
            XCTAssertTrue(listed.isSuperset(of: self.seed.orphans), "the host lists the threads of an archived coordinator")
            try await self.until("the threads of the archived coordinator", seconds: 30) { self.fill.isUsed && !self.fill.isLoading && self.held.isSuperset(of: self.seed.orphans) || self.fill.canLoadMore }
            try await self.check(listed, "archived coordinator")
        }
        XCTAssertEqual(missing, 0, "its threads get rows, and no other row goes")

        missing = try await watching(listed) {
            _ = try await self.ask("restart")
            try await self.until("the host to come back", seconds: 90) { self.fill.isUsed && !self.fill.isLoading && self.fill.isComplete || self.fill.canLoadMore }
            try await self.check(listed, "host restart")
        }
        XCTAssertEqual(missing, 0, "a restart of the host takes no row away")

        // The connection ends while the list is read again, and the app is closed.
        try await goAway()
        try await comeBack()
        try await until("the fill to begin") { self.client.frames.mainListFills.socketID(for: self.seed.environmentId) != nil }
        try await goAway()
        log("dropped out while filling, complete \(fill.isComplete)")
        _ = try await ask("stop")
        client = nil
        try launch(folder, store)
        _ = try await client.loadWorkspaceSnapshot()
        try await checkOffline(listed, gone: gone, "offline launch")

        // Another thread goes while the app is closed.
        client = nil
        _ = try await ask("start")
        let closed = Set(seed.deletable.dropFirst(3))
        let left = try await ask("delete", ids: Array(closed))
        listed = Set(try XCTUnwrap(left.listed))
        try launch(folder, store)
        _ = try await client.loadWorkspaceSnapshot()
        try await until("the first answer after a launch") { !self.client.frames.caughtUpCardEnvironments().isEmpty }
        try await untilFilled(listed)
        try await check(listed, "relaunch")
        _ = try await ask("stop")
        client = nil
        try launch(folder, store)
        _ = try await client.loadWorkspaceSnapshot()
        try await checkOffline(listed, gone: gone.union(closed), "second offline launch")
    }

    private func launch(_ folder: URL, _ store: NativePairedMachineStore) throws {
        client = LiveGoatCoreClient(
            bridge: try UniFFINativeClientBridge(
                conversationsDBPath: folder.appendingPathComponent("conversations.sqlite").path,
                shellStorePath: folder.appendingPathComponent("shell-store.sqlite").path, penChannel: .dev
            ), identity: .dev, machineStore: store, enableNetworkMonitor: false
        )
    }

    /// What the list shows without any computer. The core starts a launch with the 200 most important saved cards.
    /// The thread of a bot itself is one of them and is never a row, so it is counted apart.
    private func checkOffline(_ listed: Set<String>, gone: Set<String>, _ what: String) async throws {
        let saved = try await client.searchThreads(query: ThreadSearchQuery(query: "", limit: 5_000, rootOnly: true)).items
        let rows = Set(try await rowsToTheEnd(makeViewModel(byProject: false), what).rows)
        let hidden = saved.filter { !rows.contains(HostScopedThreadID.rawThreadID(from: $0.id)) }
        log("\(what): \(rows.count) rows of \(listed.count) and \(hidden.count) hidden, of \(saved.count) saved")
        XCTAssertEqual(saved.count, min(200, listed.count), "what the core keeps")
        XCTAssertEqual(hidden.filter { $0.botSession != true }.map(\.id), [], "only the thread of a bot is left out")
        XCTAssertEqual(rows.count + hidden.count, saved.count)
        XCTAssertEqual(rows.subtracting(listed), [], "no row that the host does not list")
        XCTAssertTrue(Set(saved.map { HostScopedThreadID.rawThreadID(from: $0.id) }).isDisjoint(with: gone), "deleted threads stay away")
    }
}
#endif
