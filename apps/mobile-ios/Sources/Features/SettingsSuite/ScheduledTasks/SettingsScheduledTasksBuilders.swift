import SwiftUI

/// Supplied by the Settings shell: selected connected targets, after project-group filtering.
public struct SettingsScheduledTasksScope: Equatable {
    public var targets: [SettingsScheduledTasksTarget]
    public var hasAvailableTargets: Bool
    public init(targets: [SettingsScheduledTasksTarget], hasAvailableTargets: Bool) {
        self.targets = targets
        self.hasAvailableTargets = hasAvailableTargets
    }
}

extension SettingsPageDestinations {
    /// Scope must come from the Settings shell; SettingsPageContext does not yet carry this data.
    @MainActor
    public static func scheduledTasksBuilders(
        _ context: SettingsPageContext,
        scope: @escaping @MainActor () -> SettingsScheduledTasksScope
    ) -> [SettingsRouteName: Builder] {
        [.settingsScheduledTasks: { _, _ in
            let initial = scope()
            return AnyView(SettingsStatefulPage(SettingsScheduledTasksModel(
                client: context.client, targets: initial.targets, hasAvailableTargets: initial.hasAvailableTargets
            )) { model in SettingsScheduledTasksScopedPage(model: model, scope: scope) })
        }]
    }
}

private struct SettingsScheduledTasksScopedPage: View {
    @Bindable var model: SettingsScheduledTasksModel
    let scope: @MainActor () -> SettingsScheduledTasksScope

    var body: some View {
        let selection = scope()
        SettingsScheduledTasksPage(model: model)
            .onChange(of: selection, initial: true) { _, next in
                model.targets = next.targets
                model.hasAvailableTargets = next.hasAvailableTargets
            }
    }
}
