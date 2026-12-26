import SwiftUI

// RN entry: apps/mobile/src/Stack.tsx:842 AddProject.
// AddProjectScreen.tsx source :272, new :686, local :960, repository :437, destination :1025.

enum AddProjectRoute: Hashable {
    case newProject
    case localFolder
    case repository(providerID: String?)
    case destination(remoteURL: String, repositoryTitle: String)
}

public struct AddProjectSourceView: View {
    @Bindable public var viewModel: ProjectsManagerViewModel
    public var onConnectHub: () -> Void
    public var onOpenNewTaskDraft: (NewTaskDraftHandoff) -> Void
    public var onNavigate: ((GoatRoute) -> Void)?
    @State private var inlinePath: [AddProjectRoute] = []

    public init(
        viewModel: ProjectsManagerViewModel,
        onConnectHub: @escaping () -> Void = {},
        onOpenNewTaskDraft: @escaping (NewTaskDraftHandoff) -> Void = { _ in },
        onNavigate: ((GoatRoute) -> Void)? = nil
    ) {
        self.viewModel = viewModel
        self.onConnectHub = onConnectHub
        self.onOpenNewTaskDraft = onOpenNewTaskDraft
        self.onNavigate = onNavigate
    }

    public var body: some View {
        Group {
            if let onNavigate {
                AddProjectSourcePage(
                    viewModel: viewModel,
                    onConnectHub: onConnectHub,
                    onSelectRoute: { route in
                        onNavigate(addProjectGoatRoute(for: route, environmentID: viewModel.selectedEnvironmentID))
                    }
                )
            } else {
                NavigationStack(path: $inlinePath) {
                    AddProjectSourcePage(
                        viewModel: viewModel,
                        onConnectHub: onConnectHub,
                        onSelectRoute: { inlinePath.append($0) }
                    )
                    .navigationDestination(for: AddProjectRoute.self) { route in
                        addProjectDestination(
                            route,
                            viewModel: viewModel,
                            onOpenDestination: { remoteURL, repositoryTitle in
                                inlinePath.append(.destination(remoteURL: remoteURL, repositoryTitle: repositoryTitle))
                            },
                            onConnectHub: onConnectHub
                        )
                    }
                }
            }
        }
        .addProjectDraftHandoff(viewModel, onOpenNewTaskDraft)
    }
}

public struct AddProjectNewView: View {
    @Bindable public var viewModel: ProjectsManagerViewModel
    public var onConnectHub: () -> Void
    public var onOpenNewTaskDraft: (NewTaskDraftHandoff) -> Void

    public init(
        viewModel: ProjectsManagerViewModel,
        onConnectHub: @escaping () -> Void = {},
        onOpenNewTaskDraft: @escaping (NewTaskDraftHandoff) -> Void = { _ in }
    ) {
        self.viewModel = viewModel
        self.onConnectHub = onConnectHub
        self.onOpenNewTaskDraft = onOpenNewTaskDraft
    }

    public var body: some View {
        AddProjectNewPage(viewModel: viewModel, onConnectHub: onConnectHub)
            .addProjectDraftHandoff(viewModel, onOpenNewTaskDraft)
    }
}

public struct AddProjectLocalView: View {
    @Bindable public var viewModel: ProjectsManagerViewModel
    public var onConnectHub: () -> Void
    public var onOpenNewTaskDraft: (NewTaskDraftHandoff) -> Void

    public init(
        viewModel: ProjectsManagerViewModel,
        onConnectHub: @escaping () -> Void = {},
        onOpenNewTaskDraft: @escaping (NewTaskDraftHandoff) -> Void = { _ in }
    ) {
        self.viewModel = viewModel
        self.onConnectHub = onConnectHub
        self.onOpenNewTaskDraft = onOpenNewTaskDraft
    }

    public var body: some View {
        AddProjectLocalPage(viewModel: viewModel, onConnectHub: onConnectHub)
            .addProjectDraftHandoff(viewModel, onOpenNewTaskDraft)
    }
}

public struct AddProjectRepositoryView: View {
    @Bindable public var viewModel: ProjectsManagerViewModel
    public var providerID: String?
    public var onConnectHub: () -> Void
    public var onOpenNewTaskDraft: (NewTaskDraftHandoff) -> Void
    public var onNavigate: ((GoatRoute) -> Void)?
    @State private var inlinePath: [AddProjectRoute] = []

    public init(
        viewModel: ProjectsManagerViewModel,
        providerID: String? = nil,
        onConnectHub: @escaping () -> Void = {},
        onOpenNewTaskDraft: @escaping (NewTaskDraftHandoff) -> Void = { _ in },
        onNavigate: ((GoatRoute) -> Void)? = nil
    ) {
        self.viewModel = viewModel
        self.providerID = providerID
        self.onConnectHub = onConnectHub
        self.onOpenNewTaskDraft = onOpenNewTaskDraft
        self.onNavigate = onNavigate
    }

