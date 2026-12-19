import SwiftUI

/// Fixed 52pt header for the Memory v2 surface.
public struct MemoryHeaderBar: View {
    @Environment(\.goatPalette) private var palette
    public let entryCount: Int
    public let onBack: (() -> Void)?
    public let onRefresh: () -> Void

    public init(
        entryCount: Int,
        onBack: (() -> Void)? = nil,
        onRefresh: @escaping () -> Void
    ) {
        self.entryCount = entryCount
        self.onBack = onBack
        self.onRefresh = onRefresh
    }

    public var body: some View {
        HStack(spacing: 8) {
            if let onBack {
                Button(action: onBack) {
                    Image(systemName: "chevron.left")
                        .font(.system(size: GoatTokens.Layout.headerIconSize, weight: .semibold))
                        .foregroundStyle(palette.icon.color)
                        .goatMinTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Back")
            }

            HStack(spacing: 8) {
                Text("Memory")
                    .font(GoatTokens.Typography.headerTitle)
                    .foregroundStyle(palette.foreground.color)
                Text("\(entryCount)")
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(palette.groupedCard.color)
                    .clipShape(Capsule())
            }

            Spacer(minLength: 8)

            Button(action: onRefresh) {
                Image(systemName: "arrow.clockwise")
                    .font(.system(size: GoatTokens.Layout.headerIconSize, weight: .medium))
                    .foregroundStyle(palette.icon.color)
                    .frame(
                        width: GoatTokens.Layout.headerActionButtonSize,
                        height: GoatTokens.Layout.headerActionButtonSize
                    )
                    .background(palette.groupedCard.color)
                    .clipShape(Circle())
                    .overlay(
                        Circle()
                            .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                    )
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Refresh memory")
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .frame(height: GoatTokens.Layout.workspaceHeaderHeight)
        .background(palette.screen.color)
    }
}

/// Neutral-ink `Shared` vs `Bot` segmented tab selector with bot selector chips when `Bot` is active.
public struct MemoryBucketSegmentedControl: View {
    @Environment(\.goatPalette) private var palette
    public let selectedTab: MemoryBucketTab
    public let knownBotIds: [String]
    public let selectedBotId: String?
    public let onSelectTab: (MemoryBucketTab) -> Void
    public let onSelectBot: (String?) -> Void

    public init(
        selectedTab: MemoryBucketTab,
        knownBotIds: [String],
        selectedBotId: String?,
        onSelectTab: @escaping (MemoryBucketTab) -> Void,
        onSelectBot: @escaping (String?) -> Void
    ) {
        self.selectedTab = selectedTab
        self.knownBotIds = knownBotIds
        self.selectedBotId = selectedBotId
        self.onSelectTab = onSelectTab
        self.onSelectBot = onSelectBot
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 4) {
                ForEach(MemoryBucketTab.allCases) { tab in
                    let isSelected = selectedTab == tab
                    Button {
                        onSelectTab(tab)
                    } label: {
                        Text(tab.rawValue)
                            .font(GoatTokens.Typography.pill)
                            .foregroundStyle(isSelected ? palette.primaryForeground.color : palette.foreground.color)
                            .frame(maxWidth: .infinity)
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                            .background(isSelected ? palette.primary.color : Color.clear)
                            .clipShape(Capsule())
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(isSelected ? .isSelected : [])
                }
            }
            .padding(4)
            .background(palette.groupedCard.color)
            .clipShape(Capsule())
            .overlay(
                Capsule()
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )

            if selectedTab == .bot && !knownBotIds.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        GoatFilterChip("All Bots", isSelected: selectedBotId == nil) {
                            onSelectBot(nil)
                        }
                        ForEach(knownBotIds, id: \.self) { botId in
                            GoatFilterChip(botId, isSelected: selectedBotId == botId) {
                                onSelectBot(botId)
                            }
                        }
                    }
                }
            }
        }
    }
}

/// Prominent honest warning banner whenever the host reported an incomplete memory search scan.
public struct MemoryIncompleteScanBanner: View {
    @Environment(\.goatPalette) private var palette
    public let message: String
    public let onRetry: () -> Void

    public init(message: String, onRetry: @escaping () -> Void) {
        self.message = message
        self.onRetry = onRetry
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 8) {
                Image(systemName: "exclamationmark.triangle.fill")
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(palette.warning.color)
                    .padding(.top, 2)
                VStack(alignment: .leading, spacing: 3) {
                    Text("Incomplete memory search")
                        .font(GoatTokens.Typography.sectionTitle)
                        .foregroundStyle(palette.foreground.color)
                    Text(message)
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                Spacer(minLength: 0)
            }
            GoatSecondaryButton("Retry scan", systemImage: "arrow.clockwise", action: onRetry)
        }
        .padding(GoatTokens.Layout.cardPadding)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                .strokeBorder(palette.warning.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }
}

