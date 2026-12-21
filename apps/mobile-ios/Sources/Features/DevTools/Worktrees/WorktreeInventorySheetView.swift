import SwiftUI

/// Recessed Precision SwiftUI sheet for Worktree Inventory & Thread Workspace Status (`U-P1-4`).
public struct WorktreeInventorySheetView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Bindable private var viewModel: WorktreeInventoryViewModel

    public init(viewModel: WorktreeInventoryViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        NavigationStack {
            content
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(palette.sheet.color.ignoresSafeArea())
                .navigationTitle(WorktreeInventoryL10n.title())
                #if os(iOS)
                .navigationBarTitleDisplayMode(.inline)
                #endif
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button(WorktreeInventoryL10n.close()) { dismiss() }
                    }
                    ToolbarItem(placement: .primaryAction) {
                        Button {
                            Task { await viewModel.load() }
                        } label: {
                            Image(systemName: "arrow.clockwise")
                        }
                        .accessibilityLabel(WorktreeInventoryL10n.refresh())
                        .disabled(viewModel.loadState == .loading)
                    }
                }
                .task {
                    if viewModel.loadState == .idle { await viewModel.load() }
                }
        }
    }

    @ViewBuilder
    private var content: some View {
        switch viewModel.loadState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: WorktreeInventoryL10n.loading(), rowCount: 4)
        case .failed(let message):
            GoatErrorStateView(
                title: WorktreeInventoryL10n.loadFailedTitle(),
                message: message,
                onRetry: { Task { await viewModel.load() } }
            )
        case .loaded:
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    if let actionError = viewModel.actionError {
                        Text(actionError)
                            .font(.footnote)
                            .foregroundStyle(palette.danger.color)
                    }
                    if let status = viewModel.workspaceStatus {
                        ThreadWorkspaceStatusRow(
                            status: status,
                            canRestore: viewModel.canRestoreThreadWorkspace,
                            isRestoring: viewModel.isRestoring,
                            onRestore: { Task { await viewModel.restoreCurrentThreadWorkspace() } }
                        )
                    }
                    if !(viewModel.inventory?.worktrees.isEmpty ?? true) {
                        GoatSearchField(WorktreeInventoryL10n.searchPlaceholder(), text: $viewModel.searchQuery)
                    }
                    if viewModel.filteredWorktrees.isEmpty {
                        GoatEmptyStateView(
                            symbolName: "arrow.triangle.branch",
                            title: WorktreeInventoryL10n.emptyTitle(),
                            subtitle: WorktreeInventoryL10n.emptyMessage()
                        )
                    } else {
                        LazyVStack(spacing: 10) {
                            ForEach(viewModel.filteredWorktrees) { item in
                                WorktreeInventoryRowView(item: item)
                            }
                        }
                    }
                    if viewModel.inventory?.truncated == true {
                        Text(WorktreeInventoryL10n.truncatedNotice())
                            .font(.footnote)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    if !viewModel.snapshots.isEmpty {
                        Text(WorktreeInventoryL10n.snapshotsSection())
                            .font(.footnote.weight(.semibold))
                            .foregroundStyle(palette.foregroundMuted.color)
                            .padding(.top, 4)
                        LazyVStack(spacing: 8) {
                            ForEach(viewModel.snapshots) { snapshot in
                                WorktreeSnapshotRowView(snapshot: snapshot)
                            }
                        }
                    }
                }
                .padding(16)
            }
        }
    }
}

public struct ThreadWorkspaceStatusRow: View {
    @Environment(\.goatPalette) private var palette
    public let status: ThreadWorkspaceStatusSnapshot
    public let canRestore: Bool
    public let isRestoring: Bool
    public let onRestore: () -> Void

    public init(
        status: ThreadWorkspaceStatusSnapshot,
        canRestore: Bool = false,
        isRestoring: Bool = false,
        onRestore: @escaping () -> Void = {}
    ) {
        self.status = status
        self.canRestore = canRestore
        self.isRestoring = isRestoring
        self.onRestore = onRestore
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Text(WorktreeInventoryL10n.threadWorkspaceSection())
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
                Spacer(minLength: 8)
                Text(WorktreeInventoryL10n.workspaceStateLabel(status.state))
                    .font(.caption.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(palette.recessedTray.color, in: Capsule())
            }
            if let branch = status.branch, !branch.isEmpty {
                Label(branch, systemImage: "arrow.triangle.branch")
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
            }
            if let path = status.worktreePath, !path.isEmpty {
                Text(path)
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(2)
                    .truncationMode(.middle)
            }
            if status.setupIncomplete {
                Text(WorktreeInventoryL10n.setupIncompleteWarning())
                    .font(.caption)
                    .foregroundStyle(palette.danger.color)
            }
            if canRestore {
                GoatSecondaryButton(
                    WorktreeInventoryL10n.restoreWorkspace(),
                    isDisabled: isRestoring,
                    action: onRestore
                )
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette, radius: 12)
    }
}

public struct WorktreeInventoryRowView: View {
    @Environment(\.goatPalette) private var palette
    public let item: WorktreeInventoryItem

    public init(item: WorktreeInventoryItem) {
        self.item = item
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                Image(systemName: item.isMain ? "folder" : "arrow.triangle.branch")
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.icon.color)
                Text(item.branch ?? URL(fileURLWithPath: item.path).lastPathComponent)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                Spacer(minLength: 4)
                if item.isMain { badge(WorktreeInventoryL10n.mainBadge()) }
                if !item.isManaged { badge(WorktreeInventoryL10n.manualBadge()) }
                if item.isMissing { badge(WorktreeInventoryL10n.missingBadge()) }
                if item.cleanup?.planned == true { badge(WorktreeInventoryL10n.cleanupPlannedBadge()) }
            }
            Text(item.path)
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
                .truncationMode(.middle)
            Text(WorktreeInventoryL10n.summaryLine(
                dirtyCount: item.dirtyCount,
                aheadCount: item.aheadCount,
                threadCount: item.threads.count,
                sizeBytes: item.sizeBytes
            ))
            .font(.caption)
            .foregroundStyle(palette.foregroundMuted.color)
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette, radius: 12)
    }

    private func badge(_ text: String) -> some View {
        Text(text)
            .font(.caption2.weight(.medium))
            .foregroundStyle(palette.foregroundMuted.color)
            .padding(.horizontal, 7)
            .padding(.vertical, 2)
            .background(palette.recessedTray.color, in: Capsule())
    }
}

public struct WorktreeSnapshotRowView: View {
    @Environment(\.goatPalette) private var palette
    public let snapshot: WorktreeSnapshotItem

    public init(snapshot: WorktreeSnapshotItem) {
        self.snapshot = snapshot
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 8) {
                Text(snapshot.branch ?? snapshot.threadID)
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                Spacer(minLength: 4)
                Text(String(snapshot.snapshotSHA.prefix(8)))
                    .font(.system(.caption, design: .monospaced))
                    .foregroundStyle(palette.foregroundMuted.color)
            }
            Text(snapshot.reason)
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(2)
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette, radius: 12)
    }
}