    public var body: some View {
        Group {
            if let onNavigate {
                AddProjectRepositoryPage(
                    viewModel: viewModel,
                    providerID: providerID,
                    onOpenDestination: { remoteURL, repositoryTitle in
                        let step = AddProjectRoute.destination(remoteURL: remoteURL, repositoryTitle: repositoryTitle)
                        onNavigate(addProjectGoatRoute(for: step, environmentID: viewModel.selectedEnvironmentID))
                    },
                    onConnectHub: onConnectHub
                )
            } else {
                NavigationStack(path: $inlinePath) {
                    AddProjectRepositoryPage(
                        viewModel: viewModel,
                        providerID: providerID,
                        onOpenDestination: { remoteURL, repositoryTitle in
                            inlinePath.append(.destination(remoteURL: remoteURL, repositoryTitle: repositoryTitle))
                        },
                        onConnectHub: onConnectHub
                    )
                    .navigationDestination(for: AddProjectRoute.self) { route in
                        addProjectDestination(
                            route,
                            viewModel: viewModel,
                            onOpenDestination: { remoteURL, repositoryTitle in
                                inlinePath.append(.destination(remoteURL: remoteURL, repositoryTitle: repositoryTitle))
                            },
                            onConnectHub: onConnectHub
                        )
                    }
                }
            }
        }
        .addProjectDraftHandoff(viewModel, onOpenNewTaskDraft)
    }
}

// RN: AddProjectScreen.tsx:193-211 and useConnectHubEntryLabel.ts:16.
struct AddProjectUnavailableEnvironment: View {
    @Environment(\.locale) private var locale
    private func localized(_ text: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(text, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }
    @Environment(\.goatPalette) private var palette
    var onConnectHub: () -> Void

    var body: some View {
        VStack(spacing: 12) {
            Text(localized("Environment unavailable"))
                .font(.headline)
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.center)
            Text(localized("Start or reconnect an environment before adding a project."))
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
            GoatPrimaryButton(localized("Connect hub"), action: onConnectHub)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 8)
    }
}

struct ProjectInlineMessage: View {
    @Environment(\.goatPalette) private var palette
    var text: String
    var tone: Tone
    enum Tone { case danger, muted }

    var body: some View {
        Text(text)
            .font(.subheadline)
            .foregroundStyle(tone == .danger ? palette.danger.color : palette.foregroundMuted.color)
            .frame(maxWidth: .infinity, alignment: .leading)
            .fixedSize(horizontal: false, vertical: true)
    }
}

extension View {
    func addProjectScreen(_ title: String, palette: GoatColorPalette) -> some View {
        modifier(AddProjectScreenChrome(title: title, palette: palette))
    }

    func projectFailureAlert(_ viewModel: ProjectsManagerViewModel) -> some View {
        modifier(ProjectFailureAlert(viewModel: viewModel))
    }

    func projectActionRow() -> some View {
        listRowBackground(Color.clear)
            .listRowInsets(EdgeInsets(top: 8, leading: 0, bottom: 8, trailing: 0))
    }

    func projectPathKeyboard() -> some View {
        modifier(ProjectPathKeyboard())
    }
}

private struct AddProjectScreenChrome: ViewModifier {
    var title: String
    var palette: GoatColorPalette

    func body(content: Content) -> some View {
        insetGroupedList(content)
            .navigationTitle(title)
            .projectInlineNavigationTitle()
            .projectNavigationTitleInk(title, palette: palette)
            .scrollContentBackground(.hidden)
            .background(palette.screen.color)
            .tint(palette.primary.color)
            .listRowSeparatorTint(palette.border.color)
    }

    @ViewBuilder
    private func insetGroupedList(_ content: Content) -> some View {
        #if os(iOS)
        content.listStyle(.insetGrouped)
        #else
        content
        #endif
    }
}

// RN: use-create-project.ts:169-170, :207-208, :239-242. Dialog.alert defaults to OK.
private struct ProjectFailureAlert: ViewModifier {
    @Bindable var viewModel: ProjectsManagerViewModel

    func body(content: Content) -> some View {
        content.alert(
            viewModel.alert?.title ?? "",
            isPresented: Binding(
                get: { viewModel.alert != nil },
                set: { showing in if !showing { viewModel.dismissAlert() } }
            )
        ) {
            Button(GoatL10n.sourceText("OK"), role: .cancel) { viewModel.dismissAlert() }
        } message: {
            Text(viewModel.alert?.message ?? "")
        }
    }
}

