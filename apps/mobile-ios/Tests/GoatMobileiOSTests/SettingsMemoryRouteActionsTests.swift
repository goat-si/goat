import Testing
@testable import GoatMobileiOSCore

@Suite("Settings Memory route actions")
@MainActor
struct SettingsMemoryRouteActionsTests {
    @Test func offlineActionsOnlyExposeOpenableDestinations() {
        let actions = SettingsMemoryRouteActions.offline(environmentID: "machine-1") { $0 == .settingsEnvironmentDetail }
        #expect(actions.map(\.request) == [SettingsRouteRequest(.settingsEnvironmentDetail, params: ["environmentId": "machine-1"])])
        let none = SettingsMemoryRouteActions.offline(environmentID: "machine-1") { _ in false }
        #expect(none.isEmpty)
        let noTarget = SettingsMemoryRouteActions.offline(environmentID: nil) { _ in true }
        #expect(noTarget.map(\.request) == [SettingsRouteRequest(.settingsEnvironments)])
    }
    @Test func chooserRequestKeepsSelectedTarget() {
        #expect(SettingsMemoryRouteActions.openMemory(environmentID: "machine-1") ==
            SettingsRouteRequest(.settingsMemory, params: ["environmentId": "machine-1"]))
    }
}
