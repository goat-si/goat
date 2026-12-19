import XCTest
@testable import GoatMobileiOSCore

/// Pass 9 rows on the Threads tab (P9T1-02, P9T1-03) and the row-origin order found while answering it.
@MainActor
final class ThreadsPassNineTests: XCTestCase {
    private func fleetStore() -> FleetUIStore {
        let suite = "threads-fleet-\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defaults.removePersistentDomain(forName: suite)
        return FleetUIStore(defaults: defaults)
    }

    /// P9T1-02: RN keeps the window only for the scope it grew in (`usePagedThreadList.ts:79-83`), so a Machines sheet
    /// pick, which changes the shared selection without `selectMachine`, starts again at 10 rows.
    func testAMachinesSheetPickResetsTheWindow() async {
        let host = ThreadsHostDouble { _ in ThreadPageResult(items: [], nextCursor: nil, hasMore: false, totalCount: 0) }
        let vm = ThreadListFixtures.viewModel()
        let fleet = fleetStore()
        vm.fleetUI = fleet
        await vm.loadPage(fetch: host.fetch)
        vm.showMore()
        XCTAssertEqual(vm.pageLimit, 30)
        _ = fleet.recordPick("mbp", from: .threads)
        XCTAssertEqual(vm.pageLimit, 10)
        XCTAssertFalse(vm.showLessAvailable)
        vm.syncPageWindow() // the tab does this when it sees the new scope
        _ = fleet.recordPick(nil, from: .threads)
        XCTAssertEqual(vm.pageLimit, 10, "a window grown in one scope is not restored by returning to it")
    }

    /// P9T1-03: the tab's view model reads the shared pick from its first fetch, not the stale list preference.
    func testTheTabsViewModelStartsOnTheSharedPick() {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        _ = workspace.fleetUI.recordPick("cc-linux-01", from: .threads)
        defer { _ = workspace.fleetUI.recordPick(nil, from: .threads) }
        let vm = ThreadsTabView.makeViewModel(for: workspace)
        XCTAssertTrue(vm.fleetUI === workspace.fleetUI)
        XCTAssertEqual(vm.pagerScope.machineID, "cc-linux-01")
    }

    /// RN's row prints the workspace folder first and the title only without one (`thread-list-v2-row-meta.tsx:119`);
    /// the project filter prints the project title (`homeThreadList.ts:170-180`).
    func testTheRowPrintsTheFolderAndTheFilterTheTitle() {
        let renamed = ThreadSummary(id: "t", title: "T", projectName: "p1", machineName: "mac-studio", previewText: "",
                                    runState: .idle, unreadCount: 0, isPinned: false, machineID: "mac-studio",
                                    projectID: "p1", projectTitle: "GOAT app", projectWorkspaceRoot: "/Users/j/dev/goat")
        XCTAssertEqual(ThreadRowOrigin.text(for: renamed, remoteMachineName: nil), "goat · mac-studio")
        XCTAssertEqual(ThreadListFixtures.viewModel().projectOptions(from: [renamed]).map(\.label), ["GOAT app"])
        let titleOnly = ThreadSummary(id: "u", title: "U", projectName: "p2", machineName: "mac-studio", previewText: "",
                                      runState: .idle, unreadCount: 0, isPinned: false, machineID: "mac-studio",
                                      projectID: "p2", projectTitle: "Scratch")
        XCTAssertEqual(ThreadRowOrigin.text(for: titleOnly, remoteMachineName: nil), "Scratch · mac-studio")
        let uuidTitle = ThreadSummary(id: "v", title: "V", projectName: "p3", machineName: "mac-studio", previewText: "",
                                      runState: .idle, unreadCount: 0, isPinned: false, machineID: "mac-studio",
                                      projectID: "p3", projectTitle: "0b9a3f1e-7c2d-4e8a-9f10-2b3c4d5e6f70")
        XCTAssertEqual(ThreadRowOrigin.text(for: uuidTitle, remoteMachineName: nil), "mac-studio", "never an id")
    }

    /// Live-run row: RN's row leads with the thread's provider mark, or with nothing when the provider is unknown
    /// (`thread-list-v2-items.tsx:1045-1081`); it never draws the GOAT glyph for an agent thread.
    func testTheRowLeadsWithTheProviderOrNothing() {
        let agent = ThreadSummary(id: "a", title: "A", projectName: "", machineName: "", previewText: "", runState: .idle,
                                  unreadCount: 0, isPinned: false, isOwnedAgent: true)
        XCTAssertNil(ThreadRowLeadingMark.providerID(for: agent))
        let codex = ThreadSummary(id: "c", title: "C", projectName: "", machineName: "", previewText: "", runState: .idle,
                                  unreadCount: 0, isPinned: false, providerID: "codex")
        XCTAssertEqual(ThreadRowLeadingMark.providerID(for: codex), "codex")
    }
}
