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
}
