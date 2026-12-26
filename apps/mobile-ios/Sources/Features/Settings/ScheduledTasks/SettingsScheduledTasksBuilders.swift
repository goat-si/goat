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
                let model = scheduledTasksModel(context, scope: scope, editorStore: editorStore, onOpen: open)
                return AnyView(SettingsStatefulPage(model) { model in SettingsScheduledTasksScopedPage(
                    model: model,
                    scope: scope,
                    machines: context.machines,
                    menu: SettingsPageScopeSource(store: context.scope, machines: context.machines)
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

    @MainActor
    static func scheduledTasksModel(
        _ context: SettingsPageContext,
        scope: @escaping @MainActor () -> SettingsScheduledTasksScope,
        editorStore: SettingsScheduledTaskEditorStore,
        onOpen: @escaping @MainActor (SettingsRouteRequest) -> Void
    ) -> SettingsScheduledTasksModel {
        let initial = scope()
        let model = SettingsScheduledTasksModel(
            client: context.client, targets: initial.targets, hasAvailableTargets: initial.hasAvailableTargets,
            editorStore: editorStore,
            canOpen: { name in context.hostedByNavigator ? context.canOpenExternal(name)
                : name == .settingsScheduledTaskNew || name == .settingsScheduledTaskEdit },
            onOpen: onOpen
        )
        model.currentTargets = { scope().targets }
        return model
    }
}

private struct SettingsScheduledTasksScopedPage: View {
    @Bindable var model: SettingsScheduledTasksModel
    let scope: @MainActor () -> SettingsScheduledTasksScope
    let machines: @MainActor () -> [SettingsMachineRecord]
    let menu: SettingsPageScopeSource

    var body: some View {
        let selection = scope()
        let currentMachines = machines()
        SettingsScheduledTasksPage(model: model)
            // RN draws the Settings filter header on this screen (SettingsScheduledTasksRouteScreen.tsx:227-242).
            .toolbar { ToolbarItem(placement: .primaryAction) { SettingsScopeMenu(model: menu) } }
            .onChange(of: selection, initial: true) { _, next in
                model.targets = next.targets
                model.hasAvailableTargets = next.hasAvailableTargets
            }
            .onChange(of: currentMachines, initial: true) { _, next in
                model.connectionChanged(next)
            }
            .onReceive(
                NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange)
                    .receive(on: DispatchQueue.main)
            ) { _ in
                model.connectionChanged(machines())
            }
    }
}

enum SettingsScheduledTaskEditorRouteMode {
    case create
    case edit

    func title(locale: Locale) -> String {
        switch self {
        case .create: SettingsRouteName.settingsScheduledTaskNew.localizedTitle(locale: locale)
        case .edit: SettingsRouteName.settingsScheduledTaskEdit.localizedTitle(locale: locale)
        }
    }
}

/// Hosts the editor view for `SettingsScheduledTaskNew` and `SettingsScheduledTaskEdit` routes.
struct SettingsScheduledTaskEditorRouteHost: View {
    @Environment(\.locale) private var locale
    let mode: SettingsScheduledTaskEditorRouteMode
    let client: any GoatCoreClientProtocol
    let store: SettingsScheduledTaskEditorStore
    let machines: @MainActor () -> [SettingsMachineRecord]
    @State private var model: SettingsScheduledTaskEditorModel?
    @State private var loadingDeepLink = false

    var body: some View {
        let currentMachines = machines()
        Group {
            if let model {
                SettingsScheduledTaskEditorPage(model: model)
            } else {
                List {
                    if loadingDeepLink {
                        Text(GoatL10n.sourceText("Loading…", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                    } else {
                        Text(GoatL10n.sourceText("Connect an environment to view and create scheduled tasks.", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                    }
                }
                #if os(iOS)
                .listStyle(.insetGrouped)
                #endif
                .navigationTitle(mode.title(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            }
        }
        .onChange(of: currentMachines) { _, next in
            guard let model else { return }
            model.connectionChanged(next)
        }
        .onReceive(
            NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange)
                .receive(on: DispatchQueue.main)
        ) { _ in
            guard let model else { return }
            model.connectionChanged(machines())
        }
        .onDisappear {
            store.clear()
        }
        .task {
            if model != nil { return }
            loadingDeepLink = true
            defer { loadingDeepLink = false }
            let resolved = await Self.resolveModel(
                mode: mode,
                store: store,
                client: client,
                machines: machines
            )
            if let resolved {
                resolved.syncInitialDisconnectIfNeeded(machines())
                model = resolved
                await resolved.syncConnectionStates(machines())
            }
        }
    }

    @MainActor
    static func resolveModel(
        mode: SettingsScheduledTaskEditorRouteMode,
        store: SettingsScheduledTaskEditorStore,
        client: any GoatCoreClientProtocol,
        machines: @escaping @MainActor () -> [SettingsMachineRecord]
    ) async -> SettingsScheduledTaskEditorModel? {
        if let handoff = store.consume(matchingEdit: mode == .edit) {
            let resolved = SettingsScheduledTaskEditorModel(
                session: handoff.session,
                client: client,
                onDidMutate: handoff.onDidMutate
            )
            resolved.currentMachines = machines
            resolved.syncInitialDisconnectIfNeeded(machines())
            return resolved
        }
        guard mode == .create else { return nil }
        let connected = machines().filter { $0.status == .online || $0.status == .degraded }
        var eligible: [SettingsScheduledTaskEditorEnvironment] = []
        for machine in connected {
            guard let result = try? await client.loadScheduledTasks(environmentID: machine.id) else {
                continue
            }
            let hostFlag = (try? await client.readHostRoutineCrud(environmentID: machine.id)) ?? nil
            guard ScheduledTaskCapability.resolveMobileRoutineCrud(
                hostFlag: hostFlag,
                loadedFlag: result.mobileRoutineCrud
            ) == true, result.canWrite else {
                continue
            }
            eligible.append(SettingsScheduledTaskEditorEnvironment(
                id: machine.id,
                label: machine.label,
                projects: result.projects,
                timeZone: result.timeZone,
                bots: result.bots,
                conversations: result.conversations
            ))
        }
        guard let first = eligible.first else { return nil }
        let resolved = SettingsScheduledTaskEditorModel(
            session: SettingsScheduledTaskEditorSession(
                environmentID: first.id,
                environmentLabel: first.label,
                task: nil,
                projects: first.projects,
                timeZone: first.timeZone,
                mobileRoutineCrud: true,
                canWrite: true,
                availableEnvironments: eligible,
                bots: first.bots,
                conversations: first.conversations
            ),
            client: client,
            onDidMutate: nil
        )
        resolved.currentMachines = machines
        resolved.syncInitialDisconnectIfNeeded(machines())
        return resolved
    }
}
