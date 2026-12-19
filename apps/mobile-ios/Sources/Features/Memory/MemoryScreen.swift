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
        .confirmationDialog(
            "Delete memory entry?",
            isPresented: Binding(
                get: { viewModel.pendingDeleteConfirmation != nil },
                set: { isPresented in
                    if !isPresented {
                        viewModel.cancelDeleteConfirmation()
                    }
                }
            ),
            titleVisibility: .visible
        ) {
            Button("Queue Delete", role: .destructive) {
                if let capturedTarget = viewModel.pendingDeleteConfirmation {
                    Task { _ = await viewModel.confirmDelete(target: capturedTarget) }
                }
            }
            Button("Cancel", role: .cancel) {
                viewModel.cancelDeleteConfirmation()
            }
        } message: {
            if let target = viewModel.pendingDeleteConfirmation {
                Text("Queue deletion of \"\(target.title)\" (\(target.bucket.displayTitle) · \(target.scope.displayTitle) · \(target.expectedRevision))?")
            }
        }
        .confirmationDialog(
            "Flush memory queue?",
            isPresented: Binding(
                get: { viewModel.pendingFlushConfirmation != nil },
                set: { isPresented in
                    if !isPresented {
                        viewModel.cancelFlushConfirmation()
                    }
                }
            ),
            titleVisibility: .visible
        ) {
            Button("Commit Changes", role: .destructive) {
                if let capturedSummary = viewModel.pendingFlushConfirmation {
                    Task { _ = await viewModel.confirmFlush(summary: capturedSummary) }
                }
            }
            Button("Cancel", role: .cancel) {
                viewModel.cancelFlushConfirmation()
            }
        } message: {
            if let summary = viewModel.pendingFlushConfirmation {
                Text(summary.descriptionText)
            }
        }
        .task {
            if case .idle = viewModel.loadState {
                await viewModel.load()
            }
        }
    }

    private var controlsHeader: some View {
        VStack(alignment: .leading, spacing: 10) {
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

            // Unified secondary filter grammar: monochrome dropdown menus (`PHIL-05`, zero pill soup).
            HStack(spacing: 8) {
                Menu {
                    ForEach(MemoryScope.allCases) { scope in
                        Button {
                            viewModel.setScope(scope)
                        } label: {
                            if viewModel.searchState.scope == scope {
                                Label(scope.displayTitle, systemImage: "checkmark")
                            } else {
                                Text(scope.displayTitle)
                            }
                        }
                    }
                } label: {
                    filterMenuLabel(
                        title: viewModel.searchState.scope.displayTitle,
                        isNonDefault: viewModel.searchState.scope != .all
                    )
                }
                .accessibilityLabel("Filter scope: \(viewModel.searchState.scope.displayTitle)")

                Menu {
                    Button {
                        viewModel.setKindFilter(nil)
                    } label: {
                        if viewModel.searchState.kindFilter == nil {
                            Label("All Types", systemImage: "checkmark")
                        } else {
                            Text("All Types")
                        }
                    }
                    ForEach(MemoryEntryKind.allCases) { kind in
                        Button {
                            viewModel.setKindFilter(kind)
                        } label: {
                            if viewModel.searchState.kindFilter == kind {
                                Label(kind.displayTitle, systemImage: "checkmark")
                            } else {
                                Text(kind.displayTitle)
                            }
                        }
                    }
                } label: {
                    filterMenuLabel(
                        title: viewModel.searchState.kindFilter?.displayTitle ?? "All Types",
                        isNonDefault: viewModel.searchState.kindFilter != nil
                    )
                }
                .accessibilityLabel("Filter entry type: \(viewModel.searchState.kindFilter?.displayTitle ?? "All Types")")

                if viewModel.selectedBucketTab == .bot && !viewModel.knownBotIds.isEmpty {
                    Menu {
                        Button {
                            viewModel.selectBot(nil)
                        } label: {
                            if viewModel.selectedBotId == nil {
                                Label("All Bots", systemImage: "checkmark")
                            } else {
                                Text("All Bots")
                            }
                        }
                        ForEach(viewModel.knownBotIds, id: \.self) { botId in
                            Button {
                                viewModel.selectBot(botId)
                            } label: {
                                if viewModel.selectedBotId == botId {
                                    Label(botId, systemImage: "checkmark")
                                } else {
                                    Text(botId)
                                }
                            }
                        }
                    } label: {
                        filterMenuLabel(
                            title: viewModel.selectedBotId ?? "All Bots",
                            isNonDefault: viewModel.selectedBotId != nil
                        )
                    }
                    .accessibilityLabel("Filter bot: \(viewModel.selectedBotId ?? "All Bots")")
                }

                Spacer(minLength: 0)

                if viewModel.hasActiveFilters {
                    Button("Clear") {
                        viewModel.clearFilters()
                    }
                    .font(GoatTokens.Typography.pill)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .buttonStyle(.plain)
                    .goatMinTouchTarget()
                    .accessibilityLabel("Clear memory filters")
                }
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 10)
        .background(palette.screen.color)
    }

    private func filterMenuLabel(title: String, isNonDefault: Bool) -> some View {
        HStack(spacing: 5) {
            Text(title)
                .font(GoatTokens.Typography.pill)
                .lineLimit(1)
            Image(systemName: "chevron.down")
                .font(.system(size: 11, weight: .semibold))
        }
        .foregroundStyle(isNonDefault ? palette.primaryForeground.color : palette.foreground.color)
        .padding(.horizontal, 12)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .background(isNonDefault ? palette.primary.color : palette.groupedCard.color)
        .clipShape(Capsule())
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
                            onFlush: { viewModel.requestFlushConfirmation() },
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
                                    onDelete: { viewModel.requestDeleteConfirmation(for: entry) }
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
                symbolName: "archivebox",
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
