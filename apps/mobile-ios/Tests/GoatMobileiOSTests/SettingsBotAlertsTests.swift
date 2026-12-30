import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
@Suite("Settings GOAT Bot alerts")
struct SettingsBotAlertsTests {
    @Test func writesOnlyForPermittedComputerAndChoice() async {
        var writes: [(String, SettingsBotAlertChoice)] = []
        let model = SettingsBotAlertsModel(load: { [
            .init(id: "a", label: "Studio", connected: true, supportsAttention: true, writable: true, alerts: .needsYou),
            .init(id: "b", label: "Read only", connected: true, supportsAttention: true, writable: false, alerts: .off),
        ] }, save: { writes.append(($0, $1)) })
        await model.refresh()
        await model.select(.off, computerID: "b")
        await model.select(.needsYouAndResults, computerID: "a")
        #expect(writes.count == 1)
        #expect(writes.first?.0 == "a")
        #expect(writes.first?.1 == .needsYouAndResults)
    }

    @Test func failedWriteLeavesSelectionAndReportsError() async {
        let model = SettingsBotAlertsModel(load: { [
            .init(id: "a", label: "Studio", connected: true, supportsAttention: true, writable: true, alerts: .needsYou),
        ] }, save: { _, _ in throw GoatCoreError.rpcFailure(message: "denied") })
        await model.refresh()
        await model.select(.off, computerID: "a")
        #expect(model.computers.first?.alerts == .needsYou)
        #expect(model.error != nil)
    }
}
