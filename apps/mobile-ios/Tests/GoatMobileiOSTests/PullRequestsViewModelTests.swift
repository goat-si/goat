import XCTest
@testable import GoatMobileiOSCore

@MainActor
final class PullRequestsViewModelTests: XCTestCase {
    private func makeCoordinator(client: any GoatCoreClientProtocol = PreviewGoatCoreClient()) -> PullRequestCoordinatorStore {
        let prefs = PullRequestPreferencesStore(
            storage: MemoryPullRequestStorage(),
            settingsPreferences: SettingsPreferences(storage: MemoryPreferenceStorage())
        )
        return PullRequestCoordinatorStore(client: client, preferences: prefs)
    }

    func testFiltersPrStatesInvolvementEnvironmentSearchAndSavedViews() async {
        let coordinator = makeCoordinator()
        let vm = PullRequestsViewModel(coordinator: coordinator)

        await vm.load()
        XCTAssertEqual(vm.filteredEntries.map(\.number), [6528, 6539, 6540], "Default Open filter shows open and draft PRs")

        await vm.updateControls { $0.state = .merged }
        XCTAssertEqual(vm.filteredEntries.map(\.number), [6510])

        await vm.updateControls { $0.state = .closed }
        XCTAssertEqual(vm.filteredEntries.map(\.number), [6499])

        await vm.updateControls { $0.state = .all }
        XCTAssertEqual(vm.filteredEntries.count, 5)

        await vm.updateControls {
            $0.state = .open
            $0.involvement = .reviewing
        }
        XCTAssertEqual(vm.filteredEntries.map(\.number), [6539, 6540])

        await vm.selectEnvironment("cc-linux-01")
        XCTAssertEqual(vm.filteredEntries.map(\.number), [6540])

        await vm.resetFilters(clearEnvironment: true)
        XCTAssertNil(vm.selectedEnvironmentId)
        XCTAssertEqual(vm.activeControls, .defaultControls)

        vm.searchQuery = "label:parity 6528"
        XCTAssertEqual(vm.filteredEntries.map(\.number), [6528])
    }

    func testQuickActionConfirmationMutatesStateThroughV2Client() async {
        let coordinator = makeCoordinator()
        let vm = PullRequestsViewModel(coordinator: coordinator)
        await vm.load()
        guard let target = vm.filteredEntries.first(where: { $0.number == 6528 }) else {
            return XCTFail("Expected fixture PR #6528")
        }

        vm.requestMutationConfirmation(for: target, mutation: .close)
        XCTAssertNotNil(vm.pendingConfirmation)
        await vm.confirmPendingAction()

        await vm.updateControls { $0.state = .closed }
        XCTAssertTrue(vm.filteredEntries.contains(where: { $0.number == 6528 }))
    }

    func testUnconfiguredClientFailsClosedForPullRequestsV2() async {
        let coordinator = makeCoordinator(client: UnconfiguredGoatCoreClient())
        let vm = PullRequestsViewModel(coordinator: coordinator)
        await vm.load()

        if case .failed = vm.loadState {
            // Expected fail-closed behavior before M3-INT attaches live bindings.
        } else {
            XCTFail("Expected .failed load state for UnconfiguredGoatCoreClient, got \(vm.loadState)")
        }
    }
}
