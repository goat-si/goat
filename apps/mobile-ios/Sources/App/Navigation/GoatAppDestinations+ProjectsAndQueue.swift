import SwiftUI

extension GoatAppDestinations {
    /// Registers the Add Project suite (`.addProject`, `.addProjectNew`, `.addProjectLocal`,
    /// `.addProjectRepository`, `.addProjectDestination`) and the `.threadQueue` sheet so no
    /// live route hits an unregistered navigator refusal.
    @MainActor
    static func registerProjectsAndQueue(into registry: GoatDestinationRegistry, workspace: WorkspaceViewModel) {
        let makeViewModel: @MainActor () -> ProjectsManagerViewModel = { [weak workspace] in
            guard let workspace else {
                return ProjectsManagerViewModel(client: PreviewProjectsManagerClient())
            }
            if workspace.client is PreviewGoatCoreClient {
                return ProjectsManagerViewModel(client: PreviewProjectsManagerClient())
            }
            return ProjectsManagerViewModel(
                client: DeferredLiveProjectsManagerClient(client: workspace.client),
                folderBrowsingClient: LiveProjectFolderBrowsingClient(client: workspace.client)
            )
        }

        let connectHub: @MainActor () -> Void = { [weak workspace] in
            guard let workspace else { return }
            workspace.navigator.navigate(.connectionsNew(.none))
        }

        let openDraft: @MainActor (NewTaskDraftHandoff) -> Void = { [weak workspace] handoff in
            guard let workspace else { return }
            workspace.navigator.dismissPresentation()
            if let handler = workspace.openNewTaskDraft {
                handler(handoff)
            }
            Task { await workspace.refresh() }
        }

        let navigateRoute: @MainActor (GoatRoute) -> Void = { [weak workspace] route in
            workspace?.navigator.navigate(route)
        }

        let makeViewModelWithEnv: @MainActor (String?) -> ProjectsManagerViewModel = { envID in
            let vm = makeViewModel()
            if let envID = envID?.trimmingCharacters(in: .whitespacesAndNewlines), !envID.isEmpty {
                vm.selectedEnvironmentID = envID
            }
            return vm
        }

        registry.register(.addProject) { _ in
            AddProjectStatefulHost(makeViewModel: makeViewModel) { vm in
                AddProjectSourceView(
                    viewModel: vm,
                    onConnectHub: connectHub,
                    onOpenNewTaskDraft: openDraft,
                    onNavigate: navigateRoute
                )
            }
        }
        registry.register(.addProjectNew) { route in
            let envID: String? = {
                if case .addProjectNew(let params) = route { return params.values["environmentId"] }
                return nil
            }()
            AddProjectStatefulHost(makeViewModel: { makeViewModelWithEnv(envID) }) { vm in
                AddProjectNewView(viewModel: vm, onConnectHub: connectHub, onOpenNewTaskDraft: openDraft)
            }
        }
        registry.register(.addProjectLocal) { route in
            let envID: String? = {
                if case .addProjectLocal(let params) = route { return params.values["environmentId"] }
                return nil
            }()
            AddProjectStatefulHost(makeViewModel: { makeViewModelWithEnv(envID) }) { vm in
                AddProjectLocalView(viewModel: vm, onConnectHub: connectHub, onOpenNewTaskDraft: openDraft)
            }
        }
        registry.register(.addProjectRepository) { route in
            let params: GoatRouteParams = {
                if case .addProjectRepository(let p) = route { return p }
                return .none
            }()
            let providerID = params.values["providerId"]
            let envID = params.values["environmentId"]
            AddProjectStatefulHost(makeViewModel: { makeViewModelWithEnv(envID) }) { vm in
                AddProjectRepositoryView(
                    viewModel: vm,
                    providerID: providerID,
                    onConnectHub: connectHub,
                    onOpenNewTaskDraft: openDraft,
                    onNavigate: navigateRoute
                )
            }
        }
        registry.register(.addProjectDestination) { route in
            let parsed = AddProjectDestinationRouteParams.parse(from: route)
            AddProjectStatefulHost(makeViewModel: { makeViewModelWithEnv(parsed.environmentID) }) { vm in
                AddProjectDestinationView(
                    viewModel: vm,
                    remoteURL: parsed.remoteURL,
                    repositoryTitle: parsed.repositoryTitle,
                    onConnectHub: connectHub,
                    onOpenNewTaskDraft: openDraft
                )
            }
        }

        registry.register(.threadQueue) { [weak workspace] route in
            if let workspace, case .threadQueue(let ref) = route {
                let machineID = ref.environmentId.isEmpty ? nil : ref.environmentId
                ThreadQueueSheetView(model: ThreadQueueSheetModel(
                    client: workspace.client,
                    threadID: machineID.map { HostScopedThreadID.format(environmentID: $0, threadID: ref.threadId) } ?? ref.threadId,
                    machineID: machineID
                ))
            }
        }
    }
}

internal struct AddProjectDestinationRouteParams: Sendable, Equatable {
    let environmentID: String?
    let remoteURL: String
    let repositoryTitle: String

    static func parse(from route: GoatRoute) -> AddProjectDestinationRouteParams {
        guard case .addProjectDestination(let params) = route else {
            return AddProjectDestinationRouteParams(environmentID: nil, remoteURL: "", repositoryTitle: "")
        }
        let nonEmpty: (String) -> String? = { key in
            guard let raw = params.values[key]?.trimmingCharacters(in: .whitespacesAndNewlines),
                  !raw.isEmpty else { return nil }
            return raw
        }
        let envID = nonEmpty("environmentId")
        let remoteURL = nonEmpty("remoteUrl") ?? nonEmpty("remoteURL") ?? ""
        let title = nonEmpty("repositoryTitle") ?? nonEmpty("repositoryName") ?? remoteURL
        return AddProjectDestinationRouteParams(
            environmentID: envID,
            remoteURL: remoteURL,
            repositoryTitle: title
        )
    }
}

private struct AddProjectStatefulHost<Content: View>: View {
    @State private var viewModel: ProjectsManagerViewModel
    private let content: (ProjectsManagerViewModel) -> Content

    init(
        makeViewModel: @MainActor () -> ProjectsManagerViewModel,
        @ViewBuilder content: @escaping (ProjectsManagerViewModel) -> Content
    ) {
        _viewModel = State(initialValue: makeViewModel())
        self.content = content
    }

    var body: some View {
        content(viewModel)
    }
}
