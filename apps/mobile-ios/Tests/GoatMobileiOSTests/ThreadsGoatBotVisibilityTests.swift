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
}
