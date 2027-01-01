import SwiftUI

// RN: apps/mobile/src/features/projects/AddProjectScreen.tsx:546-680 (FolderBrowser) and
// apps/mobile/src/components/NewFolderSheet.tsx (New folder sheet, \`nested: false\` for Add project).
struct ProjectFolderBrowserSection: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: ProjectFolderBrowserViewModel
    @Binding var path: String

    private var browsePath: ProjectFolderBrowsePath { viewModel.browsePath(path) }

    var body: some View {
        Section {
            if let accessError = viewModel.accessError {
                ProjectInlineMessage(text: accessError, tone: .danger)
            }
            if let notice = viewModel.browseNotice {
                ProjectInlineMessage(text: notice, tone: .muted)
            }
            if let error = viewModel.browseErrorMessage {
                ProjectInlineMessage(text: error, tone: .danger)
            }
            if viewModel.isLoading && viewModel.listing == nil {
                HStack {
                    Spacer()
                    ProgressView().tint(palette.iconMuted.color)
                    Spacer()
                }
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            }
            if browsePath.canBrowseUp, let parent = browsePath.parentPath {
                folderRow("..", symbol: "arrow.turn.left.up") {
                    navigate(browseDirectoryPath: parent, selected: nil)
                }
            }
            if viewModel.canOpenNewFolder(pathInput: path) {
                folderRow(ProjectFolderCopy.newFolder, symbol: "folder.badge.plus") {
                    viewModel.openNewFolder(pathInput: path)
                }
            }
            ForEach(viewModel.visibleEntries(pathInput: path)) { entry in
                folderRow(entry.name, symbol: "folder") {
                    navigate(browseDirectoryPath: browsePath.directoryPath, selected: entry.name)
                }
            }
        } header: {
            Text(ProjectFolderCopy.browseFolders)
        }
        .task(id: browsePath.directoryPath) {
            await viewModel.load(pathInput: path)
        }
        .onChange(of: path) { _, _ in
            viewModel.invalidateNavigation()
        }
    }

    private func folderRow(_ title: String, symbol: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 12) {
                Image(systemName: symbol)
                    .font(.body)
                    .foregroundStyle(palette.iconMuted.color)
                    .frame(width: 24)
                    .accessibilityHidden(true)
                Text(title)
                    .font(.body)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Spacer(minLength: 0)
            }
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    private func navigate(browseDirectoryPath: String, selected: String?) {
        Task {
            if let next = await viewModel.navigate(browseDirectoryPath: browseDirectoryPath, selectedDirectoryName: selected) {
                path = next
            }
        }
    }
}

extension View {
    /// Goes on the form. A sheet on a section belongs to its rows, and closes when the keyboard moves them.
    func projectNewFolderSheet(_ viewModel: ProjectFolderBrowserViewModel?, path: Binding<String>) -> some View {
        sheet(item: Binding(get: { viewModel?.newFolderDraft }, set: { if $0 == nil { viewModel?.closeNewFolder() } })) { draft in
            if let viewModel {
                ProjectNewFolderSheet(viewModel: viewModel, draft: draft) { path.wrappedValue = $0 }
            }
        }
    }
}

private struct ProjectNewFolderSheet: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: ProjectFolderBrowserViewModel
    let draft: ProjectNewFolderDraft
    let onEntered: (String) -> Void
    @State private var name: String
    @FocusState private var isFocused: Bool

    init(viewModel: ProjectFolderBrowserViewModel, draft: ProjectNewFolderDraft, onEntered: @escaping (String) -> Void) {
        self.viewModel = viewModel
        self.draft = draft
        self.onEntered = onEntered
        _name = State(initialValue: draft.initialName)
    }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Text(ProjectFolderCopy.newFolderIn(draft.parentPath))
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(2)
                        .truncationMode(.middle)
                    TextField(ProjectFolderCopy.folderName, text: $name)
                        .font(.body)
                        .foregroundStyle(palette.foreground.color)
                        .autocorrectionDisabled()
                        .projectPathKeyboard()
                        .submitLabel(.done)
                        .focused($isFocused)
                        .onAppear { isFocused = true }
                        .disabled(viewModel.isCreatingFolder)
                        .onSubmit(submit)
                        .accessibilityLabel(ProjectFolderCopy.folderName)
                    if let error = viewModel.newFolderError {
                        ProjectInlineMessage(text: error, tone: .danger)
                    }
                }
                Section {
                    GoatPrimaryButton(
                        ProjectFolderCopy.create,
                        isFullWidth: true,
                        isDisabled: viewModel.isCreatingFolder || name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    ) {
                        submit()
                    }
                    .projectActionRow()
                }
            }
            .addProjectScreen(ProjectFolderCopy.newFolder, palette: palette)
            .toolbar { GoatSheetCloseItem(isEnabled: !viewModel.isCreatingFolder) { viewModel.closeNewFolder() } }
        }
        .interactiveDismissDisabled(viewModel.isCreatingFolder)
        .projectFolderSheetDetents()
    }

    private func submit() {
        let typed = name
        Task {
            if let next = await viewModel.submitNewFolder(name: typed) {
                onEntered(next)
            }
        }
    }
}

private extension View {
    @ViewBuilder
    func projectFolderSheetDetents() -> some View {
        #if os(iOS)
        self.presentationDetents([.medium, .large]).presentationDragIndicator(.visible)
        #else
        self
        #endif
    }
}

