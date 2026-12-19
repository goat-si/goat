import XCTest
@testable import GoatMobileiOSCore

/// Trunk wiring of #6632 (host paging) with #6623 (Machines sheet pick): the host page request carries the machine
/// picked in the Machines sheet, and the paged list changes with the pick (RN usePagedThreadList.ts environmentId).
@MainActor
final class TrunkThreadsPagingFleetTests: XCTestCase {
    private typealias F = ThreadListFixtures

    private func isolatedDefaults() throws -> UserDefaults {
        let suite = "trunk.paging.fleet.\(UUID().uuidString)"
        addTeardownBlock { UserDefaults().removePersistentDomain(forName: suite) }
        return try XCTUnwrap(UserDefaults(suiteName: suite))
    }

    func testASheetPickScopesTheHostPageAndChangesTheList() async throws {
        let rows = [F.thread("a", machine: "studio"), F.thread("b", machine: "mbp")]
        let host = ThreadsHostDouble { query in
            let items = rows.filter { query.machineID == nil || $0.machineID == query.machineID }
            return ThreadPageResult(items: items, nextCursor: nil, hasMore: false, totalCount: items.count)
        }
        let store = FleetUIStore(defaults: try isolatedDefaults())
        let vm = ThreadsViewModel(
            preferences: ThreadListPreferencesStore(defaults: try isolatedDefaults()),
            tabFilter: ThreadsTabFilterStore()
        )
        vm.fleetUI = store

        await vm.loadPage(fetch: host.fetch)
        XCTAssertEqual(Set(vm.listedThreads(snapshot: nil).map(\.id)), ["a", "b"])
        XCTAssertNil(host.queries.last?.machineID)

        // What the Machines sheet does for a pick on Threads (WorkspaceShellView onSelectMachine).
        store.recordPick("mbp", from: .threads)
        XCTAssertEqual(vm.pagerScope.machineID, "mbp", "the host scope follows the shared pick")
        XCTAssertEqual(vm.listedThreads(snapshot: nil), [], "the old machine's page is stale until the new one arrives")
        await vm.loadPage(fetch: host.fetch)
        XCTAssertEqual(host.queries.last?.machineID, "mbp")
        XCTAssertEqual(vm.listedThreads(snapshot: nil).map(\.id), ["b"])

        store.recordPick(nil, from: .threads)
        await vm.loadPage(fetch: host.fetch)
        XCTAssertNil(host.queries.last?.machineID)
        XCTAssertEqual(Set(vm.listedThreads(snapshot: nil).map(\.id)), ["a", "b"])
    }
}
