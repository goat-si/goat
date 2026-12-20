import Testing
@testable import GoatMobileiOSCore

private struct PreviewCompositionPermission: SettingsNotificationPermissionReading {
    func currentPermission() async -> SettingsNotificationPermission { .enabled }
}

@MainActor
@Suite("Preview Settings Memory composition")
struct SettingsMemoryPreviewCompositionTests {
    @Test func workspaceRowsOpenRegisteredMemoryForEachEligibleScopedMachine() async throws {
        let client = PreviewGoatCoreClient()
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
        await workspace.refresh()
        let scope = SettingsScopeStore()
        let model = SettingsHubViewModel(
            loadMachines: SettingsHubViewModel.machinesLoader(client: workspace.client),
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            permissionReader: PreviewCompositionPermission(),
            probeMemoryReachability: { try await workspace.client.loadMemoryReachability() },
            canOpen: { name in
                guard let route = GoatRouteName(rawValue: name.rawValue) else { return false }
                return workspace.navigator.canOpen(route)
            },
            scopeStore: scope,
            onOpen: { GoatAppDestinations.openSettingsRoute($0, in: workspace.navigator) }
        )
        await model.load()
        let rows = model.sections.flatMap(\.rows).filter { $0.request.name == .settingsMemory }
        #expect(rows.map { $0.request.params["environmentId"] } == ["mac-studio", "macbookpro2"])
        for row in rows {
            model.open(row.request)
            let route = try #require(workspace.navigator.path.last)
            #expect(SettingsRouteRequest(route: route) == row.request)
            #expect(workspace.navigator.registry.view(for: route) != nil)
            let id = try #require(row.request.params["environmentId"])
            #expect(workspace.snapshot?.machines.contains { $0.id == id } == true)
            let access = try await client.subscribeLegacyMemoryAccess(environmentID: id)
            var iterator = access.makeAsyncIterator()
            #expect(try await iterator.next()?.isGoat2Pen == true)
            let screen = SettingsMemoryRouteViewModel(params: row.request.params,
                machines: model.machines.map(SettingsMachineRecord.init(hubMachine:)), client: workspace.client)
            await screen.load()
            #expect(screen.state == .connected)
            #expect(screen.hostKind == .goat2)
            #expect(screen.snapshot?.files.isEmpty == false)
            screen.stop()
        }
        model.toggleEnvironment("macbookpro2")
        #expect(model.sections.flatMap(\.rows).filter { $0.request.name == .settingsMemory }.map { $0.request.params["environmentId"] } == ["mac-studio"])
    }

    @Test func offlineAndUnsupportedMachinesHaveNoMemoryRows() async throws {
        let client = PreviewGoatCoreClient()
        let workspace = WorkspaceViewModel(client: client, identity: .preview)
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
        let machines = try await SettingsHubViewModel.machinesLoader(client: client)()
        let model = SettingsHubViewModel(
            loadMachines: { machines.map { machine in
                machine.id == "macbookpro2"
                    ? SettingsHubMachine(id: machine.id, label: machine.label, hostAddress: machine.hostAddress,
                                         isOnline: false, hasConnectionError: false)
                    : machine
            } },
            preferences: SettingsPreferences(storage: MemoryPreferenceStorage()),
            permissionReader: PreviewCompositionPermission(),
            probeMemoryReachability: { try await client.loadMemoryReachability() },
            canOpen: { name in GoatRouteName(rawValue: name.rawValue).map { workspace.navigator.canOpen($0) } ?? false },
            onOpen: { GoatAppDestinations.openSettingsRoute($0, in: workspace.navigator) }
        )
        await model.load()
        #expect(model.machines.contains { $0.id == "cc-linux-01" && $0.isOnline })
        #expect(model.sections.flatMap(\.rows).filter { $0.request.name == .settingsMemory }.map { $0.request.params["environmentId"] } == ["mac-studio"])
    }
}
