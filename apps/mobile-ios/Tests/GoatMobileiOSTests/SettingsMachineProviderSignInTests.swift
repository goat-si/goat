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

extension SettingsMachineProviderSignInTests {
    @Test func standaloneUsesItsRegisteredRouteAndRechecksConnectedMachine() async throws {
        @MainActor final class Fleet { var records = PreviewGoatCoreFixtures.sampleMachines.map(SettingsMachineRecord.init(summary:)) }
        let client = PreviewGoatCoreClient()
        let fleet = Fleet()
        let context = SettingsPageContext(client: client, preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            identity: .preview, machines: { fleet.records }, scope: SettingsScopeStore())
        let model = SettingsPageDestinations.machineDetailModel(context, environmentID: "mac-studio",
            open: { _ in Issue.record("Stale sign-in action opened") })
        await model.load()
        let action = try #require(model.providerSignInActions.first)
        fleet.records.removeAll { $0.id == "mac-studio" }
        #expect(model.providerSignInActions.isEmpty)
        model.openProviderSignIn(action)
    }

    @Test func navigatorResolvesDetailAndAccountsWithAllSelectedHosts() async throws {
        let client = PreviewGoatCoreClient()
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        let navigator = workspace.navigator
        GoatAppDestinations.register(into: navigator.registry, workspace: workspace)
        await workspace.refresh()
        let machines = try #require(workspace.snapshot?.machines.map(SettingsMachineRecord.init(summary:)))
        let scope = SettingsScopeStore()
        let ids = machines.filter(\.isOnline).map(\.id)
        scope.selection.toggleEnvironment("mac-studio", connected: ids, known: ids)
        #expect(!scope.selection.includes("mac-studio"))
        let context = SettingsPageContext(client: client, preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            identity: .preview, machines: { machines }, hostedByNavigator: true,
            canOpenExternal: { GoatRouteName(rawValue: $0.rawValue).map { navigator.canOpen($0) } ?? false }, scope: scope)
        let detail = SettingsRouteRequest(.settingsEnvironmentDetail, params: ["environmentId": "mac-studio"])
        GoatAppDestinations.openSettingsRoute(detail, in: navigator)
        let route = try #require(navigator.path.last)
        #expect(SettingsRouteRequest(route: route) == detail)
        #expect(navigator.registry.view(for: route) != nil)
        let model = SettingsPageDestinations.machineDetailModel(context, environmentID: "mac-studio",
            open: { GoatAppDestinations.openSettingsRoute($0, in: navigator) })
        await model.load()
        let action = try #require(model.providerSignInActions.first)
        model.openProviderSignIn(action)
        let opened = try #require(navigator.path.last)
        #expect(SettingsRouteRequest(route: opened) == SettingsRouteRequest(.settingsProviderAccounts))
        #expect(navigator.registry.view(for: opened) != nil)
        #expect(scope.selection.selectedIDs == nil)
        let accounts = SettingsProviderAccountsPageModel(available: ids, selected: ids.filter(scope.selection.includes),
            requested: nil, source: SettingsProviderEnvironmentClient(client: client))
        await accounts.load()
        #expect(accounts.errorMessage == nil)
        #expect(accounts.environments.map(\.id) == ids)
        _ = try await client.startProviderAuth(environmentID: "mac-studio", instanceID: "codex", methodID: nil)
        _ = try await client.completeProviderAuth(environmentID: "mac-studio", instanceID: "codex",
                                                  flowID: "preview", callbackURL: "")
        await model.load()
        #expect(model.providerSignInActions.isEmpty)
        _ = try await client.logoutProviderAuth(environmentID: "mac-studio", instanceID: "codex")
        await model.load()
        #expect(model.providerSignInActions == [action])
    }
}

extension SettingsMachineProviderSignInTests {
    @Test func providerStreamRequiresFreshEnabledSiblingAndRegisteredDestination() async throws {
        let client = PreviewGoatCoreClient()
        let machines = PreviewGoatCoreFixtures.sampleMachines.map(SettingsMachineRecord.init(summary:))
        let backing = try #require(client.workspaceProviderAccounts["mac-studio"])
        let context = SettingsPageContext(client: client, preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            identity: .preview, machines: { machines }, scope: SettingsScopeStore())
        let model = SettingsPageDestinations.machineDetailModel(context, environmentID: "mac-studio", open: { _ in })
        await model.load()
        let original = try #require(model.providerSignInActions.first)
        let fresh = try await client.loadProviderAccounts(environmentID: "mac-studio")
        for (outdated, enabled, status, source) in [
            (true, true, "needs_auth", "codex"), (false, false, "needs_auth", "codex"),
            (false, true, "ready", "codex"), (false, true, "needs_auth", nil),
            (nil, true, "needs_auth", "codex"), (false, true, nil, "codex")
        ] as [(Bool?, Bool, String?, String?)] {
            let provider = SettingsProviderAccount(instanceID: original.id, driver: "codex", displayName: nil,
                enabled: enabled, installed: true, authStatus: "unauthenticated", authType: nil, email: nil,
                canLogout: nil, canAuthenticate: nil, documentationURL: nil, modelRoute: nil, status: status,
                authSourceInstanceID: source)
            backing.lock.withLock {
                backing.environment = SettingsProviderEnvironment(id: fresh.id, label: fresh.label, canManageProviders: true,
                    canMutateProviderInstance: true, canRefreshProviders: true, canRemoveAuthMethod: true,
                    supportsProviderInstancePreconditions: true, providerInstances: [:], providers: [provider], isOutdated: outdated)
            }
            await model.observeProviders()
            #expect(!model.showsProviders)
            backing.lock.withLock { backing.environment = fresh }
            await model.observeProviders()
            #expect(model.providerSignInActions == [original])
        }
        let unavailable = SettingsPageContext(client: client, preferences: context.preferences,
            identity: .preview, machines: { machines }, hostedByNavigator: true, canOpenExternal: { _ in false })
        let hidden = SettingsPageDestinations.machineDetailModel(unavailable, environmentID: fresh.id, open: { _ in })
        await hidden.load()
        #expect(!hidden.showsProviders)
    }
}
