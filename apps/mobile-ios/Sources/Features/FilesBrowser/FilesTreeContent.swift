import SwiftUI

/// The Files tree and its search results, shared by the pushed Files screen and the iPad file navigator pane
/// (RN `FileTreeBrowser.tsx`, used by both `ThreadFilesRouteScreen.tsx` and `thread-file-navigator-pane.tsx`).
struct FilesTreeContent: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: FilesBrowserViewModel
    /// The row drawn as selected.
    let highlightedPath: String?
    let onOpenFile: (String) -> Void

    var body: some View {
        content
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
                                } else { onOpenFile(match.path) }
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
                                FileTreeRowView(
                                    entry: entry,
                                    baseDepth: viewModel.currentDirectoryPath.split(separator: "/").count,
                                    isSelected: highlightedPath == entry.path
                                ) {
                                    if entry.kind == .directory { Task { await viewModel.toggleDirectory(entry) } }
                                    else { onOpenFile(entry.path) }
                                }
                            }
                        }
                    }.refreshable { await viewModel.refresh() }
                }
            }
        }
    }

    private func emptyState(_ detail: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("No files found").bold()
            Text(detail).font(.caption).foregroundStyle(palette.foregroundMuted.color)
        }.padding().frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }
}
