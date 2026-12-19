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
            content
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
        .task(id: ObjectIdentifier(viewModel)) {
            if case .idle = viewModel.treeState {
                if viewModel.currentDirectoryPath.isEmpty { await viewModel.load() }
                else { await viewModel.navigateToDirectory(viewModel.currentDirectoryPath) }
            }
            await viewModel.loadWriteCapability()
        }
        .task(id: viewModel.searchQuery) {
            let query = viewModel.searchQuery
            guard !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                viewModel.clearSearchResults(); return
            }
            do { try await Task.sleep(for: .milliseconds(200)) } catch { return }
            await viewModel.executeSearch(for: query)
        }
    }

    @ViewBuilder private var content: some View {
        if viewModel.isSearchActive {
            if viewModel.isSearching { ProgressView("Searching files") }
            else if viewModel.searchResults.isEmpty {
                emptyState("Try a different search.")
            } else {
                ScrollView {
                    LazyVStack {
                        if viewModel.searchTruncated {
                            Text("More search results available. Refine your search to see them.").font(.caption).padding()
                        }
                        ForEach(viewModel.searchResults) { match in
                            Button {
                                if match.kind == .directory {
                                    Task { await viewModel.revealSearchDirectory(match.path) }
                                } else { openFile(match.path) }
                            } label: {
                                HStack {
                                    GoatFileEntryGlyph(path: match.path, kind: match.kind == .directory ? .directory : .file)
                                    VStack(alignment: .leading) { Text(match.name); Text(match.path).font(.caption) }
                                    Spacer()
                                }.padding()
                            }.buttonStyle(.plain)
                        }
                    }
                }
            }
        } else {
            switch viewModel.treeState {
            case .idle, .loading: ProgressView("Loading files...")
            case .failed(let message):
                VStack(alignment: .leading, spacing: 8) {
                    Text("Files unavailable").bold()
                    Text(message).font(.caption).foregroundStyle(palette.foregroundMuted.color)
                    Button("Try again") { Task { await viewModel.load() } }
                }.padding().frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            case .loaded:
                if viewModel.scopedEntries.isEmpty { emptyState("The workspace is empty.") }
                else {
                    ScrollView {
                        LazyVStack(spacing: 0) {
                            ForEach(viewModel.scopedEntries) { entry in
                                FileTreeRowView(entry: entry, baseDepth: viewModel.currentDirectoryPath.split(separator: "/").count, isSelected: viewModel.selectedDirectoryPath == entry.path) {
                                    if entry.kind == .directory { Task { await viewModel.toggleDirectory(entry) } }
                                    else { openFile(entry.path) }
                                }
                            }
                        }
                    }.refreshable { await viewModel.refresh() }
                }
            }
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

    private func emptyState(_ detail: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("No files found").bold()
            Text(detail).font(.caption).foregroundStyle(palette.foregroundMuted.color)
        }.padding().frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }
}
