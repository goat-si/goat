import SwiftUI

/// The environments the page lists: the connected machines the Settings scope selects (RN
/// SettingsScheduledTasksRouteScreen.tsx:208-214, settingsTargetsForProject). The client has no project groups yet,
/// so every environment shows all its projects (projectIDs nil).
public struct SettingsScheduledTasksScope: Equatable {
    public var targets: [SettingsScheduledTasksTarget]
    /// RN availableTargets is non-empty: some environment is connected, so an empty list means the filter matches none.
    public var hasAvailableTargets: Bool
    public init(targets: [SettingsScheduledTasksTarget], hasAvailableTargets: Bool) {
        self.targets = targets
        self.hasAvailableTargets = hasAvailableTargets
    }

    /// Connected is the hub's rule (online or degraded maps to .online in SettingsMachineRecord).
    public static func resolve(machines: [SettingsMachineRecord], selection: SettingsScopeSelection) -> Self {
        let connected = machines.filter { $0.status == .online || $0.status == .degraded }
        return .init(
            targets: connected.filter { selection.includes($0.id) }.map { .init(id: $0.id, label: $0.label) },
            hasAvailableTargets: !connected.isEmpty
        )
    }
}

extension SettingsPageDestinations {
    /// Settings > Scheduled tasks for GOAT 2 environments (RN OperationalRoutinesSection). The scope follows the
    /// shared Settings filter while the page is open.
    @MainActor
    public static func scheduledTasksBuilders(_ context: SettingsPageContext) -> [SettingsRouteName: Builder] {
        let scope = { @MainActor in SettingsScheduledTasksScope.resolve(machines: context.machines(), selection: context.scope.selection) }
        return [.settingsScheduledTasks: { _, _ in
            let initial = scope()
            return AnyView(SettingsStatefulPage(SettingsScheduledTasksModel(
                client: context.client, targets: initial.targets, hasAvailableTargets: initial.hasAvailableTargets
            )) { model in SettingsScheduledTasksScopedPage(
                model: model, scope: scope, menu: SettingsPageScopeSource(store: context.scope, machines: context.machines)
            ) })
        }]
    }
}

private struct SettingsScheduledTasksScopedPage: View {
    @Bindable var model: SettingsScheduledTasksModel
    let scope: @MainActor () -> SettingsScheduledTasksScope
    let menu: SettingsPageScopeSource

    var body: some View {
        let selection = scope()
        SettingsScheduledTasksPage(model: model)
            // RN draws the Settings filter header on this screen (SettingsScheduledTasksRouteScreen.tsx:227-242).
            .toolbar { ToolbarItem(placement: .primaryAction) { SettingsScopeMenu(model: menu) } }
            .onChange(of: selection, initial: true) { _, next in
                model.targets = next.targets
                model.hasAvailableTargets = next.hasAvailableTargets
            }
    }
}
