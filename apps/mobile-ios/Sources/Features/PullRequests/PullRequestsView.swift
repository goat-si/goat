import SwiftUI

public struct PullRequestsView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dismiss) private var dismiss
    @Bindable public var viewModel: PullRequestsViewModel
    public let onJumpToDiff: ((PrDetailItem) -> Void)?
    @State private var pendingDiffJumpDetail: PrDetailItem?

    public init(
        viewModel: PullRequestsViewModel,
        onJumpToDiff: ((PrDetailItem) -> Void)? = nil
    ) {
        self.viewModel = viewModel
        self.onJumpToDiff = onJumpToDiff
    }

    public var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                filterBar
                Divider().overlay(palette.border.color)
                listBody
            }
            .background(palette.screen.color.ignoresSafeArea())
            .navigationTitle("Pull Requests")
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
                    .accessibilityLabel("Refresh pull requests")
                }
            }
            .sheet(
                isPresented: Binding(
                    get: { viewModel.selectedPrID != nil },
                    set: { if !$0 { viewModel.closeDetail() } }
                ),
                onDismiss: {
                    if let detail = pendingDiffJumpDetail {
                        pendingDiffJumpDetail = nil
                        onJumpToDiff?(detail)
                        dismiss()
                    }
                }
            ) {
                PrDetailSheetView(viewModel: viewModel) { detail in
                    pendingDiffJumpDetail = detail
                    viewModel.closeDetail()
                }
                .environment(\.goatPalette, palette)
            }
        }
        .task(id: ObjectIdentifier(viewModel)) {
            if case .idle = viewModel.listState {
                await viewModel.load()
            }
        }
    }

    private var filterBar: some View {
        VStack(alignment: .leading, spacing: 10) {
            GoatSearchField(
                "Search PR title, #number, branch, author",
                text: Binding(
                    get: { viewModel.searchQuery },
                    set: { next in Task { await viewModel.updateSearchQuery(next) } }
                )
            )

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(PrStateFilterOption.allCases) { option in
                        GoatFilterChip(option.rawValue, isSelected: viewModel.stateFilter == option) {
                            Task { await viewModel.selectStateFilter(option) }
                        }
                    }
                    GoatFilterChip(
                        "Watched",
                        count: viewModel.snapshot?.watchedCount,
                        isSelected: viewModel.watchedOnly
                    ) {
                        Task { await viewModel.toggleWatchedOnly() }
                    }
                }
            }

            if let message = viewModel.actionMessage {
                Text(message)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
            }
        }
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.vertical, 10)
    }

    @ViewBuilder
    private var listBody: some View {
        switch viewModel.listState {
        case .idle, .loading:
            GoatLoadingSkeletonView(label: "Loading pull requests", rowCount: 4)
        case .failed(let message):
            GoatErrorStateView(
                title: "Could not load pull requests",
                message: message,
                onRetry: { Task { await viewModel.load() } }
            )
        case .loaded(let snap):
            if snap.items.isEmpty {
                GoatEmptyStateView(
                    symbolName: "arrow.triangle.pull",
                    title: "No pull requests found",
                    subtitle: "Adjust state, search, or watched filters to see more pull requests.",
                    actionTitle: "Reset filters",
                    onAction: { Task { await viewModel.resetFilters() } }
                )
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 10) {
                        ForEach(snap.items) { pr in
                            PrListRowView(
                                summary: pr,
                                onTap: { Task { await viewModel.openDetail(prID: pr.prID) } },
                                onToggleWatch: { Task { await viewModel.toggleWatch(prID: pr.prID, currentlyWatched: pr.watched) } }
                            )
                        }
                    }
                    .padding(GoatTokens.Layout.screenHorizontalPadding)
                }
            }
        }
    }
}
