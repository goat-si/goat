import SwiftUI

/// Header menu "Settings scope" (RN SettingsEnvironmentFilterHeader.tsx:21-124): an environment submenu and a
/// project submenu with checkmarks. The selection lives in the shared SettingsScopeStore (RN keeps one filter for the
/// Settings stack), so the hub and pages that list environments show the same menu.
struct SettingsScopeMenu<Source: SettingsScopeMenuSource>: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let model: Source

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        Menu {
            Section(SettingsL10n.pair(en: SettingsScopeSelection.menuTitle, ko: "설정 범위", locale: effectiveLocale)) {
                Menu(model.scope.environmentSummary(connected: model.connectedMachines.map(\.id))) {
                    Toggle(isOn: Binding(
                        get: { model.scope.selectedIDs == nil },
                        set: { _ in model.selectAllEnvironments() }
                    )) {
                        Text(SettingsL10n.string("settings_all_environments", en: SettingsScopeSelection.allEnvironmentsActionTitle, ko: "모든 환경", locale: effectiveLocale))
                    }
                    ForEach(model.connectedMachines) { machine in
                        Toggle(isOn: Binding(
                            get: { model.scope.isEnvironmentChecked(machine.id) },
                            set: { _ in model.toggleEnvironment(machine.id) }
                        )) {
                            Label {
                                Text(machine.label)
                                if !machine.hostAddress.isEmpty {
                                    Text(machine.hostAddress)
                                }
                            } icon: {
                                Image(systemName: "desktopcomputer")
                            }
                        }
                    }
                }
                Menu(model.scope.projectLabel(groups: model.projectGroups)) {
                    Toggle(isOn: Binding(
                        get: { model.scope.selectedProjectKey == nil },
                        set: { _ in model.selectProject(nil) }
                    )) {
                        Text(SettingsL10n.pair(en: SettingsScopeSelection.allProjectsTitle, ko: "모든 프로젝트", locale: effectiveLocale))
                    }
                    ForEach(model.projectGroups) { group in
                        Toggle(isOn: Binding(
                            get: { model.scope.selectedProjectKey == group.key },
                            set: { _ in model.selectProject(group.key) }
                        )) {
                            Text(SettingsScopeSelection.projectMenuLabel(group))
                        }
                    }
                }
            }
        } label: {
            Image(systemName: model.scope.menuSymbol)
                .foregroundStyle(palette.icon.color)
        }
        .accessibilityLabel(SettingsL10n.pair(en: SettingsScopeSelection.accessibilityLabel, ko: "설정 범위", locale: effectiveLocale))
    }
}

/// What the scope menu reads and changes: the hub, or a page that lists environments.
@MainActor
protocol SettingsScopeMenuSource: AnyObject {
    var scope: SettingsScopeSelection { get }
    var connectedMachines: [SettingsHubMachine] { get }
    var projectGroups: [SettingsProjectGroup] { get }
    func toggleEnvironment(_ id: String)
    func selectAllEnvironments()
    func selectProject(_ key: String?)
}

extension SettingsHubViewModel: SettingsScopeMenuSource {}

/// The scope menu for a Settings page: the shared store and the machines the page context knows.
@MainActor
final class SettingsPageScopeSource: SettingsScopeMenuSource {
    private let store: SettingsScopeStore
    private let machines: @MainActor () -> [SettingsMachineRecord]
    private let groups: @MainActor () -> [SettingsProjectGroup]
    init(
        store: SettingsScopeStore,
        machines: @escaping @MainActor () -> [SettingsMachineRecord],
        projectGroups: @escaping @MainActor () -> [SettingsProjectGroup] = { [] }
    ) {
        self.store = store
        self.machines = machines
        self.groups = projectGroups
    }
    var scope: SettingsScopeSelection { store.selection }
    var projectGroups: [SettingsProjectGroup] { groups() }
    var connectedMachines: [SettingsHubMachine] {
        machines().filter { $0.status == .online || $0.status == .degraded }.map {
            SettingsHubMachine(id: $0.id, label: $0.label, hostAddress: $0.hostAddress, isOnline: true, hasConnectionError: false)
        }
    }
    func toggleEnvironment(_ id: String) {
        store.selection.toggleEnvironment(id, connected: connectedMachines.map(\.id), known: machines().map(\.id))
    }
    func selectAllEnvironments() { store.selection.selectAllEnvironments() }
    func selectProject(_ key: String?) { store.selection.selectProject(key) }
}

/// RN resets the Settings filter when Settings closes (settings-environment-filter.tsx:71-90). The scope is shared
/// with pages and outlives the view, and the app unmounts Settings on close, so each newly mounted Settings starts
/// from every environment. Pushing and popping pages keeps the mount, so the scope stays during a visit.
struct SettingsScopeSessionModifier: ViewModifier {
    let store: SettingsScopeStore
    @State private var started = false
    func body(content: Content) -> some View {
        content.onAppear {
            guard !started else { return }
            started = true
            store.selection.reset()
        }
    }
}

extension View {
    func settingsScopeSession(_ store: SettingsScopeStore) -> some View {
        modifier(SettingsScopeSessionModifier(store: store))
    }
}
