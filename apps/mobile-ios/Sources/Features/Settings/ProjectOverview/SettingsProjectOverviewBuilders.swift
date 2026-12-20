import SwiftUI

extension SettingsPageDestinations {
    /// Settings > Project overview (`Stack.tsx:405`), registered only when the client's static capability reports
    /// full project-overview support (Preview true; Unconfigured, live, and pre-cutover false).
    @MainActor
    public static func projectOverviewBuilders(_ context: SettingsPageContext) -> [SettingsRouteName: Builder] {
        guard context.client.canLoadProjectOverview else { return [:] }
        return [.settingsProjectOverview: { _, _ in
            AnyView(SettingsProjectOverviewRouteHost(context: context))
        }]
    }
}

private struct SettingsProjectOverviewRouteHost: View {
    @Environment(\.dismiss) private var dismiss
    @State private var model: SettingsProjectOverviewModel
    private let context: SettingsPageContext

    init(context: SettingsPageContext) {
        self.context = context
        _model = State(initialValue: SettingsProjectOverviewModel(
            client: context.client,
            scopeStore: context.scope
        ))
    }

    var body: some View {
        let menu = SettingsPageScopeSource(
            store: context.scope,
            machines: context.machines,
            projectGroups: { model.selectableProjectGroups }
        )
        SettingsProjectOverviewPage(model: model, scopeMenu: menu)
            .onAppear {
                model.onLeavePage = { dismiss() }
            }
    }
}

@MainActor
enum SettingsProjectOverviewPreviewFixtures {
    static func snapshotModels() async -> [(String, SettingsProjectOverviewModel, SettingsPageScopeSource)] {
        let previewMachines: @MainActor () -> [SettingsMachineRecord] = {
            [
                SettingsMachineRecord(id: "studio", label: "Mac Studio", hostAddress: "studio.local:4040", status: .online),
                SettingsMachineRecord(id: "mini", label: "Mac mini", hostAddress: "mini.local:4040", status: .online),
            ]
        }

        func makePopulated() async -> (SettingsProjectOverviewModel, SettingsPageScopeSource) {
            let client = PreviewGoatCoreClient()
            let store = SettingsScopeStore()
            store.selection.selectProject("repo:github.com/goat-si/goat")
            let model = SettingsProjectOverviewModel(client: client, scopeStore: store)
            await model.refresh()
            let menu = SettingsPageScopeSource(
                store: store,
                machines: previewMachines,
                projectGroups: { model.selectableProjectGroups }
            )
            return (model, menu)
        }

        let (populated, populatedMenu) = await makePopulated()

        let (confirmModel, confirmMenu) = await makePopulated()
        confirmModel.requestRemovalForSelectedMembers()

        let (removingModel, removingMenu) = await makePopulated()
        removingModel.markRemovingForSnapshot()

        let failingClient = PreviewGoatCoreClient()
        failingClient.forcedError = .rpcFailure(message: "Unable to load project overview from Mac Studio.")
        let errorStore = SettingsScopeStore()
        errorStore.selection.selectProject("repo:github.com/goat-si/goat")
        let errorModel = SettingsProjectOverviewModel(client: failingClient, scopeStore: errorStore)
        await errorModel.refresh()
        let errorMenu = SettingsPageScopeSource(
            store: errorStore,
            machines: previewMachines,
            projectGroups: { errorModel.selectableProjectGroups }
        )

        return [
            ("populated", populated, populatedMenu),
            ("removal-confirm", confirmModel, confirmMenu),
            ("removing", removingModel, removingMenu),
            ("error", errorModel, errorMenu),
        ]
    }
}
