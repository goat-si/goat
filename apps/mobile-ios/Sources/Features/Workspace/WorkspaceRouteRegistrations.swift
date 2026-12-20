import SwiftUI

extension WorkspaceViewModel {
    /// Screens the workspace itself opens before their owning lanes register their own: an existing thread
    /// opens `ThreadDetailView`. A registration made later in `GoatAppDestinations` replaces it.
    /// Thread drafts are not drawn here (they stay unregistered until the draft screen lands).
    func registerWorkspaceRoutes() {
        navigator.registry.registerPartial(.thread) { [weak self] route in
            guard let self, case .thread(.existing(let ref)) = route else { return nil }
            let machineID = ref.environmentId.isEmpty ? nil : ref.environmentId
            return AnyView(
                ThreadDetailView(
                    viewModel: self.detailViewModel(for: ref.threadId, machineID: machineID),
                    destinations: self.threadChromeDestinations(for: ref),
                    boardService: self.threadBoardService,
                    liveSurfaces: self.liveSurfaceClients
                )
            )
        }
    }
}