private struct ProjectNavigationTitleInk: ViewModifier {
    let title: String
    let palette: GoatColorPalette

    @ViewBuilder
    func body(content: Content) -> some View {
        #if os(iOS)
        content.toolbar {
            ToolbarItem(placement: .principal) {
                Text(title).font(.headline).foregroundStyle(palette.foreground.color)
            }
        }
        #else
        content
        #endif
    }
}

extension View {
    fileprivate func projectNavigationTitleInk(_ title: String, palette: GoatColorPalette) -> some View {
        modifier(ProjectNavigationTitleInk(title: title, palette: palette))
    }
}

private struct ProjectPathKeyboard: ViewModifier {
    @Environment(\.goatPalette) private var palette

    func body(content: Content) -> some View {
        content
            .font(.body)
            .foregroundStyle(palette.foreground.color)
            .autocorrectionDisabled()
            .submitLabel(.done)
            .projectASCIIKeyboard()
    }
}

extension View {
    @ViewBuilder
    func projectInlineNavigationTitle() -> some View {
        #if os(iOS)
        self.navigationBarTitleDisplayMode(.inline)
        #else
        self
        #endif
    }

    @ViewBuilder
    func projectASCIIKeyboard() -> some View {
        #if os(iOS)
        self.textInputAutocapitalization(.never).keyboardType(.asciiCapable)
        #else
        self
        #endif
    }
}

@MainActor
func selectedAddEnvironment(_ viewModel: ProjectsManagerViewModel) -> AddProjectEnvironment? {
    viewModel.environments.first { $0.id == viewModel.selectedEnvironmentID }
}

func addProjectRoute(for kind: AddProjectSourceKind) -> AddProjectRoute {
    switch kind {
    case .newProject: .newProject
    case .localFolder: .localFolder
    case .gitURL: .repository(providerID: nil)
    case .provider(let id): .repository(providerID: id)
    }
}

func addProjectSymbol(for kind: AddProjectSourceKind) -> String? {
    switch kind {
    case .newProject: "plus"
    case .localFolder: "folder.badge.plus"
    case .gitURL: "link"
    case .provider: nil
    }
}

func addProjectGoatRoute(for route: AddProjectRoute, environmentID: String?) -> GoatRoute {
    var baseParams: [String: String] = [:]
    if let environmentID, !environmentID.isEmpty {
        baseParams["environmentId"] = environmentID
    }
    switch route {
    case .newProject:
        return .addProjectNew(GoatRouteParams(baseParams))
    case .localFolder:
        return .addProjectLocal(GoatRouteParams(baseParams))
    case .repository(let providerID):
        if let providerID, !providerID.isEmpty {
            baseParams["providerId"] = providerID
        }
        return .addProjectRepository(GoatRouteParams(baseParams))
    case .destination(let remoteURL, let repositoryTitle):
        baseParams["remoteUrl"] = remoteURL
        baseParams["repositoryTitle"] = repositoryTitle
        return .addProjectDestination(GoatRouteParams(baseParams))
    }
}

public struct AddProjectDestinationView: View {
    @Bindable public var viewModel: ProjectsManagerViewModel
    public var remoteURL: String
    public var repositoryTitle: String
    public var onConnectHub: () -> Void
    public var onOpenNewTaskDraft: (NewTaskDraftHandoff) -> Void

    public init(
        viewModel: ProjectsManagerViewModel,
        remoteURL: String,
        repositoryTitle: String,
        onConnectHub: @escaping () -> Void = {},
        onOpenNewTaskDraft: @escaping (NewTaskDraftHandoff) -> Void = { _ in }
    ) {
        self.viewModel = viewModel
        self.remoteURL = remoteURL
        self.repositoryTitle = repositoryTitle
        self.onConnectHub = onConnectHub
        self.onOpenNewTaskDraft = onOpenNewTaskDraft
    }

    public var body: some View {
        AddProjectDestinationPage(
            viewModel: viewModel,
            remoteURL: remoteURL,
            repositoryTitle: repositoryTitle,
            onConnectHub: onConnectHub
        )
        .addProjectDraftHandoff(viewModel, onOpenNewTaskDraft)
    }
}

