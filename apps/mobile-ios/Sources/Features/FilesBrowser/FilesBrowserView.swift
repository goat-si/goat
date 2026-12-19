import SwiftUI

public struct FilesBrowserView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Bindable public var viewModel: FilesBrowserViewModel

    public init(viewModel: FilesBrowserViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                headerControls
                Divider().overlay(palette.border.color)
                contentBody
            }
            .background(palette.screen.color.ignoresSafeArea())
            .navigationTitle("Files")
            #if os(iOS)
            .navigationBarTitleDisplayMode(.inline)
            #endif
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("Done") { dismiss() }
                        .foregroundStyle(palette.foreground.color)
                }
                ToolbarItem(placement: .primaryAction) {
                    Button {
                        Task { await viewModel.refresh() }
                    } label: {
                        Image(systemName: "arrow.clockwise")
                            .foregroundStyle(palette.icon.color)
                    }
                    .accessibilityLabel("Refresh files")
                }
            }
        }
        .task(id: ObjectIdentifier(viewModel)) {
            if case .idle = viewModel.treeState {
                await viewModel.load()
            }
        }
        // P0-5: Drive debounced search via .task(id:) instead of async Binding.set so CJK IME composition stays intact.
        .task(id: viewModel.searchQuery) {
            let query = viewModel.searchQuery
            let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else {
                viewModel.clearSearchResults()
                return
            }
            do {
                try await Task.sleep(for: .milliseconds(200))
            } catch {
                return
            }
            guard !Task.isCancelled else { return }
            await viewModel.executeSearch(for: query)
        }
    }

    private var headerControls: some View {
        VStack(alignment: .leading, spacing: 8) {
            GoatSearchField("Search workspace files", text: $viewModel.searchQuery)
            FileBreadcrumbBarView(breadcrumbs: viewModel.breadcrumbs) { crumb in
                Task { await viewModel.navigateToDirectory(crumb.path) }
            }
            if let error = viewModel.actionErrorMessage {
                Text(error)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.danger.color)
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 10)
    }

    @ViewBuilder
    private var contentBody: some View {
        if viewModel.isSearchActive {
            searchResultsBody
        } else {
            treeAndPreviewBody
        }
    }

    private var searchResultsBody: some View {
        Group {
            if viewModel.isSearching {
                GoatLoadingSkeletonView(label: "Searching files", rowCount: 3)
            } else if viewModel.searchResults.isEmpty {
                GoatEmptyStateView(
                    symbolName: "magnifyingglass",
                    title: "No matching files",
                    subtitle: "No workspace files matched \"\(viewModel.searchQuery)\".",
                    actionTitle: "Clear search",
                    onAction: {
                        viewModel.searchQuery = ""
                        viewModel.clearSearchResults()
                    }
                )
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(Array(viewModel.searchResults.enumerated()), id: \.element.id) { index, match in
                            if index > 0 {
                                Divider().overlay(palette.border.color)
                            }
                            Button {
                                viewModel.searchQuery = ""
                                viewModel.clearSearchResults()
                                Task {
                                    if match.kind == .directory {
                                        await viewModel.navigateToDirectory(match.path)
                                    } else {
                                        await viewModel.openFilePreview(path: match.path)
                                    }
                                }
                            } label: {
                                HStack(spacing: 10) {
                                    Image(systemName: match.kind == .directory ? "folder" : "doc.text")
                                        .foregroundStyle(palette.icon.color)
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(match.name)
                                            .font(GoatTokens.Typography.rowTitle)
                                            .foregroundStyle(palette.foreground.color)
                                        Text(match.path)
                                            .font(GoatTokens.Typography.caption)
                                            .foregroundStyle(palette.foregroundMuted.color)
                                            .lineLimit(1)
                                            .truncationMode(.middle)
                                    }
                                    Spacer()
                                }
                                .padding(.horizontal, 12)
                                .padding(.vertical, 10)
                                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel("\(match.name), \(match.path)")
                        }
                    }
                    .goatCardStyle(palette)
                    .padding(GoatTokens.Layout.screenHorizontalPadding)
                }
            }
        }
    }

    @ViewBuilder
    private var treeAndPreviewBody: some View {
        switch viewModel.treeState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: "Loading workspace tree", rowCount: 4)
        case .failed(let message):
            GoatErrorStateView(
                title: "Could not load files",
                message: message,
                onRetry: { Task { await viewModel.load() } }
            )
        case .loaded:
            let entries = viewModel.scopedEntries
            let baseDepth = viewModel.currentDirectoryPath.isEmpty
                ? 0
                : viewModel.currentDirectoryPath.split(separator: "/").count
            ScrollView {
                LazyVStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                    previewSection
                    if entries.isEmpty {
                        GoatEmptyStateView(
                            symbolName: "folder",
                            title: "Empty directory",
                            subtitle: "No entries found under this folder.",
                            actionTitle: "Back to root",
                            onAction: { Task { await viewModel.navigateToDirectory("") } }
                        )
                    } else {
                        // PHIL-01: Single grouped container with hairline row dividers instead of card-per-row soup.
                        LazyVStack(alignment: .leading, spacing: 0) {
                            ForEach(Array(entries.enumerated()), id: \.element.id) { index, entry in
                                if index > 0 {
                                    Divider().overlay(palette.border.color)
                                }
                                FileTreeRowView(
                                    entry: entry,
                                    baseDepth: baseDepth,
                                    isSelected: viewModel.selectedFilePath == entry.path,
                                    onTap: {
                                        Task {
                                            if entry.kind == .directory {
                                                await viewModel.toggleDirectory(entry)
                                            } else {
                                                await viewModel.openFilePreview(path: entry.path)
                                            }
                                        }
                                    },
                                    onNavigateIntoDirectory: entry.kind == .directory ? {
                                        Task { await viewModel.navigateToDirectory(entry.path) }
                                    } : nil
                                )
                            }
                        }
                        .goatCardStyle(palette)
                    }
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
        }
    }

    @ViewBuilder
    private var previewSection: some View {
        switch viewModel.previewState {
        case .idle:
            EmptyView()
        case .loading:
            GoatLoadingSkeletonView(label: "Loading file preview", rowCount: 2)
        case .failed(let message):
            GoatErrorStateView(
                title: "Preview failed",
                message: message,
                onRetry: {
                    if let path = viewModel.selectedFilePath {
                        Task { await viewModel.openFilePreview(path: path) }
                    }
                }
            )
        case .loaded(let result):
            FilePreviewPanelView(
                preview: result,
                onClose: { viewModel.closePreview() },
                onLoadPrevious: viewModel.canLoadPreviousPreviewPage ? {
                    Task { await viewModel.loadPreviousPreviewPage() }
                } : nil,
                onLoadNext: viewModel.canLoadNextPreviewPage ? {
                    Task { await viewModel.loadNextPreviewPage() }
                } : nil
            )
        }
    }
}
