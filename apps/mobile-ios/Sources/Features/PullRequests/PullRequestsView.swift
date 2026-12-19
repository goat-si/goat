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
        // P0-5: Drive debounced search via .task(id:) instead of async Binding.set so CJK IME composition stays intact.
        .task(id: viewModel.searchQuery) {
            let query = viewModel.searchQuery
            let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
            if query == viewModel.lastExecutedSearchQuery {
                if viewModel.snapshot != nil {
                    return
                }
                if trimmed.isEmpty, case .loading = viewModel.listState {
                    return
                }
            }
            if !trimmed.isEmpty {
                do {
                    try await Task.sleep(for: .milliseconds(200))
                } catch {
                    return
                }
            }
            guard !Task.isCancelled else { return }
            if query == viewModel.lastExecutedSearchQuery, viewModel.snapshot != nil {
                return
            }
            await viewModel.load()
        }
    }

    private var filterBar: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                GoatSearchField(
                    "Search PR title, #number, branch, author",
                    text: $viewModel.searchQuery
                )

                // PHIL-05: Keep the Watched toggle cleanly distinct from the mutually-exclusive state filter bar below.
                Button {
                    Task { await viewModel.toggleWatchedOnly() }
                } label: {
                    HStack(spacing: 5) {
                        Image(systemName: viewModel.watchedOnly ? "bell.fill" : "bell")
                            .font(.system(size: 14, weight: .medium))
                        if let watchedCount = viewModel.snapshot?.watchedCount ?? viewModel.lastKnownWatchedCount {
                            Text("\(watchedCount)")
                                .font(GoatTokens.Typography.badge)
                                .goatTabularDigits()
                        }
                    }
                    .foregroundStyle(viewModel.watchedOnly ? palette.primaryForeground.color : palette.foreground.color)
                    .padding(.horizontal, 12)
                    .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(viewModel.watchedOnly ? palette.primary.color : palette.groupedCard.color)
                    .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .strokeBorder(
                                viewModel.watchedOnly ? Color.clear : palette.border.color,
                                lineWidth: GoatTokens.Layout.borderWidth
                            )
                    )
                }
                .buttonStyle(.plain)
                .accessibilityLabel(viewModel.watchedOnly ? "Filter watched pull requests, active" : "Filter watched pull requests")
                .accessibilityAddTraits(viewModel.watchedOnly ? .isSelected : [])
            }

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(PrStateFilterOption.allCases) { option in
                        GoatFilterChip(option.rawValue, isSelected: viewModel.stateFilter == option) {
                            Task { await viewModel.selectStateFilter(option) }
                        }
                    }
                }
            }

            if let message = viewModel.actionMessage {
                PrActionFeedbackBanner(message: message, tone: viewModel.actionMessageTone)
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
                    // PHIL-01: Single grouped surface with hairline dividers instead of bordered card-per-row soup.
                    LazyVStack(alignment: .leading, spacing: 0) {
                        ForEach(Array(snap.items.enumerated()), id: \.element.id) { index, pr in
                            if index > 0 {
                                Divider().overlay(palette.border.color)
                            }
                            PrListRowView(
                                summary: pr,
                                onTap: { Task { await viewModel.openDetail(prID: pr.prID) } },
                                onToggleWatch: { Task { await viewModel.toggleWatch(prID: pr.prID, currentlyWatched: pr.watched) } }
                            )
                        }
                    }
                    .goatCardStyle(palette)
                    .padding(GoatTokens.Layout.screenHorizontalPadding)
                }
            }
        }
    }
}
