import Foundation
import Testing
@testable import GoatMobileiOSCore

@MainActor
@Suite("Settings GOAT Bot alerts")
struct SettingsBotAlertsTests {
    @Test func onlyConnectedAttentionComputersAreShown() async {
        let model = SettingsBotAlertsModel(load: { [
            .init(id: "a", label: "Studio", connected: true, supportsAttention: true, writable: true, alerts: .needsYou),
            .init(id: "b", label: "Offline", connected: false, supportsAttention: true, writable: true, alerts: .off),
            .init(id: "c", label: "Old", connected: true, supportsAttention: false, writable: true, alerts: .off),
        ] }, save: { _, _ in })
        await model.refresh()
        #expect(model.computers.map(\.id) == ["a"])
    }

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

@Suite("Settings bot alerts client binding")
struct SettingsBotAlertsClientTests {
    @Test func unconfiguredClientFailsHonestly() async {
        let client: any GoatCoreClientProtocol = UnconfiguredGoatCoreClient()
        await #expect(throws: GoatCoreError.self) { try await client.loadBotAlertSettings() }
        await #expect(throws: GoatCoreError.self) {
            try await client.setBotAlertSettings(environmentID: "studio", choice: .off)
        }
    }

    @Test func previewPersistsChangesAndRejectsUnknownComputer() async throws {
        let client = PreviewGoatCoreClient()
        try await client.setBotAlertSettings(environmentID: "studio", choice: .off)
        let computers = try await client.loadBotAlertSettings()
        #expect(computers.first?.alerts == .off)
        await #expect(throws: GoatCoreError.self) {
            try await client.setBotAlertSettings(environmentID: "missing", choice: .needsYou)
        }
    }
}
