import XCTest
@testable import GoatMobileiOSCore

/// P15B-06, RN `PullRequestRoutingSettings.tsx` and `pullRequestRoutingPermissions.ts`: the routing choice is a device
/// preference per environment, keyed by its saved endpoints (a changed address revokes it), forgotten on removal, and the
/// Environments sheet shows the section whenever an environment is paired.
@MainActor
final class PullRequestRoutingStoreTests: XCTestCase {
    private var suite = ""
    private var defaults: UserDefaults!

    override func setUp() {
        super.setUp()
        suite = "routing-tests-\(UUID().uuidString)"
        defaults = UserDefaults(suiteName: suite)
    }

    override func tearDown() {
        defaults.removePersistentDomain(forName: suite)
        super.tearDown()
    }

    private static func machine(_ id: String, address: String = "192.168.1.4:47021", route: ConnectionRouteKind? = .directLAN) -> MachineSummary {
        MachineSummary(id: id, name: id, transportLabel: "LAN", status: .online, activeThreadCount: 0, routeKind: route, hostAddress: address)
    }

    func testAChoicePersistsPerEnvironmentAndAChangedAddressRevokesIt() async throws {
        var machines = [Self.machine("mac-studio"), Self.machine("cc-linux-01", address: "100.64.0.9:47021", route: .tailscaleDirect)]
        let store = DevicePullRequestRoutingStore(defaults: defaults) { machines }
        let first = try await store.load()
        XCTAssertEqual(first.map(\.permission), [.off, .off])
        XCTAssertEqual(first.first?.subtitle, "192.168.1.4:47021")
        try await store.save(environmentID: "mac-studio", permission: .read)

        let reopened = DevicePullRequestRoutingStore(defaults: defaults) { machines }
        let again = try await reopened.load()
        XCTAssertEqual(again.map(\.permission), [.read, .off], "the choice outlives the store")

        machines[0] = Self.machine("mac-studio", address: "192.168.1.99:47021")
        let moved = try await reopened.load()
        XCTAssertEqual(moved.first?.permission, .off, "a changed address revokes the trust")
    }

    func testAMachineWithoutAnAddressCannotBeTrustedAndRemovalForgets() async throws {
        let store = DevicePullRequestRoutingStore(defaults: defaults) {
            [Self.machine("relay", address: "", route: .penRelay), Self.machine("bare", address: "", route: nil)]
        }
        let rows = try await store.load()
        XCTAssertEqual(rows.map(\.canSave), [true, false], "a relay is keyed by its id; no endpoint at all cannot be trusted")
        XCTAssertEqual(rows.last?.subtitle, "Saved environment")
        try await store.save(environmentID: "relay", permission: .readWrite)
        store.forget(environmentID: "relay")
        let after = try await store.load()
        XCTAssertEqual(after.first?.permission, .off)
    }

    func testTheEnvironmentsSheetShowsRoutingWhenAMachineIsPaired() async throws {
        let machines = [Self.machine("mac-studio")]
        let store = DevicePullRequestRoutingStore(defaults: defaults) { machines }
        let empty = ConnectionsSheetModel(client: NoMachines(), routing: store, onAdd: {})
        await empty.load()
        XCTAssertNil(empty.pullRequestRouting)

        let model = ConnectionsSheetModel(client: NoMachines(), routing: store, onAdd: {})
        model.adopt(machines)
        await model.refreshRouting()
        let section = try XCTUnwrap(model.pullRequestRouting)
        XCTAssertEqual(section.title, "Pull request routing")
        XCTAssertEqual(section.rows.map(\.id), ["mac-studio"])
        model.toggleRouting("mac-studio")
        await model.selectRouting(environmentID: "mac-studio", permission: .read)
        XCTAssertEqual(model.pullRequestRouting?.rows.first?.valueLabel, "Read PRs")
        let persisted = try await store.load()
        XCTAssertEqual(persisted.first?.permission, .read)
    }

    private final class NoMachines: SettingsMachinesClienting {
        func loadMachines() async throws -> [SettingsMachineRecord] { [] }
        func removeMachine(id: String) async throws {}
        func reconnectMachine(id: String) async throws -> SettingsMachineRecord { SettingsMachineRecord(id: id, label: id, status: .online) }
    }
}
