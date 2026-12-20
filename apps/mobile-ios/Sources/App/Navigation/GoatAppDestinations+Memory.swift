import SwiftUI

extension GoatAppDestinations {
    // The root builds its registry before protected data is available. Keep the route
    // partial until the *existing* live client has a readable hello for the requested host.
    static func memoryTransport(_ client: any GoatCoreClientProtocol) -> any GoatCoreClientProtocol {
        var transport = client
        while let gated = transport as? CutoverGatedGoatCoreClient { transport = gated.underlying }
        return transport
    }

    static func usesLiveMemory(_ client: any GoatCoreClientProtocol) -> Bool {
        let transport = memoryTransport(client)
        return transport is DeferredLiveGoatCoreClient || transport is LiveGoatCoreClient
    }

    static func registerLiveMemory(into registry: GoatDestinationRegistry, workspace: WorkspaceViewModel) {
        guard usesLiveMemory(workspace.client), !registry.isRegistered(.settingsMemory) else { return }
        registry.registerPartial(.settingsMemory) { [weak workspace] route in
            guard let workspace, workspace.client.canLoadMemory,
                  let request = SettingsRouteRequest(route: route), SettingsMemoryDestination.isValid(request.params) else { return nil }
            let transport = memoryTransport(workspace.client)
            let ready = (transport as? DeferredLiveGoatCoreClient)?.resolvedClientIfReady() ?? transport
            guard let live = ready as? LiveGoatCoreClient else { return nil }
            let machines: @MainActor () -> [SettingsMachineRecord] = { [weak workspace] in
                (workspace?.snapshot?.machines ?? []).map { SettingsMachineRecord(hubMachine: SettingsHubMachine(summary: $0)) }
            }
            guard machines().contains(where: { machine in
                machine.isOnline && (request.params["environmentId"] == nil || request.params["environmentId"] == machine.id)
                    && live.memoryAttachment(machine.id)?.readable == true
            }) else { return nil }
            let context = SettingsPageContext(
                client: workspace.client, preferences: .app, identity: workspace.identity,
                machines: machines, hostedByNavigator: true, canOpenExternal: { [weak workspace] name in
                    guard let name = GoatRouteName(rawValue: name.rawValue) else { return false }
                    return workspace?.navigator.canOpen(name) == true
                }
            )
            return SettingsPageDestinations.memoryBuilders(context)[.settingsMemory]?(request) { [weak workspace] next in
                if let workspace { openSettingsRoute(next, in: workspace.navigator) }
            }
        }
    }

    /// Mirrors `registerLiveMemory` for `SettingsProviderAccounts`: `GoatAppRootView.init` registers
    /// destinations before keychain cutover finishes, when `canLoadProviderAccounts` is still `false`.
    /// Registering a lazy partial destination keeps zero SQLite/Keychain I/O pre-cutover while ensuring
    /// Settings > Provider accounts becomes reachable as soon as cutover completes on live devices.
    static func registerLiveProviderAccounts(into registry: GoatDestinationRegistry, workspace: WorkspaceViewModel) {
        guard usesLiveMemory(workspace.client), !registry.isRegistered(.settingsProviderAccounts) else { return }
        registry.registerPartial(.settingsProviderAccounts) { [weak workspace] route in
            guard let workspace, workspace.client.canLoadProviderAccounts,
                  let request = SettingsRouteRequest(route: route) else { return nil }
            let machines: @MainActor () -> [SettingsMachineRecord] = { [weak workspace] in
                (workspace?.snapshot?.machines ?? []).map { SettingsMachineRecord(hubMachine: SettingsHubMachine(summary: $0)) }
            }
            let context = SettingsPageContext(
                client: workspace.client, preferences: .app, identity: workspace.identity,
                machines: machines, hostedByNavigator: true, canOpenExternal: { [weak workspace] name in
                    guard let name = GoatRouteName(rawValue: name.rawValue) else { return false }
                    return workspace?.navigator.canOpen(name) == true
                }
            )
            return SettingsPageDestinations.providerAccountsBuilders(context)[.settingsProviderAccounts]?(request) { [weak workspace] next in
                if let workspace { openSettingsRoute(next, in: workspace.navigator) }
            }
        }
    }

    /// Mirrors `registerLiveProviderAccounts` for `SettingsProjectOverview`: registers a lazy partial
    /// destination pre-cutover (zero SQLite/Keychain I/O) so `Settings > Project overview` becomes
    /// reachable immediately after cutover completes on live devices.
    static func registerLiveProjectOverview(into registry: GoatDestinationRegistry, workspace: WorkspaceViewModel) {
        guard usesLiveMemory(workspace.client), !registry.isRegistered(.settingsProjectOverview) else { return }
        registry.registerPartial(.settingsProjectOverview) { [weak workspace] route in
            guard let workspace, workspace.client.canLoadProjectOverview,
                  let request = SettingsRouteRequest(route: route) else { return nil }
            let machines: @MainActor () -> [SettingsMachineRecord] = { [weak workspace] in
                (workspace?.snapshot?.machines ?? []).map { SettingsMachineRecord(hubMachine: SettingsHubMachine(summary: $0)) }
            }
            let context = SettingsPageContext(
                client: workspace.client, preferences: .app, identity: workspace.identity,
                machines: machines, hostedByNavigator: true, canOpenExternal: { [weak workspace] name in
                    guard let name = GoatRouteName(rawValue: name.rawValue) else { return false }
                    return workspace?.navigator.canOpen(name) == true
                }
            )
            return SettingsPageDestinations.projectOverviewBuilders(context)[.settingsProjectOverview]?(request) { [weak workspace] next in
                if let workspace { openSettingsRoute(next, in: workspace.navigator) }
            }
        }
    }
}