/// Flat card displaying one memory entry with revision, kind, scope, read-only guard, and Edit/Delete actions.
public struct MemoryEntryCardView: View {
    @Environment(\.goatPalette) private var palette
    public let entry: MemoryEntry
    public let pendingMutation: PendingMemoryMutation?
    public let onEdit: () -> Void
    public let onDelete: () -> Void

    public init(
        entry: MemoryEntry,
        pendingMutation: PendingMemoryMutation? = nil,
        onEdit: @escaping () -> Void,
        onDelete: @escaping () -> Void
    ) {
        self.entry = entry
        self.pendingMutation = pendingMutation
        self.onEdit = onEdit
        self.onDelete = onDelete
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Image(systemName: entry.kind.sfSymbol)
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                Text(entry.kind.displayTitle)
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foreground.color)
                Text("·")
                    .foregroundStyle(palette.foregroundMuted.color)
                Text(entry.scope.displayTitle)
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
                Spacer(minLength: 4)
                if entry.readOnly {
                    HStack(spacing: 3) {
                        Image(systemName: "lock.fill")
                            .font(.system(size: 10, weight: .semibold))
                        Text("Read-only")
                            .font(GoatTokens.Typography.badge)
                    }
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, 7)
                    .padding(.vertical, 3)
                    .background(palette.groupedCard.color)
                    .clipShape(Capsule())
                }
                Text(entry.revision)
                    .font(GoatTokens.Typography.mono)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }

            Text(entry.title)
                .font(GoatTokens.Typography.rowTitle)
                .foregroundStyle(palette.foreground.color)

            Text(entry.content)
                .font(GoatTokens.Typography.body)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.leading)

            if !entry.tags.isEmpty {
                HStack(spacing: 6) {
                    ForEach(entry.tags.prefix(5), id: \.self) { tag in
                        Text("#\(tag)")
                            .font(GoatTokens.Typography.badge)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .padding(.horizontal, 8)
                            .padding(.vertical, 3)
                            .background(palette.groupedCard.color)
                            .clipShape(Capsule())
                    }
                    Spacer(minLength: 0)
                }
            }

            if let pendingMutation {
                mutationBadge(pendingMutation)
            }

            if !entry.readOnly {
                HStack(spacing: 8) {
                    GoatSecondaryButton("Edit", systemImage: "pencil", action: onEdit)
                    GoatSecondaryButton("Delete", systemImage: "trash", isDestructive: true, action: onDelete)
                    Spacer(minLength: 0)
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .goatCardStyle(palette)
    }

    @ViewBuilder
    private func mutationBadge(_ mutation: PendingMemoryMutation) -> some View {
        switch mutation.status {
        case .queued, .inFlight:
            Text(isDelete(mutation) ? "Pending delete" : "Pending edit")
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(palette.warning.color)
        case .conflict(let actualRevision):
            Text("Revision conflict (remote \(actualRevision))")
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(palette.danger.color)
                .goatTabularDigits()
        case .failed(let reason):
            Text("Failed: \(reason)")
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(palette.danger.color)
        case .committed, .cancelled:
            EmptyView()
        }
    }

    private func isDelete(_ mutation: PendingMemoryMutation) -> Bool {
        if case .delete = mutation.kind { return true }
        return false
    }
}

/// Strip surfacing queued and conflicted memory mutations with Flush and per-item Cancel controls.
public struct MemoryPendingQueueStrip: View {
    @Environment(\.goatPalette) private var palette
    public let pendingMutations: [PendingMemoryMutation]
    public let conflictedMutations: [PendingMemoryMutation]
    public let isFlushing: Bool
    public let onFlush: () -> Void
    public let onCancel: (String) -> Void
    public let onDismissConflict: (String) -> Void

    public init(
        pendingMutations: [PendingMemoryMutation],
        conflictedMutations: [PendingMemoryMutation],
        isFlushing: Bool,
        onFlush: @escaping () -> Void,
        onCancel: @escaping (String) -> Void,
        onDismissConflict: @escaping (String) -> Void
    ) {
        self.pendingMutations = pendingMutations
        self.conflictedMutations = conflictedMutations
        self.isFlushing = isFlushing
        self.onFlush = onFlush
        self.onCancel = onCancel
        self.onDismissConflict = onDismissConflict
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Image(systemName: "tray.full")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(palette.warning.color)
                Text("Pending queue (\(pendingMutations.count))")
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
                    .goatTabularDigits()
                Spacer()
                if !pendingMutations.isEmpty {
                    GoatPrimaryButton(
                        isFlushing ? "Syncing..." : "Flush queue",
                        isDisabled: isFlushing,
                        action: onFlush
                    )
                }
            }

            ForEach(pendingMutations) { mutation in
                HStack(spacing: 8) {
                    Text(summaryLabel(for: mutation))
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    Spacer()
                    GoatSecondaryButton("Undo") {
                        onCancel(mutation.mutationId)
                    }
                }
            }

