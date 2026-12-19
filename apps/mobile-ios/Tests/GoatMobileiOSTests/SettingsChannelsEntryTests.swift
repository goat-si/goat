import Foundation
import SwiftUI
import Testing
@testable import GoatMobileiOSCore

private struct SettingsChannelsProbeFailure: Error {}

private struct NoPermission: SettingsNotificationPermissionReading {
    func currentPermission() async -> SettingsNotificationPermission { .undetermined }
}

/// PR5a: Channels and Connectors are registered; their hub rows follow the host's GOAT Bot home support
/// (SettingsRouteScreen.tsx:317,353-355, useMobileGoatBotHomeSettings().supported) and navigator.canOpen.
@MainActor
@Suite("Settings Channels and Connectors entry")
struct SettingsChannelsEntryTests {
    private func hub(probe: (@MainActor () async throws -> Bool)?) -> SettingsHubViewModel {
        SettingsHubViewModel(
            loadMachines: { [] },
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            permissionReader: NoPermission(),
            probeBotHome: probe,
            canOpen: { $0 == .settingsGoatBot || $0 == .settingsChannels || $0 == .settingsConnectors },
            onOpen: { _ in }
        )
    }

    @Test func rowsAppearWhenTheHostSupportsTheBotHome() async {
        let model = hub(probe: { true })
        await model.load()
        let titles = model.sections.flatMap(\.rows).map(\.title)
        #expect(titles.contains("Channels") && titles.contains("Connectors"))
        #expect(titles.contains("GOAT Bot"))
    }

    @Test func rowsStayHiddenWhenTheHostSaysNo() async {
        let model = hub(probe: { false })
        await model.load()
        #expect(!model.sections.flatMap(\.rows).contains { $0.title == "Channels" })
    }

    @Test func rowsStayHiddenWhenTheCallFails() async {
        let model = hub(probe: { throw SettingsChannelsProbeFailure() })
        await model.load()
        #expect(!model.sections.flatMap(\.rows).contains { $0.title == "Channels" })
    }

    @Test func rowsStayHiddenWithoutAClientCall() async {
        let model = hub(probe: nil)
        await model.load()
        #expect(!model.sections.flatMap(\.rows).contains { $0.title == "Channels" })
    }

    @Test func theAppRegistersBotChannelsAndConnectors() {
        let workspace = WorkspaceViewModel(client: PreviewGoatCoreClient(), identity: .preview)
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
        #expect(workspace.navigator.canOpen(.settingsChannels))
        #expect(workspace.navigator.canOpen(.settingsConnectors))
        #expect(workspace.navigator.canOpen(.settingsGoatBot))
    }
}
