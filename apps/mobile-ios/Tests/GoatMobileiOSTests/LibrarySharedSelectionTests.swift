import XCTest
@testable import GoatMobileiOSCore

/// Pass 7 (P7T2b-02): Library reads the shared selection and its revision (RN LibraryTabScreen.tsx:139-185),
/// not the workspace's active machine, so a persisted Library machine wins at launch under All machines and a
/// Library pick lasts only until the shared selection changes.
@MainActor
final class LibrarySharedSelectionTests: XCTestCase {
    private final class MemoryLibraryStore: LibraryMachineStore, @unchecked Sendable {
        var id: String?
        init(_ id: String?) { self.id = id }
        func lastMachineID() -> String? { id }
        func setLastMachineID(_ id: String) { self.id = id }
    }

    private func machine(_ id: String) -> MachineSummary {
        MachineSummary(id: id, name: id, transportLabel: "Direct LAN", status: .online, activeThreadCount: 0)
    }

    private func isolatedStore() throws -> (FleetUIStore, String) {
        let suite = "goat.pass7.library.\(UUID().uuidString)"
        return (FleetUIStore(defaults: try XCTUnwrap(UserDefaults(suiteName: suite))), suite)
    }

    func testRevisionMovesOnlyWhenTheSelectionChanges() throws {
        let (store, suite) = try isolatedStore()
        defer { UserDefaults().removePersistentDomain(forName: suite) }
        let start = store.selectionRevision
        store.recordPick("a", from: .threads)
        store.recordPick("a", from: .threads)
        XCTAssertEqual(store.selectionRevision, start + 1)
        store.recordPick(nil, from: .inbox)
        XCTAssertEqual(store.selectionRevision, start + 2)
        store.recordPick("b", from: .library)
        XCTAssertEqual(store.selectionRevision, start + 2, "a Library pick is not a shared selection")
    }

    func testLibrarySelectionComesFromTheSharedStoreNotTheActiveMachine() throws {
        let (store, suite) = try isolatedStore()
        defer { UserDefaults().removePersistentDomain(forName: suite) }
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, fleetUI: store)
        let shared = LibrarySharedSelection(workspace: workspace)
        XCTAssertNil(shared.id, "All machines: Library falls back to its own last machine")
        store.recordPick("studio", from: .threads)
        XCTAssertEqual(LibrarySharedSelection(workspace: workspace).id, "studio")
        XCTAssertEqual(LibrarySharedSelection(workspace: workspace).revision, store.selectionRevision)
    }

    func testPersistedLibraryMachineWinsAtLaunchUnderAllMachines() {
        let model = LibraryTabModel(store: MemoryLibraryStore("nas"))
        let machines = [machine("studio"), machine("nas")]
        XCTAssertEqual(model.activeMachine(in: machines, sharedID: nil, revision: 0)?.id, "nas")
    }

    // RN takes the first machine of the list the sheet shows: Needs you before plain online (LibraryTabScreen.tsx:162-182).
    func testWithNoChoiceLibraryOpensTheFirstMachineInSheetOrder() {
        let model = LibraryTabModel(store: MemoryLibraryStore(nil))
        let machines = [
            MachineSummary(id: "alpha", name: "Alpha", transportLabel: "Direct LAN", status: .online, activeThreadCount: 0),
            MachineSummary(id: "zeta", name: "Zeta", transportLabel: "Direct LAN", status: .online, activeThreadCount: 0),
        ]
        let waiting = ThreadSummary(id: "t", title: "t", projectName: "p", machineName: "zeta", previewText: "",
                                    runState: .needsApproval, unreadCount: 0, isPinned: false, machineID: "zeta")
        XCTAssertEqual(model.activeMachine(in: machines, sharedID: nil, revision: 0, threads: [waiting])?.id, "zeta")
    }

    func testALibraryPickDoesNotComeBackWhenTheSharedSelectionReturns() {
        let model = LibraryTabModel(store: MemoryLibraryStore(nil))
        let machines = [machine("a"), machine("b"), machine("nas")]
        model.chooseMachine("nas", sharedID: "a", revision: 1)
        XCTAssertEqual(model.activeMachine(in: machines, sharedID: "a", revision: 1)?.id, "nas")
        XCTAssertEqual(model.activeMachine(in: machines, sharedID: "b", revision: 2)?.id, "b")
        XCTAssertEqual(model.activeMachine(in: machines, sharedID: "a", revision: 3)?.id, "a",
                       "A -> B -> A is a new shared selection; the old Library pick stays gone")
    }
}
