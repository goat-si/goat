import XCTest
@testable import GoatMobileiOSCore

/// RN `Connections` (`Stack.tsx:1070-1083`, `ConnectionsRouteScreen.tsx`, `LocalEnvironmentList.tsx`,
/// `ConnectionEnvironmentRow.tsx`, remove confirm `use-remote-environment-registry.ts:205-245`).
@MainActor
final class ConnectionsSheetTests: XCTestCase {
    private struct Failure: LocalizedError { var errorDescription: String? { "Host unreachable" } }

    private final class SpyMachines: SettingsMachinesClienting {
        var records: [SettingsMachineRecord]
        var loadFails = false
        var removeFails = false
        var reconnectFails = false
        private(set) var loads = 0
        private(set) var removed: [String] = []
        private(set) var reconnected: [String] = []

        init(_ records: [SettingsMachineRecord]) { self.records = records }

        func loadMachines() async throws -> [SettingsMachineRecord] {
            loads += 1
            if loadFails { throw Failure() }
            return records
        }

        func removeMachine(id: String) async throws {
            if removeFails { throw Failure() }
            removed.append(id)
            records.removeAll { $0.id == id }
        }

        func reconnectMachine(id: String) async throws -> SettingsMachineRecord {
            if reconnectFails { throw Failure() }
            reconnected.append(id)
            return SettingsMachineRecord(id: id, label: id, status: .online)
        }
    }

    private static let two = [
        SettingsMachineRecord(id: "mac-studio", label: "mac-studio", hostAddress: "192.168.1.4:47021", status: .online),
        SettingsMachineRecord(id: "cc-linux-01", label: "cc-linux-01", status: .offline),
    ]

    private func loaded(_ spy: SpyMachines, onAdd: @escaping @MainActor () -> Void = {}) async -> ConnectionsSheetModel {
        let model = ConnectionsSheetModel(client: spy, onAdd: onAdd)
        await model.load()
        return model
    }

    func testEmptyListShowsRNCopyAndConnectHub() async {
        let model = await loaded(SpyMachines([]))
        XCTAssertTrue(model.showsEmpty)
        XCTAssertEqual(ConnectionsSheetModel.emptyLines, ["No environments connected yet.", "Tap + to pair a machine."])
        XCTAssertEqual(model.addTitle, "Connect hub")
        let some = await loaded(SpyMachines(Self.two))
        XCTAssertFalse(some.showsEmpty)
        XCTAssertEqual(some.addTitle, "Change hub")
        XCTAssertEqual(some.records.map(\.id), ["mac-studio", "cc-linux-01"])
    }

    func testAFailedLoadShowsTheErrorNotTheEmptyCardAndRetries() async {
        let spy = SpyMachines(Self.two)
        spy.loadFails = true
        let model = await loaded(spy)
        XCTAssertEqual(model.phase, .failed("Host unreachable"))
        XCTAssertFalse(model.showsEmpty)
        spy.loadFails = false
        await model.load()
        XCTAssertEqual(model.phase, .loaded)
        XCTAssertEqual(model.records.count, 2)
    }

    func testOneRowExpandedAtATime() async {
        let model = await loaded(SpyMachines(Self.two))
        model.toggle("mac-studio")
        XCTAssertEqual(model.expandedID, "mac-studio")
        model.toggle("cc-linux-01")
        XCTAssertEqual(model.expandedID, "cc-linux-01")
        model.toggle("cc-linux-01")
        XCTAssertNil(model.expandedID)
    }

    func testReconnectReplacesTheRowOrShowsTheError() async {
        let spy = SpyMachines(Self.two)
        let model = await loaded(spy)
        await model.reconnect("cc-linux-01")
        XCTAssertEqual(spy.reconnected, ["cc-linux-01"])
        XCTAssertEqual(model.records.last?.status, .online)
        spy.reconnectFails = true
        await model.reconnect("mac-studio")
        XCTAssertEqual(model.actionError, "Host unreachable")
        model.dismissError()
        XCTAssertNil(model.actionError)
    }

    func testRemoveAsksFirstAndCancelNeverRemoves() async {
        let spy = SpyMachines(Self.two)
        let model = await loaded(spy)
        model.requestRemove("mac-studio")
        XCTAssertEqual(model.removePrompt?.title, "Remove from this device?")
        // RN's first sentence; "Switch it off instead" waits for the enable switch this sheet cannot offer yet.
        XCTAssertEqual(model.removePrompt?.message, "Forget mac-studio and its cached threads on this device.")
        XCTAssertEqual(spy.removed, [])
        model.cancelRemove()
        XCTAssertNil(model.removePrompt)
        XCTAssertEqual(spy.removed, [])
    }

