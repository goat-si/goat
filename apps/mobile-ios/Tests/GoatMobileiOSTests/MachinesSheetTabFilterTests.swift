import XCTest
@testable import GoatMobileiOSCore

/// Pass 7 (P7T2b-01): a pick in the Machines sheet from Threads, Inbox or Bots changes what those tabs show.
/// RN: home-list-options.ts:76-94 (Threads), InboxTabScreen.tsx:430,906-918 (Inbox), BotsTabScreen.tsx:477,617-621,763-767 (Bots).
@MainActor
final class MachinesSheetTabFilterTests: XCTestCase {
    private func isolatedDefaults() throws -> UserDefaults {
        let suite = "goat.pass7.tests.\(UUID().uuidString)"
        addTeardownBlock { UserDefaults().removePersistentDomain(forName: suite) }
        return try XCTUnwrap(UserDefaults(suiteName: suite))
    }

    private func thread(_ id: String, machine: String) -> ThreadSummary {
        ThreadSummary(
            id: id, title: id, projectName: "p", machineName: machine, previewText: "",
            runState: .idle, unreadCount: 0, isPinned: false, machineID: machine
        )
    }

    private let machines = [
        MachineSummary(id: "studio", name: "Mac Studio", transportLabel: "Direct LAN", status: .online, activeThreadCount: 1),
        MachineSummary(id: "mbp", name: "MacBook Pro", transportLabel: "Direct LAN", status: .online, activeThreadCount: 1),
    ]

    func testThreadsListFollowsTheSheetPickAndAllMachines() throws {
        let store = FleetUIStore(defaults: try isolatedDefaults())
        let vm = ThreadsViewModel(
            preferences: ThreadListPreferencesStore(defaults: try isolatedDefaults()),
            tabFilter: ThreadsTabFilterStore()
        )
        vm.fleetUI = store
        let threads = [thread("a", machine: "studio"), thread("b", machine: "mbp")]
        XCTAssertEqual(Set(vm.layout(threads: threads, selectedThreadID: nil).rows.map(\.thread.id)), ["a", "b"])

        store.recordPick("mbp", from: .threads)
        XCTAssertEqual(vm.selectedMachineID, "mbp")
        XCTAssertEqual(vm.layout(threads: threads, selectedThreadID: nil).rows.map(\.thread.id), ["b"])

        store.recordPick(nil, from: .threads)
        XCTAssertNil(vm.selectedMachineID)
        XCTAssertEqual(Set(vm.layout(threads: threads, selectedThreadID: nil).rows.map(\.thread.id)), ["a", "b"])
    }

    func testThreadsOwnControlsWriteTheSharedSelectionAndMirrorThePreference() throws {
        let store = FleetUIStore(defaults: try isolatedDefaults())
        let preferences = ThreadListPreferencesStore(defaults: try isolatedDefaults())
        let vm = ThreadsViewModel(preferences: preferences, tabFilter: ThreadsTabFilterStore())
        vm.fleetUI = store
        vm.selectMachine("studio")
        XCTAssertEqual(store.selectedEnvironmentId, "studio")
        XCTAssertEqual(preferences.environmentId, "studio", "RN saves threadListFilters from the fleet selection")
        vm.resetFilters()
        XCTAssertNil(store.selectedEnvironmentId)
        XCTAssertNil(preferences.environmentId)
    }

    // RN never drops an unavailable machine from the shared selection (home-list-options.ts:76).
    func testThreadsInvalidationLeavesTheSharedSelectionAlone() throws {
        let store = FleetUIStore(defaults: try isolatedDefaults())
        let vm = ThreadsViewModel(
            preferences: ThreadListPreferencesStore(defaults: try isolatedDefaults()),
            tabFilter: ThreadsTabFilterStore()
        )
        vm.fleetUI = store
        store.recordPick("studio", from: .threads)
        vm.invalidateForMachineChange(validMachineIDs: [])
        XCTAssertEqual(store.selectedEnvironmentId, "studio")
        XCTAssertEqual(vm.selectedMachineID, "studio")
    }

