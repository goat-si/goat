import SwiftUI

/// Memory v2 browser surface with `Shared` vs `Bot` bucket tabs, scope & kind filters,
/// honest incomplete-scan banner, pending mutation queue strip, edit sheet, and floating Undo Toast.
public struct MemoryScreen: View {
    @Environment(\.goatPalette) private var palette
    @State private var viewModel: MemoryViewModel
    public let onBack: (() -> Void)?

    public init(
        client: any MemoryClientProtocol,
        onBack: (() -> Void)? = nil
    ) {
        self._viewModel = State(initialValue: MemoryViewModel(client: client))
        self.onBack = onBack
    }

    public init(
        viewModel: MemoryViewModel,
        onBack: (() -> Void)? = nil
    ) {
        self._viewModel = State(initialValue: viewModel)
        self.onBack = onBack
    }

    public var body: some View {
        ZStack(alignment: .bottom) {
            VStack(spacing: 0) {
                MemoryHeaderBar(
                    entryCount: viewModel.filteredEntries.count,
                    onBack: onBack,
                    onRefresh: { Task { await viewModel.load() } }
                )

                Divider().overlay(palette.border.color)

                controlsHeader

                memoryBody
            }

            if let toast = viewModel.undoToast {
                MemoryUndoToastView(
                    toast: toast,
                    onUndo: { Task { _ = await viewModel.undoLastMutation() } },
                    onDismiss: { viewModel.dismissUndoToast() }
                )
                .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
                .padding(.bottom, 12)
            }
        }
        .background(palette.screen.color)
        .sheet(
            isPresented: Binding(
                get: { viewModel.activeEditDraft != nil },
                set: { isPresented in
                    if !isPresented {
                        viewModel.cancelEditDraft()
                    }
                }
            )
        ) {
            MemoryEditSheetView(viewModel: viewModel)
                .environment(\.goatPalette, palette)
        }
        .task {
            if case .idle = viewModel.loadState {
                await viewModel.load()
            }
        }
    }

    private var controlsHeader: some View {
        VStack(alignment: .leading, spacing: 8) {
            MemoryBucketSegmentedControl(
                selectedTab: viewModel.selectedBucketTab,
                knownBotIds: viewModel.knownBotIds,
                selectedBotId: viewModel.selectedBotId,
                onSelectTab: { viewModel.selectBucketTab($0) },
                onSelectBot: { viewModel.selectBot($0) }
            )

            GoatSearchField(
                "Search facts, rules, preferences, or tags",
                text: Binding(
                    get: { viewModel.searchState.query },
                    set: { viewModel.setQuery($0) }
                )
            )

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(MemoryScope.allCases) { scope in
                        GoatFilterChip(
                            scope.displayTitle,
                            isSelected: viewModel.searchState.scope == scope
                        ) {
                            viewModel.setScope(scope)
                        }
                    }

                    GoatFilterChip(
                        "All Types",
                        isSelected: viewModel.searchState.kindFilter == nil
                    ) {
                        viewModel.setKindFilter(nil)
                    }

                    ForEach(MemoryEntryKind.allCases) { kind in
                        GoatFilterChip(
                            kind.displayTitle,
                            isSelected: viewModel.searchState.kindFilter == kind
                        ) {
                            viewModel.setKindFilter(kind)
                        }
                    }
                }
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 10)
        .background(palette.screen.color)
    }

    @ViewBuilder
    private var memoryBody: some View {
        switch viewModel.loadState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: "Loading memory", rowCount: 3)
        case .offline(let message):
            GoatErrorStateView(
                symbolName: "wifi.slash",
                title: "Memory offline",
                message: message,
                retryTitle: "Reconnect",
                onRetry: { Task { await viewModel.load() } }
            )
        case .failed(let message):
            GoatErrorStateView(
                title: "Could not load memory",
                message: message,
                onRetry: { Task { await viewModel.load() } }
            )
        case .loaded:
            ScrollView {
                VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                    if viewModel.isIncompleteScan {
                        MemoryIncompleteScanBanner(
                            message: viewModel.incompleteScanMessage,
                            onRetry: { Task { await viewModel.load() } }
                        )
                    }

                    if let error = viewModel.actionErrorMessage {
                        errorNoticeRow(error)
                    }

                    if !viewModel.pendingMutations.isEmpty || !viewModel.conflictedMutations.isEmpty {
                        MemoryPendingQueueStrip(
                            pendingMutations: viewModel.pendingMutations,
                            conflictedMutations: viewModel.conflictedMutations,
                            isFlushing: viewModel.isFlushingQueue,
                            onFlush: { Task { _ = await viewModel.flushPendingMutations() } },
                            onCancel: { id in Task { _ = await viewModel.cancelMutation(mutationId: id) } },
                            onDismissConflict: { id in viewModel.dismissConflictedMutation(mutationId: id) }
                        )
                    }

                    let items = viewModel.filteredEntries
                    if items.isEmpty {
                        emptyContentView
                    } else {
                        LazyVStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                            ForEach(items) { entry in
                                MemoryEntryCardView(
                                    entry: entry,
                                    pendingMutation: viewModel.pendingMutation(for: entry.entryId),
                                    onEdit: { viewModel.beginEdit(for: entry) },
                                    onDelete: { Task { _ = await viewModel.queueDelete(for: entry) } }
                                )
                            }
                        }
                    }
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
                .padding(.bottom, viewModel.undoToast == nil ? 0 : 76)
            }
            .refreshable {
                await viewModel.load()
            }
        }
    }

    @ViewBuilder
    private var emptyContentView: some View {
        if viewModel.isIncompleteScan {
            GoatEmptyStateView(
                symbolName: "exclamationmark.triangle",
                title: viewModel.emptyStateTitle,
                subtitle: viewModel.emptyStateSubtitle,
                actionTitle: "Retry scan",
                onAction: { Task { await viewModel.load() } }
            )
        } else if viewModel.hasActiveFilters {
            GoatEmptyStateView(
                symbolName: "line.3.horizontal.decrease.circle",
                title: viewModel.emptyStateTitle,
                subtitle: viewModel.emptyStateSubtitle,
                actionTitle: "Clear filters",
                onAction: { viewModel.clearFilters() }
            )
        } else {
            GoatEmptyStateView(
                symbolName: "brain",
                title: viewModel.emptyStateTitle,
                subtitle: viewModel.emptyStateSubtitle
            )
        }
    }

    private func errorNoticeRow(_ message: String) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "exclamationmark.circle")
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(palette.danger.color)
            Text(message)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.danger.color)
            Spacer()
            Button {
                viewModel.dismissError()
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .goatMinTouchTarget()
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss error")
        }
        .padding(.horizontal, 12)
        .goatCardStyle(palette)
    }
}
