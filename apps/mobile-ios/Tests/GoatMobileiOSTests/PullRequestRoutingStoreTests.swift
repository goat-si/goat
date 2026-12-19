import XCTest
@testable import GoatMobileiOSCore

/// P15B-06, RN `PullRequestRoutingSettings.tsx` and `pullRequestRoutingPermissions.ts`: the routing choice is a device
/// preference per environment, keyed by its saved endpoints (a changed address revokes it), forgotten on removal, and the
/// Environments sheet shows the section whenever an environment is paired.
@MainActor
final class PullRequestRoutingStoreTests: XCTestCase {
    private let suite = "routing-tests-\(UUID().uuidString)"
    private lazy var defaults: UserDefaults = UserDefaults(suiteName: suite)!

    override func tearDown() async throws {
        defaults.removePersistentDomain(forName: suite)
        try await super.tearDown()
    }

    /// The paired machines a store reads; tests change them between loads.
    @MainActor
    private final class Machines {
        var list: [MachineSummary]
        init(_ list: [MachineSummary]) { self.list = list }
    }

    private static func machine(_ id: String, address: String = "192.168.1.4:47021", route: ConnectionRouteKind? = .directLAN) -> MachineSummary {
        MachineSummary(id: id, name: id, transportLabel: "LAN", status: .online, activeThreadCount: 0, routeKind: route, hostAddress: address)
    }

    func testAChoicePersistsPerEnvironmentAndAChangedAddressRevokesIt() async throws {
        let machines = Machines([Self.machine("mac-studio"), Self.machine("cc-linux-01", address: "100.64.0.9:47021", route: .tailscaleDirect)])
        let store = DevicePullRequestRoutingStore(defaults: defaults) { machines.list }
        let first = try await store.load()
        XCTAssertEqual(first.map(\.permission), [.off, .off])
        XCTAssertEqual(first.first?.subtitle, "192.168.1.4:47021")
        try await store.save(environmentID: "mac-studio", permission: .read)

        let reopened = DevicePullRequestRoutingStore(defaults: defaults) { machines.list }
        let again = try await reopened.load()
        XCTAssertEqual(again.map(\.permission), [.read, .off], "the choice outlives the store")

        machines.list[0] = Self.machine("mac-studio", address: "192.168.1.99:47021")
        let moved = try await reopened.load()
        XCTAssertEqual(moved.first?.permission, .off, "a changed address revokes the trust")

        machines.list[0] = Self.machine("mac-studio")
        let back = try await reopened.load()
        XCTAssertEqual(back.first?.permission, .off, "returning to the old address does not bring the trust back")
    }

    /// A save trusts the endpoint the row showed; if the address moved since, it refuses.
    func testASaveForAnAddressThatMovedSinceTheRowLoadedIsRefused() async throws {
        let machines = Machines([Self.machine("mac-studio")])
        let store = DevicePullRequestRoutingStore(defaults: defaults) { machines.list }
        _ = try await store.load()
        machines.list[0] = Self.machine("mac-studio", address: "10.0.0.7:47021")
        do {
            try await store.save(environmentID: "mac-studio", permission: .readWrite)
            XCTFail("the save must not trust an address the row never showed")
        } catch {}
        let rows = try await store.load()
        XCTAssertEqual(rows.first?.permission, .off)
    }

