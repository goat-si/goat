import Foundation
@testable import GoatMobileiOSCore

/// Shared thread list fixtures for the Threads tab suites.
enum ThreadListFixtures {
    /// The rank of one row that nothing holds.
    static func priorityRank(_ thread: ThreadSummary, lifecycle: ThreadListLifecycle = ThreadListLifecycle()) -> Int? {
        var input = ThreadListPartitionInput(threads: [thread])
        input.lifecycle.lifecycles = [thread.id: lifecycle]
        return ThreadListPartition.build(input).rows.first?.priorityRank
    }

    /// An idle thread that the person brought back from the shelf. Without it an idle thread stands in the shelf.
    static var kept: ThreadListLifecycle {
        var lifecycle = ThreadListLifecycle()
        lifecycle.isKeptActive = true
        return lifecycle
    }

    static let now = Date(timeIntervalSince1970: 1_800_000_000)

    /// Loads the host page through `client.searchThreads`, as the tab does.
    @MainActor
    static func loadHostPage(_ vm: ThreadsViewModel, _ client: any GoatCoreClientProtocol) async {
        await vm.loadPage(fetch: { try await client.searchThreads(query: $0) })
    }

    /// A view model on its own preferences suite and Terminals selection, so tests never share state.
    @MainActor
    static func viewModel(copied: (@MainActor @Sendable (String) -> Void)? = nil,
                          now clock: (@MainActor () -> Date)? = nil) -> ThreadsViewModel {
        let suite = "threads-vm-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defaults.removePersistentDomain(forName: suite)
        return ThreadsViewModel(
            preferences: ThreadListPreferencesStore(defaults: defaults),
            tabFilter: ThreadsTabFilterStore(),
            appPreferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            effects: ThreadsPlatformEffects(copy: { copied?($0) }, lightImpact: {}),
            now: { clock?() ?? now }
        )
    }

    static func thread(
        _ id: String,
        project: String = "goat",
        machine: String = "mac-studio",
        runState: ThreadRunState = .idle,
        unread: Int = 0,
        pinned: Bool = false,
        archived: Bool = false
    ) -> ThreadSummary {
        ThreadSummary(
            id: id,
            title: "Thread \(id)",
            projectName: project,
            machineName: machine,
            previewText: "preview \(id)",
            runState: runState,
            unreadCount: unread,
            isPinned: pinned,
            isArchived: archived,
            machineID: machine
        )
    }

    static let fullCapabilities: ThreadListCapabilities = [
        .settlement, .snooze, .pinning, .pinReorder, .activeReorder, .autoSettleOptOut, .titleRegeneration,
    ]

    static func snapshot(
        _ lifecycles: [String: ThreadListLifecycle],
        capabilities: ThreadListCapabilities = fullCapabilities,
        calls: Set<ThreadListCall> = Set(ThreadListCall.allCases)
    ) -> ThreadListLifecycleSnapshot {
        ThreadListLifecycleSnapshot(
            lifecycles: lifecycles,
            capabilities: ["mac-studio": capabilities, "mbp": capabilities],
            calls: calls
        )
    }
}
