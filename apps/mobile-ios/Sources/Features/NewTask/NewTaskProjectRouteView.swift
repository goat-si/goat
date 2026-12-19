import SwiftUI

/// Choose project with RN's Add new project: the 12C Add project flow opens as a sheet (its views carry their own
/// navigation stack, so they cannot be pushed into the navigator's), and its hand-off opens the new project's draft.
struct NewTaskProjectRouteView: View {
    let flow: NewTaskFlowStore
    let defaultMachine: Bool
    let retargetDraftId: String?
    let projectsClient: (any ProjectsManagerClient)?
    let onBack: () -> Void
    let open: (GoatRoute) -> Void
    @State private var addProject: ProjectsManagerViewModel?

    var body: some View {
        NewTaskProjectScreen(
            flow: flow,
            defaultMachine: defaultMachine,
            onBack: onBack,
            onOpenDraft: open,
            onAddProject: projectsClient.map { client in { addProject = ProjectsManagerViewModel(client: client) } },
            retargetDraftId: .some(retargetDraftId)
        )
        .sheet(isPresented: Binding(get: { addProject != nil }, set: { if !$0 { addProject = nil } })) {
            if let addProject {
                AddProjectSourceView(viewModel: addProject, onOpenNewTaskDraft: { handoff in
                    self.addProject = nil
                    open(NewTaskDestinations.handOff(handoff, flow: flow))
                })
            }
        }
    }
}

extension NewTaskDestinations {
    /// The Add project hand-off (#6549 `NewTaskDraftHandoff`, RN `openNewTaskDraft`): the new or cloning project's draft.
    static func handOff(_ handoff: NewTaskDraftHandoff, flow: NewTaskFlowStore) -> GoatRoute {
        flow.openDraft(from: handoff)
    }
}