// RN: apps/mobile/src/features/projects/AddProjectScreen.tsx:193-208.
@MainActor
@ViewBuilder
func addProjectDestination(
    _ route: AddProjectRoute,
    viewModel: ProjectsManagerViewModel,
    onOpenDestination: @escaping (_ remoteURL: String, _ repositoryTitle: String) -> Void,
    onConnectHub: @escaping () -> Void
) -> some View {
    switch route {
    case .newProject:
        AddProjectNewPage(viewModel: viewModel, onConnectHub: onConnectHub)
    case .localFolder:
        AddProjectLocalPage(viewModel: viewModel, onConnectHub: onConnectHub)
    case .repository(let providerID):
        AddProjectRepositoryPage(
            viewModel: viewModel,
            providerID: providerID,
            onOpenDestination: onOpenDestination,
            onConnectHub: onConnectHub
        )
    case .destination(let remoteURL, let repositoryTitle):
        AddProjectDestinationPage(
            viewModel: viewModel,
            remoteURL: remoteURL,
            repositoryTitle: repositoryTitle,
            onConnectHub: onConnectHub
        )
    }
}

// RN: AddProjectScreen.tsx:272-427.
struct AddProjectSourcePage: View {
    @Environment(\.locale) private var locale
    private func localized(_ text: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(text, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: ProjectsManagerViewModel
    var onConnectHub: () -> Void = {}
    var onSelectRoute: (AddProjectRoute) -> Void = { _ in }
    @State private var awaitedLoad = false

    private var environment: AddProjectEnvironment? { selectedAddEnvironment(viewModel) }

    var body: some View {
        Form {
            if shouldShowAddProjectEnvironments(viewModel.environments, selectedID: viewModel.selectedEnvironmentID) {
                environmentSection
            }
            if let environment {
                sourceSection(environment)
            } else if awaitedLoad || !viewModel.environments.isEmpty {
                Section { AddProjectUnavailableEnvironment(onConnectHub: onConnectHub) }
            }
        }
        .addProjectScreen(localized("Add project"), palette: palette)
        .projectFailureAlert(viewModel)
        .task {
            if viewModel.environments.isEmpty { await viewModel.refresh() }
            awaitedLoad = true
        }
    }

    // RN: AddProjectScreen.tsx:301-340.
    private var environmentSection: some View {
        Section(localized("Environments")) {
            ForEach(viewModel.environments) { env in
                Button {
                    viewModel.selectedEnvironmentID = env.id
                } label: {
                    HStack(spacing: 12) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(env.label)
                                .font(.body)
                                .foregroundStyle(palette.foreground.color)
                            if !env.isConnected {
                                Text(localized("Offline"))
                                    .font(.subheadline)
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        if env.id == viewModel.selectedEnvironmentID {
                            Image(systemName: "checkmark")
                                .font(.body.weight(.semibold))
                                .foregroundStyle(palette.icon.color)
                                .accessibilityHidden(true)
                        }
                    }
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                }
                .buttonStyle(.plain)
                .disabled(!env.isConnected)
                .accessibilityAddTraits(env.id == viewModel.selectedEnvironmentID ? .isSelected : [])
            }
        }
    }

    // RN: AddProjectScreen.tsx:346-418. Rows from addProjectSourceRows.
    private func sourceSection(_ environment: AddProjectEnvironment) -> some View {
        Section {
            ForEach(addProjectSourceRows(for: environment), id: \.kind) { row in
                Button {
                    onSelectRoute(addProjectRoute(for: row.kind))
                } label: {
                    HStack(spacing: 12) {
                        if let symbol = addProjectSymbol(for: row.kind) {
                            Image(systemName: symbol)
                                .font(.body)
                                .foregroundStyle(palette.icon.color)
                                .frame(width: 24)
                        }
                        VStack(alignment: .leading, spacing: 2) {
                            Text(row.title)
                                .font(.body)
                                .foregroundStyle(palette.foreground.color)
                            if !row.subtitle.isEmpty {
                                Text(row.subtitle)
                                    .font(.subheadline)
                                    .foregroundStyle(palette.foregroundMuted.color)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        Image(systemName: "chevron.right")
                            .font(.footnote.weight(.semibold))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .accessibilityHidden(true)
                    }
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                }
                .buttonStyle(.plain)
                .disabled(!row.isEnabled)
            }
        }
    }
}

/// Hands a pending new task draft to the host once (RN openNewTaskDraft), then clears it.
private struct AddProjectDraftHandoff: ViewModifier {
    @Bindable var viewModel: ProjectsManagerViewModel
    let open: (NewTaskDraftHandoff) -> Void

    func body(content: Content) -> some View {
        content.onChange(of: viewModel.draftHandoff) { _, handoff in
            guard let handoff else { return }
            viewModel.consumeDraftHandoff()
            open(handoff)
        }
    }
}

extension View {
    func addProjectDraftHandoff(_ viewModel: ProjectsManagerViewModel, _ open: @escaping (NewTaskDraftHandoff) -> Void) -> some View {
        modifier(AddProjectDraftHandoff(viewModel: viewModel, open: open))
    }
}
