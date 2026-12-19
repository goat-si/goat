import SwiftUI

/// Header menu "Settings scope" (RN SettingsEnvironmentFilterHeader.tsx:21-124): an environment submenu and a
/// project submenu with checkmarks. Selection lives in the view model and resets when Settings closes.
struct SettingsScopeMenu: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var model: SettingsHubViewModel

    var body: some View {
        Menu {
            Section(SettingsScopeSelection.menuTitle) {
                Menu(model.scope.environmentSummary(connected: model.connectedMachines.map(\.id))) {
                    Toggle(isOn: Binding(
                        get: { model.scope.selectedIDs == nil },
                        set: { _ in model.selectAllEnvironments() }
                    )) {
                        Text(SettingsScopeSelection.allEnvironmentsActionTitle)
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
                        Text(SettingsScopeSelection.allProjectsTitle)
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
        .accessibilityLabel(SettingsScopeSelection.accessibilityLabel)
    }
}
