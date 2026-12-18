import SwiftUI

/// Root SwiftUI container connecting `GoatAppIdentity`, `ProtectedDataGate`, `GoatCoreClientProtocol`,
/// and `WorkspaceShellView`.
public struct GoatAppRootView: View {
    @Environment(\.colorScheme) private var colorScheme
    @State private var workspaceViewModel: WorkspaceViewModel

    public init(
        client: any GoatCoreClientProtocol = UnconfiguredGoatCoreClient(),
        identity: GoatAppIdentity = .current(),
        protectedDataGate: ProtectedDataGate? = nil
    ) {
        _workspaceViewModel = State(
            initialValue: WorkspaceViewModel(
                client: client,
                identity: identity,
                protectedDataGate: protectedDataGate
            )
        )
    }

    public var body: some View {
        let palette = GoatColorPalette.resolved(for: colorScheme)
        WorkspaceShellView(viewModel: workspaceViewModel)
            .environment(\.goatPalette, palette)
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
