import SwiftUI

/// Entry-seam view factory that `M3-INT` plugs into shell navigation in <= 5 lines:
///
/// ```swift
/// if let route = M4BRouteRegistry.resolve(path: path) {
///     M4BScreenFactory.makeView(for: route, clients: m4bClients, onBack: onBack)
/// }
/// ```
public enum M4BScreenFactory {
    /// Builds the interactive SwiftUI screen for any `M4BRoute`.
    @MainActor
    @ViewBuilder
    public static func makeView(
        for route: M4BRoute,
        clients: M4BParityClients,
        onBack: (() -> Void)? = nil
    ) -> some View {
        switch route {
        case .gitWrite:
            GitWriteScreen(client: clients.gitWrite, onBack: onBack)
        case .notes:
            NotesScreen(client: clients.notes, onBack: onBack)
        case .memory:
            MemoryScreen(client: clients.memory, onBack: onBack)
        case .mediaStudio:
            MediaStudioScreen(client: clients.mediaStudio, onBack: onBack)
        case .liveView:
            LiveViewScreen(client: clients.liveView, onBack: onBack)
        }
    }

    /// Convenience host wrapper resolving a raw route path string into an `M4BRoute` screen,
    /// rendering an honest recoverable fallback if an unknown path is supplied.
    @MainActor
    @ViewBuilder
    public static func makeView(
        path: String,
        clients: M4BParityClients,
        onBack: (() -> Void)? = nil
    ) -> some View {
        if let route = M4BRouteRegistry.resolve(path: path) {
            makeView(for: route, clients: clients, onBack: onBack)
        } else {
            GoatErrorStateView(
                symbolName: "questionmark.square.dashed",
                title: "Surface not found",
                message: "Route '\(path)' is not registered in M4BRouteRegistry.",
                retryTitle: "Back",
                onRetry: { onBack?() }
            )
        }
    }
}
