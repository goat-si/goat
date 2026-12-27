import SwiftUI

/// Native SwiftUI port of RN `FullscreenThreadRouteScreen` (`apps/mobile/src/features/threads/FullscreenThreadRouteScreen.tsx`):
/// mounts the live `ThreadDetailView` inside the `.threadInspectorFullscreen` full-screen modal with a close control.
public struct ThreadInspectorFullscreenView: View {
    @Environment(\.locale) private var locale
    private let workspace: WorkspaceViewModel
    private let ref: GoatThreadRef
    private let onClose: () -> Void

    public init(
        ref: GoatThreadRef,
        workspace: WorkspaceViewModel,
        onClose: @escaping () -> Void
    ) {
        self.ref = ref
        self.workspace = workspace
        self.onClose = onClose
    }

    public var body: some View {
        let machineID = ref.environmentId.isEmpty ? nil : ref.environmentId
        ThreadDetailView(
            viewModel: workspace.detailViewModel(for: ref.threadId, machineID: machineID),
            destinations: workspace.threadChromeDestinations(for: ref),
            boardService: workspace.threadBoardService,
            liveSurfaces: workspace.liveSurfaceClients
        )
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button(action: onClose) {
                    Image(systemName: "xmark")
                        .font(.system(size: 14, weight: .semibold))
                }
                .accessibilityLabel(GoatL10n.sourceText("Close fullscreen inspector", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
            }
        }
    }
}
