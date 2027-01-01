import SwiftUI

/// Native SwiftUI port of RN `NoteStartWorkRouteScreen` (`apps/mobile/src/features/notes/NoteStartWorkRouteScreen.tsx`):
/// selects Node, Project, and optional Model, then starts a live thread from the note.
public struct NoteStartWorkView: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable var viewModel: NoteStartWorkViewModel
    private let onStarted: (GoatThreadRef) -> Void

    public init(
        viewModel: NoteStartWorkViewModel,
        onStarted: @escaping (GoatThreadRef) -> Void
    ) {
        self.viewModel = viewModel
        self.onStarted = onStarted
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var isDark: Bool {
        RNWorkspaceSurfaces.isDark(palette)
    }

    private var dangerSurface: Color {
        isDark ? GoatHexColor(hex: 0x3A1E22).color : GoatHexColor(hex: 0xFBECEF).color
    }

    public var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                Text(viewModel.path)
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)

                if let error = viewModel.errorMessage, !error.isEmpty {
                    Text(error)
                        .font(.system(size: 14, weight: .medium))
                        .foregroundStyle(palette.danger.color)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(14)
                        .background(
                            RoundedRectangle(cornerRadius: 14, style: .continuous)
                                .fill(dangerSurface)
                        )
                        .overlay(
                            RoundedRectangle(cornerRadius: 14, style: .continuous)
                                .strokeBorder(palette.danger.color.opacity(0.35), lineWidth: GoatTokens.Layout.borderWidth)
                        )
                }

                if viewModel.isLoading && viewModel.hosts.isEmpty {
                    LibraryLoadingCard(label: NotesL10n.loadingTargets(locale: effectiveLocale))
                } else {
                    nodeSection
                    projectSection
                    modelSection

                    Button {
                        Task {
                            if let ref = await viewModel.launch() {
                                onStarted(ref)
                            }
                        }
                    } label: {
                        Text(viewModel.isLaunching
                            ? NotesL10n.startingWork(locale: effectiveLocale)
                            : NotesL10n.startWork(locale: effectiveLocale))
                            .font(.system(size: 16, weight: .semibold))
                            .foregroundStyle(
                                viewModel.canLaunch ? palette.primaryForeground.color : palette.foregroundMuted.color
                            )
                            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget)
                            .background(
                                RoundedRectangle(cornerRadius: 12, style: .continuous)
                                    .fill(viewModel.canLaunch ? palette.primary.color : palette.card.color)
                            )
                            .overlay(
                                RoundedRectangle(cornerRadius: 12, style: .continuous)
                                    .strokeBorder(viewModel.canLaunch ? Color.clear : palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                            )
                    }
                    .buttonStyle(GoatPlainChromeButtonStyle())
                    .disabled(!viewModel.canLaunch)
                }
            }
            .padding(GoatTokens.Layout.screenHorizontalPadding)
            .padding(.bottom, 28)
        }
        .scrollIndicators(.hidden)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .background(palette.sheet.color.ignoresSafeArea())
        .navigationTitle(NotesL10n.startWork(locale: effectiveLocale))
        .toolbar { GoatSheetCloseItem(isEnabled: !viewModel.isLaunching) { dismiss() } }
        .interactiveDismissDisabled(viewModel.isLaunching)
        .modifier(AIDataConsentPrompt(scope: viewModel.aiDataScope))
        .onAppear { viewModel.isOnScreen = true }
        .onDisappear { viewModel.isOnScreen = false }
        .task {
            await viewModel.load()
        }
    }

    private var nodeSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(NotesL10n.nodeSectionTitle(locale: effectiveLocale))
                .font(.system(size: 16, weight: .bold))
                .foregroundStyle(palette.foreground.color)
            ForEach(viewModel.hosts) { host in
                let selected = viewModel.selectedHostID == host.id
                selectionRow(title: host.label, subtitle: nil, isSelected: selected) {
                    viewModel.selectHost(host.id)
                }
            }
        }
    }

    private var projectSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(NotesL10n.projectSectionTitle(locale: effectiveLocale))
                .font(.system(size: 16, weight: .bold))
                .foregroundStyle(palette.foreground.color)
            if viewModel.projectsForSelectedHost.isEmpty {
                Text(NotesL10n.noProjectsOnNode(locale: effectiveLocale))
                    .font(GoatTokens.Typography.body)
                    .foregroundStyle(palette.foregroundMuted.color)
            } else {
                ForEach(viewModel.projectsForSelectedHost) { project in
                    let selected = viewModel.selectedProjectID == project.id
                    selectionRow(title: project.title, subtitle: project.workspaceRoot, isSelected: selected) {
                        viewModel.selectProject(project.id)
                    }
                }
            }
        }
    }

    @ViewBuilder
    private var modelSection: some View {
        let models = viewModel.modelsForSelectedHost
        if !models.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                Text(NotesL10n.modelSectionTitle(locale: effectiveLocale))
                    .font(.system(size: 16, weight: .bold))
                    .foregroundStyle(palette.foreground.color)
                selectionRow(title: NotesL10n.defaultModel(locale: effectiveLocale), subtitle: nil, isSelected: viewModel.selectedModelID == nil) {
                    viewModel.selectedModelID = nil
                }
                ForEach(models) { option in
                    selectionRow(
                        title: option.label,
                        subtitle: option.providerLabel,
                        isSelected: viewModel.selectedModelID == option.id
                    ) {
                        viewModel.selectedModelID = option.id
                    }
                }
            }
        }
    }

    private func selectionRow(title: String, subtitle: String?, isSelected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 10) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(title)
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    if let subtitle, !subtitle.isEmpty {
                        Text(subtitle)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                    }
                }
                Spacer(minLength: 8)
                if isSelected {
                    Image(systemName: "checkmark")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(palette.foreground.color)
                }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 12)
            .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            .background(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .fill(palette.card.color)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .strokeBorder(
                        isSelected ? palette.foreground.color.opacity(0.45) : palette.border.color,
                        lineWidth: GoatTokens.Layout.borderWidth
                    )
            )
        }
        .buttonStyle(GoatPlainChromeButtonStyle())
        .disabled(viewModel.isLaunching)
    }
}

/// Stateful route host for `.noteStartWork(params)`.
public struct NoteStartWorkRouteScreen: View {
    private let workspace: WorkspaceViewModel
    @State private var viewModel: NoteStartWorkViewModel

    public init(params: GoatRouteParams, workspace: WorkspaceViewModel) {
        self.workspace = workspace
        _viewModel = State(initialValue: NoteStartWorkViewModel(
            environmentID: params["environmentId"] ?? "",
            path: params["path"] ?? "",
            client: workspace.client
        ))
    }

    public var body: some View {
        NoteStartWorkView(viewModel: viewModel) { ref in
            workspace.navigator.dismissPresentation()
            workspace.navigator.selectDetail(.thread(.existing(ref)))
        }
    }
}