    func testConfirmRemoveDropsTheRowWithoutASecondLoad() async {
        let spy = SpyMachines(Self.two)
        let model = await loaded(spy)
        model.toggle("mac-studio")
        model.requestRemove("mac-studio")
        await model.confirmRemove()
        XCTAssertEqual(spy.removed, ["mac-studio"])
        XCTAssertEqual(model.records.map(\.id), ["cc-linux-01"])
        XCTAssertNil(model.expandedID)
        XCTAssertNil(model.removePrompt)
        XCTAssertEqual(spy.loads, 1, "the removal never loads the workspace again")
    }

    func testAFailedRemoveKeepsTheRowAndShowsTheError() async {
        let spy = SpyMachines(Self.two)
        spy.removeFails = true
        let model = await loaded(spy)
        model.toggle("mac-studio")
        model.requestRemove("mac-studio")
        await model.confirmRemove()
        XCTAssertEqual(model.records.count, 2)
        XCTAssertEqual(model.expandedID, "mac-studio")
        XCTAssertEqual(model.actionError, "Host unreachable")
    }

    /// The sheet follows the workspace: a machine paired through + appears, a status change shows, and an open row
    /// closes when its machine leaves.
    func testTheSheetFollowsTheWorkspaceMachines() async {
        let model = await loaded(SpyMachines([]))
        XCTAssertTrue(model.showsEmpty)
        let paired = MachineSummary(id: "mac-studio", name: "mac-studio", transportLabel: "LAN", status: .connecting, activeThreadCount: 0)
        model.adopt([paired])
        XCTAssertEqual(model.records.map(\.id), ["mac-studio"])
        XCTAssertEqual(model.addTitle, "Change hub")
        model.toggle("mac-studio")
        model.adopt([MachineSummary(id: "mac-studio", name: "mac-studio", transportLabel: "LAN", status: .online, activeThreadCount: 0)])
        XCTAssertEqual(model.records.first?.status, .online)
        XCTAssertEqual(model.expandedID, "mac-studio", "an open row stays open while its machine is listed")
        model.adopt([])
        XCTAssertNil(model.expandedID)
        XCTAssertTrue(model.showsEmpty)
    }