            ForEach(conflictedMutations) { mutation in
                HStack(spacing: 8) {
                    Text("Conflict on \(mutation.entryId) (\(mutation.expectedRevision))")
                        .font(GoatTokens.Typography.caption)
                        .foregroundStyle(palette.danger.color)
                        .lineLimit(2)
                    Spacer()
                    GoatSecondaryButton("Dismiss") {
                        onDismissConflict(mutation.mutationId)
                    }
                }
            }
        }
        .padding(GoatTokens.Layout.cardPadding)
        .goatCardStyle(palette)
    }

    private func summaryLabel(for mutation: PendingMemoryMutation) -> String {
        switch mutation.kind {
        case .edit(let title, _, _):
            return "Edit \(title.isEmpty ? mutation.entryId : title) (\(mutation.expectedRevision))"
        case .delete:
            return "Delete \(mutation.entryId) (\(mutation.expectedRevision))"
        }
    }
}

/// Modal sheet for editing a writable memory entry before adding it to the mutation queue.
public struct MemoryEditSheetView: View {
    @Environment(\.goatPalette) private var palette
    @Bindable public var viewModel: MemoryViewModel

    public init(viewModel: MemoryViewModel) {
        self.viewModel = viewModel
    }

    public var body: some View {
        VStack(spacing: 0) {
            HStack {
                GoatSecondaryButton("Cancel") {
                    viewModel.cancelEditDraft()
                }
                Spacer()
                Text("Edit memory")
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
                Spacer()
                GoatPrimaryButton(
                    viewModel.activeEditDraft?.isSubmitting == true ? "Queueing..." : "Queue Edit",
                    isDisabled: viewModel.activeEditDraft?.isSubmitting == true
                ) {
                    Task { _ = await viewModel.submitActiveEdit() }
                }
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.vertical, 8)

            Divider().overlay(palette.border.color)

            if let draft = viewModel.activeEditDraft {
                ScrollView {
                    VStack(alignment: .leading, spacing: 12) {
                        Text("Revision guard: \(draft.expectedRevision) · \(draft.bucket.displayTitle) · \(draft.scope.displayTitle)")
                            .font(GoatTokens.Typography.mono)
                            .foregroundStyle(palette.foregroundMuted.color)

                        if let error = draft.validationError {
                            Text(error)
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.danger.color)
                        }

                        TextField(
                            "Title",
                            text: Binding(
                                get: { viewModel.activeEditDraft?.title ?? "" },
                                set: { viewModel.activeEditDraft?.title = $0 }
                            )
                        )
                        .font(GoatTokens.Typography.rowTitle)
                        .foregroundStyle(palette.foreground.color)
                        .textFieldStyle(.plain)
                        .padding(12)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(palette.groupedCard.color)
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                        )

                        TextEditor(
                            text: Binding(
                                get: { viewModel.activeEditDraft?.content ?? "" },
                                set: { viewModel.activeEditDraft?.content = $0 }
                            )
                        )
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foreground.color)
                        .scrollContentBackground(.hidden)
                        .padding(10)
                        .frame(minHeight: 160)
                        .background(palette.groupedCard.color)
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                        )

                        TextField(
                            "Tags (comma separated)",
                            text: Binding(
                                get: { viewModel.activeEditDraft?.tagsText ?? "" },
                                set: { viewModel.activeEditDraft?.tagsText = $0 }
                            )
                        )
                        .font(GoatTokens.Typography.body)
                        .foregroundStyle(palette.foreground.color)
                        .textFieldStyle(.plain)
                        .padding(12)
                        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                        .background(palette.groupedCard.color)
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                        )
                    }
                    .padding(GoatTokens.Layout.screenHorizontalPadding)
                }
            }
        }
        .background(palette.screen.color)
    }
}

/// Floating Undo Toast bar with >= 44pt `Undo` and dismiss controls.
public struct MemoryUndoToastView: View {
    @Environment(\.goatPalette) private var palette
    public let toast: MemoryUndoToastState
    public let onUndo: () -> Void
    public let onDismiss: () -> Void

    public init(
        toast: MemoryUndoToastState,
        onUndo: @escaping () -> Void,
        onDismiss: @escaping () -> Void
    ) {
        self.toast = toast
        self.onUndo = onUndo
        self.onDismiss = onDismiss
    }

    public var body: some View {
        HStack(spacing: 10) {
            Image(systemName: toast.isDelete ? "trash" : "pencil")
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(toast.isDelete ? palette.warning.color : palette.icon.color)
            Text(toast.message)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(2)
            Spacer(minLength: 4)
            GoatPrimaryButton("Undo", action: onUndo)
            Button(action: onDismiss) {
                Image(systemName: "xmark")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss undo toast")
        }
        .padding(.leading, 14)
        .padding(.trailing, 6)
        .padding(.vertical, 6)
        .goatCardStyle(palette)
    }
}
