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
                ThreadQueueRouteSheetView(ref: ref, workspace: workspace)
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

/// Live queued-messages sheet for `.threadQueue` (`ThreadQueue` route).
private struct ThreadQueueRouteSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Environment(\.locale) private var locale
    let ref: GoatThreadRef
    let workspace: WorkspaceViewModel
    @State private var detail: ThreadDetailSnapshot?
    @State private var isLoading = true
    @State private var errorMessage: String?

    private var scopedThreadID: String {
        ref.environmentId.isEmpty
            ? ref.threadId
            : HostScopedThreadID.format(environmentID: ref.environmentId, threadID: ref.threadId)
    }

    var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        Group {
            if isLoading && detail == nil {
                GoatLoadingSkeletonView(label: GoatL10n.sourceText("Loading queue", locale: locale), rowCount: 3)
            } else if let errorMessage, detail == nil {
                GoatErrorStateView(title: GoatL10n.sourceText("Queue unavailable", locale: locale), message: errorMessage) {
                    Task { await reload() }
                }
            } else if let entries = detail?.outboxEntries, !entries.isEmpty {
                List {
                    ForEach(entries) { entry in
                        VStack(alignment: .leading, spacing: 6) {
                            Text(entry.text.isEmpty ? GoatL10n.sourceText("Queued attachment", locale: locale) : entry.text)
                                .font(.body)
                                .foregroundStyle(palette.foreground.color)
                                .lineLimit(4)
                            HStack(spacing: 12) {
                                Text(QueuedMessagePresentation.statusLabel(for: entry))
                                    .font(.caption)
                                    .foregroundStyle(palette.foregroundMuted.color)
                                Spacer()
                                Button(GoatL10n.sourceText("Retry", locale: locale)) {
                                    Task {
                                        do {
                                            _ = try await workspace.client.retryOutboxMessage(entryID: entry.id)
                                            errorMessage = nil
                                            await reload()
                                        } catch {
                                            errorMessage = error.localizedDescription
                                        }
                                    }
                                }
                                .font(.caption.weight(.medium))
                                Button(GoatL10n.sourceText("Cancel", locale: locale), role: .destructive) {
                                    Task {
                                        do {
                                            try await workspace.client.cancelOutboxMessage(entryID: entry.id)
                                            errorMessage = nil
                                            await reload()
                                        } catch {
                                            errorMessage = error.localizedDescription
                                        }
                                    }
                                }
                                .font(.caption.weight(.medium))
                            }
                        }
                        .padding(.vertical, 4)
                    }
                }
                #if os(iOS)
                .listStyle(.insetGrouped)
                #endif
            } else {
                VStack(spacing: 10) {
                    Image(systemName: "tray")
                        .font(.title2)
                        .foregroundStyle(palette.foregroundMuted.color)
                    Text(GoatL10n.sourceText("No queued messages", locale: locale))
                        .font(.headline)
                        .foregroundStyle(palette.foreground.color)
                    Text(GoatL10n.sourceText("Follow-ups you queue while the agent is busy appear here.", locale: locale))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .multilineTextAlignment(.center)
                }
                .padding(24)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.screen.color.ignoresSafeArea())
        .navigationTitle(GoatL10n.sourceText("Queued messages", locale: locale))
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .toolbar {
            ToolbarItem(placement: .confirmationAction) {
                Button(GoatL10n.sourceText("Done", locale: locale)) { dismiss() }
            }
        }
        .task { await reload() }
    }

    private func reload() async {
        isLoading = true
        defer { isLoading = false }
        do {
            detail = try await workspace.client.loadThreadDetail(
                threadID: scopedThreadID,
                machineID: ref.environmentId.isEmpty ? nil : ref.environmentId
            )
            errorMessage = nil
        } catch {
            errorMessage = error.localizedDescription
        }
    }
}