    func testTheSheetStartsFromTheWorkspaceSnapshotWithoutLoading() async throws {
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { _ in })
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator)
        await workspace.refresh()
        let machines = try XCTUnwrap(workspace.snapshot?.machines)
        let model = GoatAppDestinations.connectionsModel(workspace: workspace)
        XCTAssertEqual(model.phase, .loaded)
        XCTAssertEqual(model.records.map(\.id), machines.map(\.id))
    }

    /// A removal refreshes the workspace, so the machine does not come back when the sheet opens again.
    func testARemovedMachineStaysGoneWhenTheSheetOpensAgain() async throws {
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { _ in })
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator)
        await workspace.refresh()
        let removed = try XCTUnwrap(workspace.snapshot?.machines.last?.id)
        let sheet = GoatAppDestinations.connectionsModel(workspace: workspace)
        sheet.requestRemove(removed)
        await sheet.confirmRemove()
        XCTAssertFalse(sheet.records.contains { $0.id == removed })
        let reopened = GoatAppDestinations.connectionsModel(workspace: workspace)
        XCTAssertFalse(reopened.records.contains { $0.id == removed })
    }

    func testTheLinkOpensTheSheetAndPlusOpensPairAMachineOverIt() throws {
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { route in
            XCTFail("Unregistered route \(route.name.rawValue)")
        })
        navigator.linkSchemes = ["goat2"]
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator)
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)
        XCTAssertTrue(navigator.open(url: try XCTUnwrap(URL(string: "goat2://connections"))))
        XCTAssertEqual(navigator.presentations.map(\.root.name), [.connections])
        XCTAssertEqual(GoatRouteName.connections.presentation, .formSheet(detents: [.fraction(0.55), .fraction(0.7)], grabberVisible: true))
        GoatAppDestinations.connectionsModel(workspace: workspace).add()
        XCTAssertEqual(navigator.presentations.map(\.root.name), [.connections, .connectionsNew])
        // RN goes back from ConnectionsNew to the Environments sheet after Done or a hub finish
        // (leaveSettingsPage, settings-navigation.ts:125-136) and when the pairing sheet is closed.
        navigator.leavePairing()
        XCTAssertEqual(navigator.presentations.map(\.root.name), [.connections], "Done returns to Environments")
        GoatAppDestinations.connectionsModel(workspace: workspace).add()
        navigator.goBack()
        XCTAssertEqual(navigator.presentations.map(\.root.name), [.connections], "closing returns to Environments")
    }

    /// HIG 44 pt: the + gets a 44 pt target; Reconnect and Remove keep RN's 42 pt look
    /// (ConnectionEnvironmentRow.tsx:333-351) with the target extended to 44 pt.
    func testTapTargetsAreAtLeast44Points() {
        XCTAssertGreaterThanOrEqual(ConnectionsSheetLayout.addTarget, GoatTokens.Layout.minTouchTarget)
        XCTAssertEqual(ConnectionsSheetLayout.actionSize, 42)
        XCTAssertGreaterThanOrEqual(ConnectionsSheetLayout.actionSize + 2 * ConnectionsSheetLayout.actionTargetOutset, GoatTokens.Layout.minTouchTarget)
    }

    /// Keeper walk after #6725: a pairing changed the pairing page's Paired machines list, but the Environments sheet
    /// opened afterwards still showed the old machines, because the workspace refreshed only on Done. Every change of the
    /// paired machines now refreshes the workspace, so both lists agree without a reopen.
    func testAPairingShowsInTheEnvironmentsSheetFromTheSameWorkspace() async throws {
        let navigator = GoatNavigator(registry: GoatDestinationRegistry(), effects: .none, onUnregisteredRoute: { _ in })
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview, navigator: navigator)
        await workspace.refresh()
        let pairing = GoatAppDestinations.pairingModel(for: AddEnvironmentRoute(), presentation: .formSheet, workspace: workspace)
        await pairing.load()
        pairing.penLinkChanged("goat2://pair?pen=" + String(repeating: "B", count: 40))
        await pairing.activePenTask?.value
        let onPairingPage = Set(pairing.pairedMachines.compactMap(\.environmentId))
        XCTAssertTrue(onPairingPage.contains { $0.hasPrefix("paired-link") }, "the pairing page lists the new machine")
        let sheet = GoatAppDestinations.connectionsModel(workspace: workspace)
        XCTAssertEqual(Set(sheet.records.map(\.id)), onPairingPage)
    }

    /// P15B-08, RN `ConnectionStatusDot.tsx`: connected online, connecting attention, offline and error danger; the
    /// machine symbol falls back to `server.rack` "Server" without a server config (`contracts/src/server.ts:615-622`).
    func testStatusDotTonesAndMachineSymbolFollowRN() {
        XCTAssertEqual(ConnectionsSheetRow.dotTone(.online), .online)
        XCTAssertEqual(ConnectionsSheetRow.dotTone(.degraded), .online)
        XCTAssertEqual(ConnectionsSheetRow.dotTone(.connecting), .attention)
        XCTAssertEqual(ConnectionsSheetRow.dotTone(.offline), .danger)
        XCTAssertEqual(ConnectionsSheetRow.dotTone(.authExpired), .danger)
        XCTAssertEqual(ConnectionsSheetLayout.machineSymbol, "server.rack")
        XCTAssertEqual(ConnectionsSheetLayout.machineSymbolLabel, "Server")
    }

    /// P16N-05, RN `ConnectionStatusDot.tsx:50-75` at size 8 (`ConnectionEnvironmentRow.tsx:136-145`): an 8 pt dot in a
    /// 16 pt box, with a 12 pt halo behind it only while the machine is connecting (`isRetrying`, :102-105).
    func testAConnectingDotHasRNsHalo() {
        XCTAssertTrue(ConnectionsSheetRow.showsHalo(.connecting))
        for status: MachineConnectionStatus in [.online, .degraded, .offline, .authExpired] {
            XCTAssertFalse(ConnectionsSheetRow.showsHalo(status), "\(status)")
        }
        XCTAssertEqual(ConnectionsSheetLayout.dotSize, 8)
        XCTAssertEqual(ConnectionsSheetLayout.haloSize, 12)
        XCTAssertEqual(ConnectionsSheetLayout.dotBox, 16)
    }
}
