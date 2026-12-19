import SwiftUI

/// RN `ThreadFilesHeaders.tsx` and `FileTreeBrowser.tsx`: a pushed, expandable Files tree.
public struct FilesBrowserView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    @Bindable public var viewModel: FilesBrowserViewModel
    @State private var showNewFolder = false
    @State private var openedPath: String?

    public init(viewModel: FilesBrowserViewModel) { self.viewModel = viewModel }

    public var body: some View {
        VStack(spacing: 0) {
            if let error = viewModel.actionErrorMessage {
                Text(error).foregroundStyle(palette.danger.color).font(GoatTokens.Typography.caption)
            }
            FilesTreeContent(viewModel: viewModel, highlightedPath: viewModel.selectedDirectoryPath, onOpenFile: openFile)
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
            prompt: "Search files"
        )
        .navigationTitle("Files")
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .toolbar {
            ToolbarItem(placement: .principal) {
                VStack(spacing: 1) {
                    Text("Files").font(.headline)
                    if let project = viewModel.context?.projectName {
                        Text(project).font(.caption).foregroundStyle(palette.foregroundMuted.color).lineLimit(1)
                    }
                }
            }
            ToolbarItemGroup(placement: .primaryAction) {
                if viewModel.canWriteFiles {
                    Button { showNewFolder = true } label: { Image(systemName: "folder.badge.plus").foregroundStyle(palette.foreground.color) }
                        .accessibilityLabel("New folder")
                }
            }
        }
        .sheet(isPresented: $showNewFolder) {
            NewFolderSheet(viewModel: viewModel, location: viewModel.context?.projectName ?? "Workspace")
        }
        .navigationDestination(item: $openedPath) { path in
            FileScreen(viewModel: FileScreenViewModel(
                scope: viewModel.scope, client: viewModel.client, path: path, line: nil, context: viewModel.context
            ))
        }
    }

    private func openFile(_ path: String) {
        viewModel.selectFile(path)
        if let navigator, let context = viewModel.context {
            navigator.navigate(.threadFile(context, path: path))
        } else {
            openedPath = path
        }
    }
}
