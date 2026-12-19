import Testing
@testable import GoatMobileiOSCore

@MainActor
@Suite("Machine provider sign-in")
struct SettingsMachineProviderSignInTests {
    @Test func previewMachineOpensRegisteredAccountsWithSharedScope() async throws {
        let client = PreviewGoatCoreClient()
        let machines = try await client.loadWorkspaceSnapshot().machines.map(SettingsMachineRecord.init(summary:))
        let scope = SettingsScopeStore()
        scope.selection.toggleEnvironment("mac-studio", connected: ["mac-studio", "other"], known: ["mac-studio", "other"])
        var opened: [SettingsRouteRequest] = []
        let context = SettingsPageContext(client: client, preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            identity: .preview, machines: { machines }, canOpenExternal: { _ in true }, scope: scope)
        #expect(SettingsPageDestinations.live(context).canOpen(.settingsProviderAccounts))
        let model = SettingsPageDestinations.machineDetailModel(context, environmentID: "mac-studio", open: { opened.append($0) })
        await model.load()
        let action = try #require(model.providerSignInActions.first)
        #expect(action.title == "Open Codex account sign-in")
        model.openProviderSignIn(action)
        #expect(scope.selection.includes("mac-studio"))
        #expect(opened.count == 1)
        #expect(opened.first?.name == .settingsProviderAccounts)
        #expect(opened.first?.params.isEmpty == true)
    }

    @Test func unavailableDataNeverShowsAnAction() async {
        let context = SettingsPageContext(client: UnconfiguredGoatCoreClient(), preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            identity: .preview, machines: { [] }, canOpenExternal: { _ in true }, scope: SettingsScopeStore())
        let model = SettingsPageDestinations.machineDetailModel(context, environmentID: "missing", open: { _ in })
        await model.load()
        #expect(model.providerSignInActions.isEmpty)
    }
}
