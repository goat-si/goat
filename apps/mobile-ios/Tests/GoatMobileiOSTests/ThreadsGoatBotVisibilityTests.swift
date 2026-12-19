import XCTest
@testable import GoatMobileiOSCore

/// Live-run row: thread lists leave GOAT Bot's threads out unless this device shows them (Settings › Thread behavior ›
/// Show GOAT Bot threads, `showGoatBotThreads`, off by default); search still finds them
/// (`goatBotThreadVisibility.ts:17-24`, `visibility.ts:51-55,75-88,196-205`, `threadListV2.ts:490-495`).
@MainActor
final class ThreadsGoatBotVisibilityTests: XCTestCase {
    private func thread(_ id: String) -> ThreadSummary {
        ThreadSummary(id: id, title: "Thread \(id)", projectName: "goat", machineName: "m", previewText: "",
                      runState: .idle, unreadCount: 0, isPinned: false, machineID: "m")
    }

    private func viewModel(showBotThreads: Bool?) -> ThreadsViewModel {
        let suite = "threads-bot-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defaults.removePersistentDomain(forName: suite)
        let app = SettingsPreferences(storage: MemoryPreferenceStorage())
        if let showBotThreads { app.update { $0.showGoatBotThreads = showBotThreads } }
        return ThreadsViewModel(preferences: ThreadListPreferencesStore(defaults: defaults), tabFilter: ThreadsTabFilterStore(),
                                appPreferences: app)
    }

    private let threads: [String] = [
        "goat-bot-session:abc", "channel-bot:main", "channel-member-bot:writer", "channel-worker:task-1",
        "remote-channel-worker:task-2", "thr-person",
    ]

    func testGoatBotThreadsStayOutOfTheListByDefault() {
        let vm = viewModel(showBotThreads: nil)
        let rows = vm.layout(threads: threads.map(thread), selectedThreadID: nil).rows.map(\.thread.id)
        XCTAssertEqual(rows, ["thr-person"])
    }

    func testShowGoatBotThreadsListsThem() {
        let vm = viewModel(showBotThreads: true)
        let rows = vm.layout(threads: threads.map(thread), selectedThreadID: nil).rows.map(\.thread.id)
        XCTAssertEqual(Set(rows), Set(threads))
    }

    func testSearchStillFindsThem() {
        let vm = viewModel(showBotThreads: false)
        vm.openSearch(entryOffset: nil)
        vm.searchQuery = "Thread"
        let rows = vm.layout(threads: threads.map(thread), selectedThreadID: nil).rows.map(\.thread.id)
        XCTAssertTrue(rows.contains("goat-bot-session:abc"))
    }

    /// P10CD-01: the live client scopes ids to their host (`<environment>::<raw id>`); RN matches the raw id
    /// (`visibility.ts:51-55,196-205`), so the environment prefix comes off before the match.
    func testHostScopedBotThreadsStayOutToo() {
        XCTAssertTrue(ThreadGoatBotVisibility.isGoatBotThread(id: "mac-studio::channel-bot:main"))
        XCTAssertTrue(ThreadGoatBotVisibility.isGoatBotThread(id: "env-1::goat-bot-session:abc"))
        XCTAssertFalse(ThreadGoatBotVisibility.isGoatBotThread(id: "mac-studio::thr-person"))
        let vm = viewModel(showBotThreads: nil)
        let rows = vm.layout(threads: [thread("mac-studio::channel-worker:t1"), thread("mac-studio::thr-person")],
                             selectedThreadID: nil).rows.map(\.thread.id)
        XCTAssertEqual(rows, ["mac-studio::thr-person"])
    }

    /// P10O2-01: a host whose only threads are hidden GOAT Bot threads reads as having no threads (No threads yet),
    /// not as a list with nothing in it.
    func testOnlyHiddenBotThreadsCountAsNoThreads() async {
        let vm = viewModel(showBotThreads: nil)
        let bots = [thread("goat-bot-session:abc"), thread("mac-studio::channel-worker:t1")]
        let host = ThreadsHostDouble { query in
            ThreadPageResult(items: query.runStates == nil ? bots : [], nextCursor: nil, hasMore: false, totalCount: 2)
        }
        await vm.loadPage(fetch: host.fetch)
        let snapshot = WorkspaceSnapshot(accountInitials: "J", activeMachine: nil, machines: [], bots: [], threads: bots,
                                         inboxItems: [], librarySections: [])
        let layout = vm.layout(threads: vm.listedThreads(snapshot: snapshot), selectedThreadID: nil)
        XCTAssertFalse(vm.hasAnyThreads(layout: layout, snapshot: snapshot))
        let shown = viewModel(showBotThreads: true)
        XCTAssertTrue(shown.hasAnyThreads(layout: shown.layout(threads: bots, selectedThreadID: nil), snapshot: snapshot))
    }
}
