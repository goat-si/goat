import SwiftUI

/// Root SwiftUI container connecting `GoatAppIdentity`, `ProtectedDataGate`, `LegacyExpoSecureStoreMigrator`,
/// `GoatCoreClientProtocol`, and `WorkspaceShellView`.
public struct GoatAppRootView: View {
    @Environment(\.colorScheme) private var systemColorScheme
    @State private var workspaceViewModel: WorkspaceViewModel

    public init(
        client: any GoatCoreClientProtocol = UnconfiguredGoatCoreClient(),
        identity: GoatAppIdentity = .current(),
        protectedDataGate: ProtectedDataGate? = nil,
        migrator: LegacyExpoSecureStoreMigrator? = nil
    ) {
        _workspaceViewModel = State(
            initialValue: WorkspaceViewModel(
                client: client,
                identity: identity,
                protectedDataGate: protectedDataGate,
                migrator: migrator
            )
        )
    }

    public var body: some View {
        let resolvedScheme = workspaceViewModel.appearancePreference.colorScheme ?? systemColorScheme
        let palette = GoatColorPalette.resolved(for: resolvedScheme)
        WorkspaceShellView(viewModel: workspaceViewModel)
            .environment(\.goatPalette, palette)
            .preferredColorScheme(workspaceViewModel.appearancePreference.colorScheme)
            .tint(palette.focus.color)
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
