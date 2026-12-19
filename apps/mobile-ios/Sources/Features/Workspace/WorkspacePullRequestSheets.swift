import SwiftUI

/// Keeps one `PullRequestsViewModel` for the life of the Pull requests sheet.
struct WorkspacePullRequestsSheet: View {
    @State private var viewModel: PullRequestsViewModel
    let onJumpToDiff: (PrDetailItem) -> Void

    init(client: any GoatCoreClientProtocol, onJumpToDiff: @escaping (PrDetailItem) -> Void) {
        _viewModel = State(initialValue: PullRequestsViewModel(client: client))
        self.onJumpToDiff = onJumpToDiff
    }

    var body: some View {
        PullRequestsView(viewModel: viewModel, onJumpToDiff: onJumpToDiff)
    }
}

/// Keeps one `DiffViewerViewModel` for the diff opened from a Pull request.
struct WorkspacePullRequestDiffSheet: View {
    @State private var viewModel: DiffViewerViewModel

    init(threadID: String, initialFilePath: String?, client: any GoatCoreClientProtocol) {
        _viewModel = State(
            initialValue: DiffViewerViewModel(
                threadID: threadID,
                initialScope: .branchBase,
                initialFilePath: initialFilePath,
                client: client
            )
        )
    }

    var body: some View {
        DiffViewerView(viewModel: viewModel)
    }
}
