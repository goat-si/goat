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
            // PHIL-05: Primary scope choice uses one segmented track; secondary review filter uses a monochrome menu below.
            DiffScopeSegmentedControl(selectedScope: viewModel.selectedScope) { scope in
                Task { await viewModel.selectScope(scope) }
            }

            GoatSearchField("Filter changed files", text: $viewModel.searchQuery)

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
                    LazyVStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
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
            HStack(spacing: 8) {
                Text("Changed files (\(snap.reviewedFiles)/\(snap.totalFiles))")
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()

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

                Spacer(minLength: 4)

                Menu {
                    ForEach(DiffReviewFilter.allCases) { filter in
                        Button {
                            viewModel.reviewFilter = filter
                        } label: {
                            if viewModel.reviewFilter == filter {
                                Label(filter.rawValue, systemImage: "checkmark")
                            } else {
                                Text(filter.rawValue)
                            }
                        }
                    }
                } label: {
                    HStack(spacing: 4) {
                        Text(viewModel.reviewFilter.rawValue)
                            .font(GoatTokens.Typography.pill)
                        Image(systemName: "chevron.down")
                            .font(.system(size: 11, weight: .semibold))
                    }
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 10)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.groupedCard.color)
                    .clipShape(Capsule())
                    .overlay(
                        Capsule()
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                    )
                }
                .accessibilityLabel("Review filter, \(viewModel.reviewFilter.rawValue)")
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
                // PHIL-01: Single grouped container with hairline row dividers instead of bordered card-per-row soup.
                LazyVStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(viewModel.filteredFiles.enumerated()), id: \.element.id) { index, file in
                        if index > 0 {
                            Divider().overlay(palette.border.color)
                        }
                        DiffFileRowView(
                            file: file,
                            isSelected: viewModel.selectedFilePath == file.path,
                            onSelect: { Task { await viewModel.loadFile(path: file.path) } },
                            onToggleReviewed: { Task { await viewModel.toggleReviewed(path: file.path) } }
                        )
                    }
                }
                .goatCardStyle(palette)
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
            let canManipulateHunks = !detail.summary.isBinary && !detail.hunks.isEmpty
            LazyVStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 8) {
                    Text(detail.summary.path)
                        .font(GoatTokens.Typography.sectionTitle)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Spacer()
                    // PHIL-04: Keep Expand/Collapse and Copy controls in invariant disabled silhouette.
                    GoatSecondaryButton(
                        viewModel.areAllHunksCollapsed ? "Expand" : "Collapse",
                        systemImage: viewModel.areAllHunksCollapsed ? "chevron.down" : "chevron.up",
                        isDisabled: !canManipulateHunks
                    ) {
                        viewModel.setAllHunksExpanded(viewModel.areAllHunksCollapsed)
                    }
                    GoatSecondaryButton("Copy", systemImage: "doc.on.doc", isDisabled: !canManipulateHunks) {
                        if let text = viewModel.copySelectedFileDiff() {
                            copyToPasteboard(text)
                        }
                    }
                }

                if let commentsWarning = viewModel.commentsWarningMessage {
                    HStack(spacing: 8) {
                        Image(systemName: "info.circle")
                            .foregroundStyle(palette.iconMuted.color)
                        Text(commentsWarning)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    .padding(.vertical, 4)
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
