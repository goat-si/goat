import XCTest
@testable import GoatMobileiOSCore

/// RN `deriveHomeEmptyState` and the list-empty variants (`home-empty-state.ts`, `HomeScreen.tsx:960-1005`).
final class ThreadsEmptyStateTests: XCTestCase {
    private func machine(_ status: MachineConnectionStatus) -> MachineSummary {
        MachineSummary(id: "m", name: "m", transportLabel: "Direct LAN", status: status, activeThreadCount: 0)
    }

    private func loaded(_ machines: [MachineSummary]) -> WorkspaceLoadState {
        .loaded(WorkspaceSnapshot(accountInitials: "G", activeMachine: machines.first, machines: machines,
                                  bots: [], threads: [], inboxItems: [], librarySections: []))
    }

    func testEachRNEmptyState() {
        XCTAssertEqual(ThreadsEmptyState.derive(loadState: .loading).title, "Loading environments")
        XCTAssertTrue(ThreadsEmptyState.derive(loadState: .idle).showsSkeleton)
        let hub = ThreadsEmptyState.derive(loadState: loaded([]))
        XCTAssertEqual([hub.title, hub.actionTitle], ["Pair your computer", "Scan QR code"])
        XCTAssertTrue(hub.detail.contains("your own Mac, Windows, or Linux computer"))
        let offline = ThreadsEmptyState.derive(loadState: .failed("Host unreachable"))
        XCTAssertEqual([offline.title, offline.detail, offline.actionTitle], ["Environment unavailable", "Host unreachable", "Retry"])
        let blank = ThreadsEmptyState.derive(loadState: .failed("  "))
        XCTAssertEqual(blank.detail, "The saved environment is offline. Check the URL or start the environment, then retry.")
        let connecting = ThreadsEmptyState.derive(loadState: loaded([machine(.connecting)]))
        XCTAssertEqual(connecting.title, "Connecting to environment")
        XCTAssertNil(connecting.action)
        let ready = ThreadsEmptyState.derive(loadState: loaded([machine(.online)]))
        XCTAssertEqual([ready.title, ready.actionTitle], ["No threads yet", "New thread"])
        XCTAssertEqual(ThreadsEmptyState.derive(loadState: loaded([machine(.offline)])).actionTitle, "Retry")
        let unsupported = ThreadsEmptyState.derive(loadState: loaded([machine(.online)]), clientUnsupported: true)
        XCTAssertEqual([unsupported.title, unsupported.actionTitle], ["Client not supported", "Change hub"])
    }

    func testListEmptyPicksSearchThenProjectThenMachine() {
        let pending = ThreadsListEmptyState.derive(query: "fix", searchPending: true, searchFailed: false, projectTitle: "goat", machineLabel: "m")
        XCTAssertEqual(pending?.title, "Searching thread messages…")
        let failed = ThreadsListEmptyState.derive(query: "fix", searchPending: false, searchFailed: true, projectTitle: nil, machineLabel: nil)
        XCTAssertEqual(failed?.title, "Search failed")
        let none = ThreadsListEmptyState.derive(query: "fix", searchPending: false, searchFailed: false, projectTitle: nil, machineLabel: nil)
        XCTAssertEqual([none?.title, none?.detail], ["No results", "No threads matching \"fix\"."])
        let project = ThreadsListEmptyState.derive(query: "", searchPending: false, searchFailed: false, projectTitle: "goat", machineLabel: "m")
        XCTAssertEqual(project?.title, "No threads in goat")
        let machine = ThreadsListEmptyState.derive(query: "", searchPending: false, searchFailed: false, projectTitle: nil, machineLabel: "mac-studio")
        XCTAssertEqual([machine?.title, machine?.detail], ["No threads in mac-studio", "Choose another environment or create a new task."])
        let yet = ThreadsListEmptyState.derive(query: "", searchPending: false, searchFailed: false, projectTitle: nil, machineLabel: nil)
        XCTAssertEqual(yet?.offersNewThread, true)
    }

    /// R7-08: a failed search page leaves only the "Load failed · Retry" footer (RN `HomeScreen.tsx:947-948`); a
    /// failed browse page still reads "No threads yet" above it.
    func testAFailedSearchPageShowsNoEmptyMessage() {
        let search = ThreadsListEmptyState.derive(query: "fix", pagingFailed: true, searchPending: false, searchFailed: false,
                                                  projectTitle: nil, machineLabel: nil)
        XCTAssertNil(search)
        let browse = ThreadsListEmptyState.derive(query: "", pagingFailed: true, searchPending: false, searchFailed: false,
                                                  projectTitle: nil, machineLabel: nil)
        XCTAssertEqual(browse?.title, "No threads yet")
    }
}
