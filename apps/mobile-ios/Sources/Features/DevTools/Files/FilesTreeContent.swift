import SwiftUI

/// The Files tree and its search results, shared by the pushed Files screen and the iPad file navigator pane
/// (RN `FileTreeBrowser.tsx`, used by both `ThreadFilesRouteScreen.tsx` and `thread-file-navigator-pane.tsx`).
struct FilesTreeContent: View {
    @Environment(\.goatPalette) private var palette
    @Bindable var viewModel: FilesBrowserViewModel
    /// The row drawn as selected.
    let highlightedPath: String?
    let onOpenFile: (String) -> Void
    /// Opens a file at the line of a match in its contents.
    let onOpenMatch: (String, Int) -> Void

    /// A search starts again when its words change or it moves between names and contents.
    private struct SearchRequest: Equatable {
        let query: String
        let mode: FilesSearchMode
    }

    var body: some View {
        content
            .task(id: ObjectIdentifier(viewModel)) {
                if case .idle = viewModel.treeState {
                    if viewModel.currentDirectoryPath.isEmpty { await viewModel.load() }
                    else { await viewModel.navigateToDirectory(viewModel.currentDirectoryPath) }
                }
                await viewModel.loadWriteCapability()
            }
            .task(id: viewModel.gitStatusRequest) {
                guard viewModel.gitStatusRequest > 0 else { return }
                // A build or checkout reports many changes at once.
                do { try await Task.sleep(for: .milliseconds(250)) } catch { return }
                await viewModel.loadGitStatus()
            }
            .task(id: SearchRequest(query: viewModel.searchQuery, mode: viewModel.searchMode)) {
                let query = viewModel.searchQuery
                guard !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                    viewModel.clearSearchResults(); return
                }
                do { try await Task.sleep(for: .milliseconds(200)) } catch { return }
                await viewModel.executeSearch(for: query)
            }
    }

    @ViewBuilder private var content: some View {
        if viewModel.isSearchActive, viewModel.searchMode == .contents {
            FilesContentResults(model: viewModel.contentSearch, onOpen: onOpenMatch)
        } else if viewModel.isSearchActive {
            if viewModel.isSearching { ProgressView(GoatL10n.sourceText("Searching files")) }
            else if viewModel.searchResults.isEmpty {
                emptyState(GoatL10n.sourceText("Try a different search."))
            } else {
                ScrollView {
                    LazyVStack(spacing: 0) {
                        if viewModel.searchTruncated {
                            Text(GoatL10n.sourceText("More search results available. Refine your search to see them."))
                                .font(.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .padding(.horizontal, 16)
                                .padding(.vertical, 8)
                        }
                        ForEach(viewModel.searchResults) { match in
                            Button {
                                if match.kind == .directory {
                                    Task { await viewModel.revealSearchDirectory(match.path) }
                                } else { onOpenFile(match.path) }
                            } label: {
                                HStack(spacing: 10) {
                                    GoatFileEntryGlyph(
                                        path: match.path,
                                        kind: match.kind == .directory ? .directory : .file,
                                        size: 17,
                                        renderingMode: .brand
                                    )
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(match.name)
                                            .font(.system(size: 15, weight: .medium))
                                            .foregroundStyle(palette.foreground.color)
                                            .lineLimit(1)
                                        Text(match.path)
                                            .font(.caption)
                                            .foregroundStyle(palette.foregroundMuted.color)
                                            .lineLimit(1)
                                            .truncationMode(.middle)
                                    }
                                    Spacer(minLength: 8)
                                }
                                .padding(.horizontal, 16)
                                .padding(.vertical, 8)
                                .frame(minHeight: 46)
                                .contentShape(Rectangle())
                            }.buttonStyle(.plain)
                        }
                    }
                    .padding(.top, 8)
                    .padding(.bottom, 64)
                }
            }
        } else {
            switch viewModel.treeState {
            case .idle, .loading: ProgressView(GoatL10n.sourceText("Loading files..."))
            case .failed(let message):
                VStack(alignment: .leading, spacing: 8) {
                    Text(GoatL10n.sourceText("Files unavailable"))
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                    Text(message)
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                    Button {
                        Task { await viewModel.load() }
                    } label: {
                        Text(GoatL10n.sourceText("Try again"))
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(palette.foreground.color)
                            .padding(.horizontal, 16)
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                            .background(palette.groupedCard.color, in: Capsule())
                            .overlay(Capsule().strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
                    }
                    .buttonStyle(.plain)
                    .padding(.top, 4)
                }.padding(16).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            case .loaded:
                if viewModel.scopedEntries.isEmpty { emptyState(GoatL10n.sourceText("The workspace is empty.")) }
                else {
                    ScrollView {
                        LazyVStack(spacing: 0) {
                            ForEach(viewModel.scopedEntries) { entry in
                                FileTreeRowView(
                                    entry: entry,
                                    baseDepth: viewModel.currentDirectoryPath.split(separator: "/").count,
                                    isSelected: highlightedPath == entry.path,
                                    isLoading: viewModel.loadingDirectories.contains(entry.path),
                                    gitMark: viewModel.gitStatus.mark(for: entry)
                                ) {
                                    if entry.kind == .directory { Task { await viewModel.toggleDirectory(entry) } }
                                    else { onOpenFile(entry.path) }
                                }
                            }
                        }
                        .padding(.top, 8)
                        .padding(.bottom, 64)
                    }.refreshable { await viewModel.refresh() }
                }
            }
        }
    }

    private func emptyState(_ detail: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(GoatL10n.sourceText("No files found"))
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(palette.foreground.color)
            Text(detail)
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
        }.padding(16).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }
}
