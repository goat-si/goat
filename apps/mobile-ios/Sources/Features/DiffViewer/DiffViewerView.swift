import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

public struct DiffViewerView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Bindable public var viewModel: DiffViewerViewModel

    public init(viewModel: DiffViewerViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                scopeAndFilterHeader
                Divider().overlay(palette.border.color)
                contentBody
            }
            .background(palette.screen.color.ignoresSafeArea())
            .navigationTitle("Diff Viewer")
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
                        Task { await viewModel.load() }
                    } label: {
                        Image(systemName: "arrow.clockwise")
                            .foregroundStyle(palette.icon.color)
                    }
                    .accessibilityLabel("Refresh diff")
                }
            }
        }
        .task(id: ObjectIdentifier(viewModel)) {
            if case .idle = viewModel.snapshotState {
                await viewModel.load()
            }
        }
    }

    private var scopeAndFilterHeader: some View {
        VStack(alignment: .leading, spacing: 10) {
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(DiffScope.allCases) { scope in
                        GoatFilterChip(scope.rawValue, isSelected: viewModel.selectedScope == scope) {
                            Task { await viewModel.selectScope(scope) }
                        }
                    }
                }
            }

            GoatSearchField("Filter changed files", text: $viewModel.searchQuery)

            HStack(spacing: 8) {
                ForEach(DiffReviewFilter.allCases) { filter in
                    GoatFilterChip(filter.rawValue, isSelected: viewModel.reviewFilter == filter) {
                        viewModel.reviewFilter = filter
                    }
                }
                Spacer(minLength: 4)
                if let snap = viewModel.snapshot {
                    HStack(spacing: 6) {
                        Text("+\(snap.totalAdditions)")
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.diffAddForeground.color)
                            .goatTabularDigits()
                        Text("-\(snap.totalDeletions)")
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.diffRemoveForeground.color)
                            .goatTabularDigits()
                    }
                }
            }

            if let banner = viewModel.actionBannerMessage {
                Text(banner)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 10)
        .background(palette.screen.color)
    }

    @ViewBuilder
    private var contentBody: some View {
        switch viewModel.snapshotState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: "Loading unified diff", rowCount: 4)
        case .failed(let message):
            GoatErrorStateView(
                title: "Could not load diff",
                message: message,
                onRetry: { Task { await viewModel.load() } }
            )
        case .loaded(let snap):
            if snap.files.isEmpty {
                GoatEmptyStateView(
                    symbolName: "checkmark.circle",
                    title: "Clean working tree",
                    subtitle: "No changed files in \(viewModel.selectedScope.rawValue). Switch scope or refresh.",
                    actionTitle: "Refresh",
                    onAction: { Task { await viewModel.load() } }
                )
            } else {
                ScrollView {
                    VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                        fileListSection(snap)
                        if viewModel.selectedFilePath != nil {
                            selectedFileHunksSection
                        }
                    }
                    .padding(GoatTokens.Layout.screenHorizontalPadding)
                }
            }
        }
    }

    private func fileListSection(_ snap: DiffSnapshot) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Changed files (\(snap.reviewedFiles)/\(snap.totalFiles) reviewed)")
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
                Spacer()
            }

            if viewModel.filteredFiles.isEmpty {
                GoatEmptyStateView(
                    symbolName: "line.3.horizontal.decrease.circle",
                    title: "No files match filter",
                    subtitle: "Clear the file search or review filter to view all \(snap.totalFiles) files.",
                    actionTitle: "Reset filters",
                    onAction: { viewModel.resetFilters() }
                )
            } else {
                ForEach(viewModel.filteredFiles) { file in
                    DiffFileRowView(
                        file: file,
                        isSelected: viewModel.selectedFilePath == file.path,
                        onSelect: { Task { await viewModel.loadFile(path: file.path) } },
                        onToggleReviewed: { Task { await viewModel.toggleReviewed(path: file.path) } }
                    )
                }
            }
        }
    }

    @ViewBuilder
    private var selectedFileHunksSection: some View {
        switch viewModel.fileState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: "Loading file hunks", rowCount: 2)
        case .failed(let message):
            GoatErrorStateView(
                title: "Could not load file diff",
                message: message,
                onRetry: {
                    if let path = viewModel.selectedFilePath {
                        Task { await viewModel.loadFile(path: path) }
                    }
                }
            )
        case .loaded(let detail):
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 8) {
                    Text(detail.summary.path)
                        .font(GoatTokens.Typography.sectionTitle)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Spacer()
                    if !detail.summary.isBinary && !detail.hunks.isEmpty {
                        GoatSecondaryButton(
                            viewModel.areAllHunksCollapsed ? "Expand" : "Collapse",
                            systemImage: viewModel.areAllHunksCollapsed ? "chevron.down" : "chevron.up"
                        ) {
                            viewModel.setAllHunksExpanded(viewModel.areAllHunksCollapsed)
                        }
                        GoatSecondaryButton("Copy", systemImage: "doc.on.doc") {
                            if let text = viewModel.copySelectedFileDiff() {
                                copyToPasteboard(text)
                            }
                        }
                    }
                }

                if detail.summary.isBinary {
                    GoatEmptyStateView(
                        symbolName: "doc.zipper",
                        title: "Binary file diff unavailable",
                        subtitle: "Binary files cannot be rendered safely as unified text hunks."
                    )
                    .goatCardStyle(palette)
                } else {
                    if detail.summary.isTruncated || detail.truncationReason != nil {
                        HStack(spacing: 8) {
                            Image(systemName: "exclamationmark.triangle")
                                .foregroundStyle(palette.warning.color)
                            Text(detail.truncationReason ?? "Diff output was truncated to protect mobile responsiveness.")
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.foreground.color)
                        }
                        .padding(12)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .goatCardStyle(palette)
                    }

                    ForEach(detail.hunks) { hunk in
                        DiffHunkCardView(
                            hunk: hunk,
                            isCollapsed: viewModel.collapsedHunkIDs.contains(hunk.id),
                            comments: viewModel.comments(for: hunk),
                            onToggleCollapse: { viewModel.toggleHunkExpanded(hunk.id) },
                            onCopyHunk: {
                                let text = viewModel.copyHunk(hunk)
                                copyToPasteboard(text)
                            }
                        )
                    }
                }
            }
        }
    }

    private func copyToPasteboard(_ text: String) {
        #if canImport(UIKit)
        UIPasteboard.general.string = text
        #endif
    }
}
