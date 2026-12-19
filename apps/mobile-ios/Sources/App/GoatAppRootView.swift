import SwiftUI

/// Root SwiftUI container connecting `GoatAppIdentity`, `ProtectedDataGate`, shared `BootstrapCutoverGate`,
/// `GoatCoreClientProtocol`, and `WorkspaceShellView`.
public struct GoatAppRootView: View {
    @Environment(\.colorScheme) private var systemColorScheme
    @Environment(\.scenePhase) private var scenePhase
    @State private var workspaceViewModel: WorkspaceViewModel
    @State private var draftLifecycleObserver: ComposerDraftLifecycleObserver
    private let draftStore: ComposerDraftStore

    public init(
        client: any GoatCoreClientProtocol = UnconfiguredGoatCoreClient(),
        identity: GoatAppIdentity = .current(),
        protectedDataGate: ProtectedDataGate? = nil,
        cutoverGate: BootstrapCutoverGate? = nil,
        migrator: LegacyExpoSecureStoreMigrator? = nil,
        draftStore: ComposerDraftStore = .live
    ) {
        let resolvedGate = cutoverGate ?? migrator.map { BootstrapCutoverGate(migrator: $0) }
        let workspace = WorkspaceViewModel(
            client: client,
            identity: identity,
            protectedDataGate: protectedDataGate,
            cutoverGate: resolvedGate
        )
        GoatAppDestinations.register(into: workspace.navigator.registry, workspace: workspace)
        _workspaceViewModel = State(initialValue: workspace)
        self.draftStore = draftStore
        _draftLifecycleObserver = State(initialValue: ComposerDraftLifecycleObserver(store: draftStore))
    }

    public var body: some View {
        // Settings > Appearance (device preferences): color scheme and the theme per appearance.
        let appearance = SettingsPreferences.app.document.appearance
        let resolvedScheme = appearance.colorScheme ?? systemColorScheme
        let palette = GoatColorPalette.resolved(theme: appearance.theme(for: resolvedScheme), for: resolvedScheme)
        WorkspaceShellView(viewModel: workspaceViewModel)
            .environment(\.goatPalette, palette)
            .preferredColorScheme(appearance.colorScheme)
            .settingsTextSize(appearance.dynamicTypeSize)
            .tint(palette.focus.color)
            .settingsMemoryUndoObserver(workspace: workspaceViewModel)
            .onChange(of: scenePhase) { _, phase in
                ComposerDraftLifecycle.handleScenePhaseChange(phase, store: draftStore)
            }
            // RN app links (`App.tsx:231-257`): goat2://inbox, goat2://threads/<machine>/<thread>, settings/...
            .onOpenURL { url in
                workspaceViewModel.navigator.open(url: url)
            }
    }
}

#if DEBUG
#Preview("GOAT 2 Native — Dark") {
    GoatAppRootView(client: PreviewGoatCoreClient(), identity: .preview)
        .preferredColorScheme(.dark)
}

#Preview("GOAT 2 Native — Light") {
    GoatAppRootView(client: PreviewGoatCoreClient(), identity: .preview)
        .preferredColorScheme(.light)
}
#endif