    func testThreadsWithoutTheSharedStoreKeepItsPreferenceBehavior() throws {
        let preferences = ThreadListPreferencesStore(defaults: try isolatedDefaults())
        let vm = ThreadsViewModel(preferences: preferences, tabFilter: ThreadsTabFilterStore())
        vm.selectMachine("studio")
        XCTAssertEqual(vm.selectedMachineID, "studio")
        vm.invalidateForMachineChange(validMachineIDs: [])
        XCTAssertNil(vm.selectedMachineID)
    }

    func testInboxFiltersOnTheSheetPick() throws {
        let store = FleetUIStore(defaults: try isolatedDefaults())
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, fleetUI: store)
        let routes = InboxRoutes.workspaceDefault(workspace)
        let items = [
            InboxDecisionItem(id: "1", threadID: "t1", kind: .approval, title: "a", summary: "", sourceLabel: "GOAT · Mac Studio",
                              ageLabel: "1m", requiresBiometricApproval: false, machineID: "studio"),
            InboxDecisionItem(id: "2", threadID: "t2", kind: .approval, title: "b", summary: "", sourceLabel: "GOAT · MacBook Pro",
                              ageLabel: "1m", requiresBiometricApproval: false, machineID: "mbp"),
        ]
        XCTAssertNil(routes.machineFilterID())
        store.recordPick("mbp", from: .inbox)
        XCTAssertEqual(routes.machineFilterID(), "mbp")
        XCTAssertEqual(inboxFilteredQueue(items: items, machines: machines, machineID: routes.machineFilterID(), kindID: "all").map(\.id), ["2"])
        store.recordPick(nil, from: .inbox)
        XCTAssertNil(routes.machineFilterID())
        XCTAssertEqual(inboxFilteredQueue(items: items, machines: machines, machineID: routes.machineFilterID(), kindID: "all").count, 2)
    }

    // A shared source's nil is All machines; only a route without the shared source falls back to the tab's own pick.
    func testInboxViewResolutionTreatsSharedNilAsAllMachines() throws {
        let store = FleetUIStore(defaults: try isolatedDefaults())
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, fleetUI: store)
        let shared = InboxRoutes.workspaceDefault(workspace)
        XCTAssertNil(inboxMachineFilter(routes: shared, localSelection: "studio"))
        store.recordPick("mbp", from: .inbox)
        XCTAssertEqual(inboxMachineFilter(routes: shared, localSelection: "studio"), "mbp")

        let local = InboxRoutes(openDecisionInbox: nil, openMachines: nil, openAddEnvironment: nil, openThread: { _, _ in },
                                machineFilterID: { nil }, answerUserInput: nil, answerSecretRequest: nil, respondHandoff: nil)
        XCTAssertEqual(inboxMachineFilter(routes: local, localSelection: "studio"), "studio")
    }

    func testBotsPillShowsTheSheetPickAndAllMachines() throws {
        let store = FleetUIStore(defaults: try isolatedDefaults())
        XCTAssertNil(MachinePillSelection.name(selectedID: store.selectedEnvironmentId, machines: machines))
        store.recordPick("studio", from: .bots)
        let picked = WorkspaceMachinePill(
            machine: nil,
            machines: machines,
            selectedMachineName: MachinePillSelection.name(selectedID: store.selectedEnvironmentId, machines: machines),
            isActive: store.selectedEnvironmentId != nil
        ) {}
        XCTAssertEqual(picked.displayLabel, "Mac Studio · 2/2")
        store.recordPick(nil, from: .bots)
        let all = WorkspaceMachinePill(
            machine: nil,
            machines: machines,
            selectedMachineName: MachinePillSelection.name(selectedID: store.selectedEnvironmentId, machines: machines),
            isActive: store.selectedEnvironmentId != nil
        ) {}
        XCTAssertEqual(all.displayLabel, "All machines · 2/2")
    }

    func testBotsTabReadsTheSharedSelectionForItsPill() throws {
        let source = try String(contentsOf: URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/Features/Bots/BotsTabView.swift"), encoding: .utf8)
        XCTAssertTrue(source.contains("MachinePillSelection.name(selectedID: workspace.fleetUI.selectedEnvironmentId"))
    }
}
