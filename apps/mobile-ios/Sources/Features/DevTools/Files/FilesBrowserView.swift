import SwiftUI

/// RN `ThreadFilesHeaders.tsx` and `FileTreeBrowser.tsx`: a pushed, expandable Files tree.
public struct FilesBrowserView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    @Bindable public var viewModel: FilesBrowserViewModel
    @State private var showNewFolder = false
    @State private var opened: OpenedFile?

    public init(viewModel: FilesBrowserViewModel) { self.viewModel = viewModel }

    public var body: some View {
        VStack(spacing: 0) {
            if let error = viewModel.actionErrorMessage {
                Text(error).foregroundStyle(palette.danger.color).font(GoatTokens.Typography.caption)
            }
            FilesTreeContent(
                viewModel: viewModel, highlightedPath: viewModel.selectedDirectoryPath, onOpenFile: { openFile($0) },
                onOpenMatch: { openFile($0, line: $1) }
            )
        }
        .background(palette.screen.color.ignoresSafeArea())
        .tint(palette.foreground.color)
        // RN's header search (`ThreadFilesHeaders.tsx:29-35`) as the system search bar; closing it clears the query.
        .searchable(
            text: $viewModel.searchQuery,
            isPresented: Binding(
                get: { viewModel.searchOpen },
                set: { open in if open != viewModel.searchOpen { viewModel.toggleSearch() } }
            ),
            prompt: GoatL10n.sourceText("Search files")
        )
        .filesSearchScopes($viewModel.searchMode)
        .navigationTitle(GoatL10n.sourceText("Files"))
        .modifier(FilesHeaderTitleModifier(title: GoatL10n.sourceText("Files"), subtitle: viewModel.headerSubtitle, mutedColor: palette.foregroundMuted.color))
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .toolbar {
            ToolbarItemGroup(placement: .primaryAction) {
                if viewModel.canWriteFiles {
                    Button { showNewFolder = true } label: { Image(systemName: "folder.badge.plus").foregroundStyle(palette.foreground.color) }
                        .accessibilityLabel(GoatL10n.sourceText("New folder"))
                }
            }
        }
        .sheet(isPresented: $showNewFolder) {
            NewFolderSheet(viewModel: viewModel, location: viewModel.context?.projectName ?? GoatL10n.sourceText("Workspace"))
        }
        .navigationDestination(item: $opened) { file in
            FileScreen(viewModel: FileScreenViewModel(
                scope: viewModel.scope, client: viewModel.client, path: file.path, line: file.line, context: viewModel.context
            ))
        }
    }

    private func openFile(_ path: String, line: Int? = nil) {
        viewModel.selectFile(path)
        if let navigator, let context = viewModel.context {
            navigator.navigate(.threadFile(context, path: path, line: line))
        } else {
            opened = OpenedFile(path: path, line: line)
        }
    }
}

private struct OpenedFile: Hashable {
    let path: String
    let line: Int?
}

extension View {
    /// Names and Contents under the search field, while it is in use.
    func filesSearchScopes(_ mode: Binding<FilesSearchMode>) -> some View {
        modifier(FilesSearchScopes(mode: mode))
    }
}

private struct FilesSearchScopes: ViewModifier {
    @Environment(\.locale) private var locale
    @Binding var mode: FilesSearchMode

    func body(content: Content) -> some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        content.searchScopes($mode, activation: .onSearchPresentation) {
            ForEach(FilesSearchMode.allCases, id: \.self) { Text($0.title(locale)).tag($0) }
        }
    }
}