    /// A machine removed elsewhere (Settings detail) leaves the list; its trust goes with it.
    func testAMachineRemovedElsewhereLosesItsTrust() async throws {
        let machines = Machines([Self.machine("mac-studio"), Self.machine("cc-linux-01", address: "100.64.0.9:47021")])
        let store = DevicePullRequestRoutingStore(defaults: defaults) { machines.list }
        _ = try await store.load()
        try await store.save(environmentID: "mac-studio", permission: .read)
        machines.list.removeFirst()
        _ = try await store.load()
        machines.list.insert(Self.machine("mac-studio"), at: 0)
        let rows = try await store.load()
        XCTAssertEqual(rows.first?.permission, .off, "pairing it again starts untrusted")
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
        let empty = ConnectionsSheetModel(client: NoMachines(), routing: store, showsRouting: true, onAdd: {})
        await empty.load()
        XCTAssertNil(empty.pullRequestRouting)

        let model = ConnectionsSheetModel(client: NoMachines(), routing: store, showsRouting: true, onAdd: {})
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

    @MainActor
    private final class OptionalMachines {
        var list: [MachineSummary]?
        init(_ list: [MachineSummary]?) { self.list = list }
    }

    /// Removing the last paired environment (empty loaded list) revokes stored trust so re-pairing starts untrusted,
    /// while an unloaded workspace (`nil`) preserves stored trust.
    func testRemovingLastEnvironmentRevokesTrustWhileUnloadedSnapshotPreservesIt() async throws {
        let loaded = OptionalMachines([Self.machine("mac-studio")])
        let store = DevicePullRequestRoutingStore(defaults: defaults, loadedMachines: { loaded.list })
        _ = try await store.load()
        try await store.save(environmentID: "mac-studio", permission: .readWrite)

        // An unloaded snapshot (nil) must not wipe stored trust.
        loaded.list = nil
        let unloaded = try await store.load()
        XCTAssertTrue(unloaded.isEmpty)
        loaded.list = [Self.machine("mac-studio")]
        let stillTrusted = try await store.load()
        XCTAssertEqual(stillTrusted.first?.permission, .readWrite, "an unloaded workspace revokes nothing")

        // Removing the last environment yields a loaded empty list and revokes trust.
        loaded.list = []
        let empty = try await store.load()
        XCTAssertTrue(empty.isEmpty)

        // Re-pairing the same environment with the same address starts untrusted.
        loaded.list = [Self.machine("mac-studio")]
        let repaired = try await store.load()
        XCTAssertEqual(repaired.first?.permission, .off, "removing the last environment revokes stored trust")
    }

    /// Removing a machine in Settings > Machine Detail forgets trust immediately, so removing and re-pairing
    /// between routing store loads never preserves stale trust.
    func testRemovingMachineInSettingsDetailRevokesTrustBeforeNextLoad() async throws {
        let machines = Machines([Self.machine("mac-studio"), Self.machine("cc-linux-01", address: "100.64.0.9:47021")])
        let store = DevicePullRequestRoutingStore(defaults: defaults) { machines.list }
        _ = try await store.load()
        try await store.save(environmentID: "mac-studio", permission: .readWrite)

        let suiteDefaults = defaults
        let fakeClient = RemovingMachines(machines.list.map(SettingsMachineRecord.init(summary:)))
        let detail = SettingsMachineDetailViewModel(
            environmentID: "mac-studio",
            client: fakeClient,
            onRemoved: { DevicePullRequestRoutingStore.forget(environmentID: $0, defaults: suiteDefaults) }
        )
        await detail.load()
        detail.requestRemove()
        await detail.confirmRemove()
        XCTAssertEqual(fakeClient.removedIDs, ["mac-studio"])

        // Even if mac-studio is re-paired with the exact same address before any routing store load runs,
        // trust must already have been forgotten.
        let reloaded = try await store.load()
        XCTAssertEqual(reloaded.first?.permission, .off, "remove + re-pair between loads must start untrusted")
    }

    /// When the Environments sheet observes a loaded empty list (last environment removed elsewhere),
    /// refreshRouting() still reconciles the store and revokes trust.
    func testEnvironmentsSheetRefreshReconcilesLastEnvironmentRemoval() async throws {
        let machines = Machines([Self.machine("mac-studio")])
        let store = DevicePullRequestRoutingStore(defaults: defaults) { machines.list }
        _ = try await store.load()
        try await store.save(environmentID: "mac-studio", permission: .read)

        let sheet = ConnectionsSheetModel(client: NoMachines(), routing: store, showsRouting: true, onAdd: {})
        machines.list = []
        await sheet.load()
        XCTAssertNil(sheet.pullRequestRouting)

        machines.list = [Self.machine("mac-studio")]
        let after = try await store.load()
        XCTAssertEqual(after.first?.permission, .off, "sheet refresh on loaded-empty reconciles and revokes trust")
    }

    /// The Pull request routing section stays unmounted for unbacked clients (`showsSection == false`)
    /// and mounts for clients that support verified PR routing (`PreviewGoatCoreClient`, and live clients
    /// once M3-INT attaches PR V2 + host identity RPCs).
    func testTheSectionMountsOnlyForClientsWithVerifiedPullRequestRouting() async {
        XCTAssertFalse(PullRequestRoutingSwitch.showsSection)
        XCTAssertTrue(PullRequestRoutingSwitch.showsSection(for: PreviewGoatCoreClient()))
        XCTAssertFalse(PullRequestRoutingSwitch.showsSection(for: UnconfiguredGoatCoreClient()))

        let store = DevicePullRequestRoutingStore(defaults: defaults) { [Self.machine("mac-studio")] }
        let unbacked = ConnectionsSheetModel(
            client: NoMachines(),
            routing: store,
            showsRouting: PullRequestRoutingSwitch.showsSection(for: UnconfiguredGoatCoreClient()),
            onAdd: {}
        )
        unbacked.adopt([Self.machine("mac-studio")])
        await unbacked.refreshRouting()
        XCTAssertNil(unbacked.pullRequestRouting)

        let preview = ConnectionsSheetModel(
            client: NoMachines(),
            routing: store,
            showsRouting: PullRequestRoutingSwitch.showsSection(for: PreviewGoatCoreClient()),
            onAdd: {}
        )
        preview.adopt([Self.machine("mac-studio")])
        await preview.refreshRouting()
        XCTAssertEqual(preview.pullRequestRouting?.title, "Pull request routing")
        XCTAssertEqual(preview.pullRequestRouting?.rows.map(\.id), ["mac-studio"])
    }

    private final class RemovingMachines: SettingsMachinesClienting {
        var records: [SettingsMachineRecord]
        var removedIDs: [String] = []
        init(_ records: [SettingsMachineRecord]) { self.records = records }
        func loadMachines() async throws -> [SettingsMachineRecord] { records }
        func removeMachine(id: String) async throws {
            removedIDs.append(id)
            records.removeAll { $0.id == id }
        }
        func reconnectMachine(id: String) async throws -> SettingsMachineRecord { SettingsMachineRecord(id: id, label: id, status: .online) }
    }

    private final class NoMachines: SettingsMachinesClienting {
        func loadMachines() async throws -> [SettingsMachineRecord] { [] }
        func removeMachine(id: String) async throws {}
        func reconnectMachine(id: String) async throws -> SettingsMachineRecord { SettingsMachineRecord(id: id, label: id, status: .online) }
    }
}
