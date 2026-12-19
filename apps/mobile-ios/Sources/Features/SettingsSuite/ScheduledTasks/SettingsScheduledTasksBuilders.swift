import SwiftUI

/// The environments the page lists: the connected machines the Settings scope selects (RN
/// SettingsScheduledTasksRouteScreen.tsx:208-214, settingsTargetsForProject).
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
    /// Settings > Scheduled tasks and its GOAT 2 create/edit screens (RN Stack.tsx:435-451,
    /// SettingsScheduledTasksRouteScreen.tsx:210-375). Branch and Model stay unported (v1 only).
    @MainActor
    public static func scheduledTasksBuilders(_ context: SettingsPageContext) -> [SettingsRouteName: Builder] {
        let scope = { @MainActor in SettingsScheduledTasksScope.resolve(machines: context.machines(), selection: context.scope.selection) }
        let editorStore = SettingsScheduledTaskEditorStore()
        return [
            .settingsScheduledTasks: { _, open in
                let initial = scope()
                return AnyView(SettingsStatefulPage(SettingsScheduledTasksModel(
                    client: context.client,
                    targets: initial.targets,
                    hasAvailableTargets: initial.hasAvailableTargets,
                    editorStore: editorStore,
                    canOpen: { name in name == .settingsScheduledTaskNew || name == .settingsScheduledTaskEdit },
                    onOpen: open
                )) { model in SettingsScheduledTasksScopedPage(
                    model: model, scope: scope, menu: SettingsPageScopeSource(store: context.scope, machines: context.machines)
                ) })
            },
            .settingsScheduledTaskNew: { _, _ in
                AnyView(SettingsScheduledTaskEditorRouteHost(
                    mode: .create,
                    client: context.client,
                    store: editorStore,
                    machines: context.machines
                ))
            },
            .settingsScheduledTaskEdit: { _, _ in
                AnyView(SettingsScheduledTaskEditorRouteHost(
                    mode: .edit,
                    client: context.client,
                    store: editorStore,
                    machines: context.machines
                ))
            },
        ]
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

enum SettingsScheduledTaskEditorRouteMode {
    case create
    case edit

    var title: String {
        switch self {
        case .create: SettingsRouteName.settingsScheduledTaskNew.title
        case .edit: SettingsRouteName.settingsScheduledTaskEdit.title
        }
    }
}

/// Hosts the editor view for `SettingsScheduledTaskNew` and `SettingsScheduledTaskEdit` routes.
struct SettingsScheduledTaskEditorRouteHost: View {
    let mode: SettingsScheduledTaskEditorRouteMode
    let client: any GoatCoreClientProtocol
    let store: SettingsScheduledTaskEditorStore
    let machines: @MainActor () -> [SettingsMachineRecord]

    var body: some View {
        List {
            Text(store.session?.environmentLabel ?? mode.title)
        }
        #if os(iOS)
        .listStyle(.insetGrouped)
        #endif
        .navigationTitle(mode.title)
    }
}
