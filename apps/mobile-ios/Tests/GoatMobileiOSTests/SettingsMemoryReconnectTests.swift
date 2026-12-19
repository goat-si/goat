import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory reconnect")
@MainActor
struct SettingsMemoryReconnectTests {
    @Test func disconnectRetainsSnapshotAndReconnectReloads() async throws {
        let client = PreviewGoatCoreClient()
        let online = SettingsMachineRecord(id: "synthetic-selected-tunnel", label: "Test hub", status: .online)
        try client.setPreviewLegacyMemoryAccess(
            environmentID: online.id,
            snapshot: .init(authenticated: true, permissions: ["memory:read", "memory:write"], proxiedByHub: false, isGoat2Pen: true)
        )
        let offline = SettingsMachineRecord(id: online.id, label: online.label, status: .offline)
        let model = SettingsMemoryRouteViewModel(params: ["environmentId": online.id], machines: [online], client: client)
        await model.load()
        #expect(model.state == .connected && model.snapshot != nil)
        await model.updateMachines([offline])
        #expect(model.state == .offline && model.snapshot != nil && !model.showsTabs)
        #expect(!model.showsOfflineConnectionActions)
        await model.updateMachines([online])
        #expect(model.state == .connected && model.snapshot != nil)
        model.stop()
        let unknownOffline = SettingsMemoryRouteViewModel(params: ["environmentId": offline.id], machines: [offline], client: client)
        #expect(unknownOffline.showsOfflineConnectionActions)
    }
}
