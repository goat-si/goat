import SwiftUI

/// The open card of a listed request. It reads the request from its thread when the list carries only a summary.
struct InboxExpandedBody: View {
    @Bindable var viewModel: InboxViewModel
    /// As the list has it.
    let item: InboxDecisionItem
    let queue: [InboxDecisionItem]
    let routes: InboxRoutes
    let client: any GoatCoreClientProtocol
    let onRefresh: @MainActor () async -> Void
    let onOpenThread: () -> Void
    var presentation: InboxBodyPresentation = .row

    var body: some View {
        InboxRequestCard(
            viewModel: viewModel, item: viewModel.presented(item, client: client), access: viewModel.access(for: item, client: client),
            queue: queue, routes: routes, client: client, onRefresh: onRefresh, onOpenThread: onOpenThread,
            onRetry: { Task { await viewModel.loadRequest(item, client: client) } }, presentation: presentation
        )
        .task(id: viewModel.requestKey(for: item, client: client)) { await viewModel.loadRequest(item, client: client) }
        .onReceive(NotificationCenter.default.publisher(for: .goatLiveWorkspaceDidChange).receive(on: DispatchQueue.main)) { _ in
            viewModel.refreshAccess()
        }
    }
}
