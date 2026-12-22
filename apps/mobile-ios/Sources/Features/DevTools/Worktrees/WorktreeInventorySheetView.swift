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
                .modifier(WorktreeRemovalAlert(viewModel: viewModel))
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
                            onRestore: { Task { await viewModel.restoreCurrentThreadWorkspace() } },
                            canRemove: viewModel.canRemoveThreadWorkspace,
                            isRemoving: viewModel.removingPath != nil,
                            removalError: viewModel.relayedMachineName == nil
                                ? nil : status.worktreePath.flatMap { viewModel.removalErrors[$0] },
                            onRemove: { viewModel.requestThreadWorkspaceRemoval() }
                        )
                    }
                    if let machine = viewModel.relayedMachineName {
                        notice(WorktreeInventoryL10n.relayedNotice(machine: machine))
                    }
                    if viewModel.isRemovalUnavailable {
                        notice(WorktreeInventoryL10n.removalUnavailable())
                    }
                    if !(viewModel.inventory?.worktrees.isEmpty ?? true) {
                        GoatSearchField(WorktreeInventoryL10n.searchPlaceholder(), text: $viewModel.searchQuery)
                    }
                    if viewModel.relayedMachineName != nil {
                        EmptyView()
                    } else if viewModel.filteredWorktrees.isEmpty {
                        GoatEmptyStateView(
                            symbolName: "arrow.triangle.branch",
                            title: WorktreeInventoryL10n.emptyTitle(),
                            subtitle: WorktreeInventoryL10n.emptyMessage()
                        )
                    } else {
                        LazyVStack(spacing: 10) {
                            ForEach(viewModel.filteredWorktrees) { item in
                                WorktreeInventoryRowView(
                                    item: item,
                                    canRemove: viewModel.canRemove(item),
                                    isRemoving: viewModel.removingPath == item.path,
                                    isRemovalBlocked: viewModel.removingPath != nil,
                                    removalError: viewModel.removalErrors[item.path],
                                    onRemove: { viewModel.requestRemoval(item) }
                                )
                            }
                        }
                    }
                    if viewModel.inventory?.truncated == true {
                        notice(WorktreeInventoryL10n.truncatedNotice())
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

    private func notice(_ text: String) -> some View {
        Text(text)
            .font(.footnote)
            .foregroundStyle(palette.foregroundMuted.color)
            .fixedSize(horizontal: false, vertical: true)
    }
}

/// Asks before a worktree is removed, and once more before unsaved work is removed anyway.
private struct WorktreeRemovalAlert: ViewModifier {
    let viewModel: WorktreeInventoryViewModel

    func body(content: Content) -> some View {
        content.alert(
            WorktreeInventoryL10n.confirmTitle(force: viewModel.pendingRemoval?.force == true),
            isPresented: Binding(
                get: { viewModel.pendingRemoval != nil },
                set: { if !$0 { viewModel.cancelRemoval() } }
            ),
            presenting: viewModel.pendingRemoval
        ) { removal in
            Button(WorktreeInventoryL10n.cancel(), role: .cancel) {}
            Button(WorktreeInventoryL10n.confirmAction(force: removal.force), role: .destructive) {
                Task { await viewModel.confirmRemoval(removal) }
            }
        } message: { removal in
            Text(WorktreeInventoryL10n.confirmMessage(removal))
        }
    }
}

public struct ThreadWorkspaceStatusRow: View {
    @Environment(\.goatPalette) private var palette
    public let status: ThreadWorkspaceStatusSnapshot
    public let canRestore: Bool
    public let isRestoring: Bool
    public let onRestore: () -> Void
    public let canRemove: Bool
    public let isRemoving: Bool
    public let removalError: String?
    public let onRemove: () -> Void

    public init(
        status: ThreadWorkspaceStatusSnapshot,
        canRestore: Bool = false,
        isRestoring: Bool = false,
        onRestore: @escaping () -> Void = {},
        canRemove: Bool = false,
        isRemoving: Bool = false,
        removalError: String? = nil,
        onRemove: @escaping () -> Void = {}
    ) {
        self.status = status
        self.canRestore = canRestore
        self.isRestoring = isRestoring
        self.onRestore = onRestore
        self.canRemove = canRemove
        self.isRemoving = isRemoving
        self.removalError = removalError
        self.onRemove = onRemove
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
            if let removalError {
                Text(removalError)
                    .font(.caption)
                    .foregroundStyle(palette.danger.color)
            }
            if canRemove {
                GoatSecondaryButton(
                    WorktreeInventoryL10n.removeThreadWorktree(),
                    isDestructive: true,
                    isDisabled: isRemoving,
                    action: onRemove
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
    public let canRemove: Bool
    public let isRemoving: Bool
    public let isRemovalBlocked: Bool
    public let removalError: String?
    public let onRemove: () -> Void

    public init(
        item: WorktreeInventoryItem,
        canRemove: Bool = false,
        isRemoving: Bool = false,
        isRemovalBlocked: Bool = false,
        removalError: String? = nil,
        onRemove: @escaping () -> Void = {}
    ) {
        self.item = item
        self.canRemove = canRemove
        self.isRemoving = isRemoving
        self.isRemovalBlocked = isRemovalBlocked
        self.removalError = removalError
        self.onRemove = onRemove
    }

    private var displayName: String {
        item.branch ?? URL(fileURLWithPath: item.path).lastPathComponent
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                Image(systemName: item.isMain ? "folder" : "arrow.triangle.branch")
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.icon.color)
                Text(displayName)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                Spacer(minLength: 4)
                if item.isMain { badge(WorktreeInventoryL10n.mainBadge()) }
                if !item.isManaged { badge(WorktreeInventoryL10n.manualBadge()) }
                if item.isMissing { badge(WorktreeInventoryL10n.missingBadge()) }
                if item.threads.contains(where: \.busy) { badge(WorktreeInventoryL10n.busyBadge()) }
                if item.cleanup?.planned == true { badge(WorktreeInventoryL10n.cleanupPlannedBadge()) }
            }
            Text(item.path)
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
                .truncationMode(.middle)
            HStack(spacing: 8) {
                Text(WorktreeInventoryL10n.summaryLine(
                    dirtyCount: item.dirtyCount,
                    aheadCount: item.aheadCount,
                    threadCount: item.threads.count,
                    sizeBytes: item.sizeBytes
                ))
                .font(.caption)
                .foregroundStyle(palette.foregroundMuted.color)
                .frame(maxWidth: .infinity, alignment: .leading)
                if isRemoving {
                    ProgressView()
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                } else if canRemove {
                    Button(role: .destructive, action: onRemove) {
                        Image(systemName: "trash")
                            .font(.system(size: 14, weight: .medium))
                            .foregroundStyle(palette.iconMuted.color)
                            .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(GoatPlainChromeButtonStyle())
                    .disabled(isRemovalBlocked)
                    .accessibilityLabel(WorktreeInventoryL10n.removeNamed(displayName))
                }
            }
            if let removalError {
                Text(removalError)
                    .font(.caption)
                    .foregroundStyle(palette.danger.color)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette, radius: 12)
    }

    private func badge(_ text: String) -> some View {
        Text(text)
            .font(.caption.weight(.medium))
            .foregroundStyle(palette.foregroundMuted.color)
            .padding(.horizontal, 8)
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
