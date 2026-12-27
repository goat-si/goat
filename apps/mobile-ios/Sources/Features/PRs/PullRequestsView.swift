import SwiftUI

/// Non-ScrollView content body for `PullRequestsView` so headless `ImageRenderer` snapshot tests
/// can render the full PR list chrome, filter strip, error banner, rows, footer, and empty states
/// cleanly in Light and Dark modes.
public struct PullRequestsListContentView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    @Bindable public var viewModel: PullRequestsViewModel
    public let onSelectEntry: ((PullRequestListEntry) -> Void)?
    public let onOpenFilterSearch: ((GoatPullRequestFilterSearchParams) -> Void)?

    public init(
        viewModel: PullRequestsViewModel,
        onSelectEntry: ((PullRequestListEntry) -> Void)? = nil,
        onOpenFilterSearch: ((GoatPullRequestFilterSearchParams) -> Void)? = nil
    ) {
        self.viewModel = viewModel
        self.onSelectEntry = onSelectEntry
        self.onOpenFilterSearch = onOpenFilterSearch
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var entries: [PullRequestListEntry] {
        viewModel.filteredEntries
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            PullRequestsListFiltersView(
                viewModel: viewModel,
                onOpenFilterSearch: onOpenFilterSearch
            )
            .padding(.top, 2)
            .padding(.bottom, 10)

            if !viewModel.listErrors.isEmpty && !entries.isEmpty {
                PullRequestListErrorsBannerView(messages: viewModel.listErrors.map { PullRequestErrorText.known($0) })
            }

            if viewModel.loadState == .loading && !viewModel.hasLoadedOnce {
                loadingBody
            } else if entries.isEmpty {
                emptyBody
            } else {
                rowsBody
                footerBody
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.screen.color)
    }

    private var loadingBody: some View {
        VStack(spacing: 12) {
            ProgressView()
                .tint(palette.primary.color)
                .accessibilityLabel(GoatL10n.sourceText("Loading pull requests", locale: effectiveLocale))
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 48)
    }

    private var emptyBody: some View {
        let reason = viewModel.emptyReason
        return VStack(spacing: 8) {
            Text(reason.title(effectiveLocale))
                .font(.system(size: 20, weight: .semibold))
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.center)
            Text(reason.detail(effectiveLocale))
                .font(.system(size: 15, weight: .regular))
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
                .lineSpacing(2)
        }
        .frame(maxWidth: .infinity)
        .padding(.horizontal, 32)
        .padding(.top, 56)
        .padding(.bottom, 32)
    }

    private var rowsBody: some View {
        LazyVStack(alignment: .leading, spacing: 0) {
            ForEach(Array(entries.enumerated()), id: \.element.id) { index, entry in
                PullRequestListRowView(
                    entry: entry,
                    canMutate: viewModel.canMutateEntry(entry),
                    isBusy: viewModel.busyEntryKey == entry.id,
                    showSeparator: index < entries.count - 1,
                    onSelect: { handleOpen(entry) },
                    onRequestReview: { handleRequestReview(entry) },
                    onRequestMutation: { mutation in
                        viewModel.requestMutationConfirmation(for: entry, mutation: mutation)
                    }
                )
            }
        }
        .background(palette.card.color)
        .overlay(alignment: .top) {
            Rectangle()
                .fill(palette.hairlineColor)
                .frame(height: GoatTokens.Layout.hairlineWidth)
        }
        .overlay(alignment: .bottom) {
            Rectangle()
                .fill(palette.hairlineColor)
                .frame(height: GoatTokens.Layout.hairlineWidth)
        }
    }

    @ViewBuilder
    private var footerBody: some View {
        if viewModel.isLoadingMore {
            HStack {
                Spacer()
                ProgressView()
                    .tint(palette.primary.color)
                    .accessibilityLabel(GoatL10n.sourceText("Loading more pull requests", locale: effectiveLocale))
                Spacer()
            }
            .padding(.vertical, 20)
        } else if let loadMoreError = viewModel.loadMoreError {
            VStack(spacing: 8) {
                Text(loadMoreError)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.center)
                GoatSecondaryButton(GoatL10n.string(.actionRetry, locale: effectiveLocale)) {
                    Task { await viewModel.loadMore(retry: true) }
                }
                .accessibilityLabel(GoatL10n.sourceText("Retry loading more pull requests", locale: effectiveLocale))
            }
            .frame(maxWidth: .infinity)
            .padding(.horizontal, 24)
            .padding(.vertical, 16)
        } else if viewModel.hasMore {
            HStack {
                Spacer()
                GoatSecondaryButton(GoatL10n.string(.threadsLoadMore, locale: effectiveLocale)) {
                    Task { await viewModel.loadMore() }
                }
                .accessibilityLabel(GoatL10n.sourceText("Load more pull requests", locale: effectiveLocale))
                Spacer()
            }
            .padding(.vertical, 16)
        }
    }

    private func handleOpen(_ entry: PullRequestListEntry) {
        if let onSelectEntry {
            onSelectEntry(entry)
            return
        }
        navigator?.navigate(
            .pullRequest(
                environmentId: entry.environmentId,
                projectId: entry.projectId,
                repository: entry.repository,
                number: entry.number,
                host: entry.host,
                threadId: nil,
                navigationUrl: entry.url
            )
        )
    }

    private func handleRequestReview(_ entry: PullRequestListEntry) {
        Task {
            if let target = await viewModel.prepareRequestReview(for: entry) {
                navigator?.navigate(.pullRequestReviewers(target))
            }
        }
    }
}

/// RN-parity pushed Pull Requests list screen (`PullRequestsScreen.tsx`).
/// Participates directly in the host navigation stack without adding modal chrome or legacy controls.
public struct PullRequestsView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Bindable public var viewModel: PullRequestsViewModel
    public let onJumpToDiff: ((PrDetailItem) -> Void)?
    @State private var showIssuesSheet = false

    public init(
        viewModel: PullRequestsViewModel,
        onJumpToDiff: ((PrDetailItem) -> Void)? = nil
    ) {
        self.viewModel = viewModel
        self.onJumpToDiff = onJumpToDiff
    }

    public var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        ScrollView {
            PullRequestsListContentView(viewModel: viewModel)
        }
        .background(palette.screen.color.ignoresSafeArea())
        .refreshable {
            await viewModel.pullToRefresh()
        }
        #if os(iOS)
        .searchable(
            text: $viewModel.searchQuery,
            placement: .navigationBarDrawer(displayMode: .automatic),
            prompt: GoatL10n.sourceText("Search pull requests", locale: effectiveLocale)
        )
        .navigationBarTitleDisplayMode(.inline)
        #else
        .searchable(text: $viewModel.searchQuery, prompt: GoatL10n.sourceText("Search pull requests", locale: effectiveLocale))
        #endif
        .navigationTitle(GoatL10n.string(.prTitle, locale: effectiveLocale))
        .toolbar {
            if viewModel.coordinator.underlyingClient is any ForgeIssuesClientProtocol {
                ToolbarItem(placement: .primaryAction) {
                    Button {
                        showIssuesSheet = true
                    } label: {
                        Label(
                            PullRequestExtendedL10n.issuesButton(locale: effectiveLocale),
                            systemImage: "exclamationmark.circle"
                        )
                    }
                    .accessibilityLabel(PullRequestExtendedL10n.issuesButton(locale: effectiveLocale))
                }
            }
        }
        .sheet(isPresented: $showIssuesSheet) {
            if let issuesClient = viewModel.coordinator.underlyingClient as? any ForgeIssuesClientProtocol {
                ForgeIssuesListView(client: issuesClient)
            }
        }
        .task(id: ObjectIdentifier(viewModel)) {
            if viewModel.loadState == .idle {
                await viewModel.load()
            }
        }
        .task(id: viewModel.preferences.filtersDocument.environmentId) {
            await viewModel.observeLiveRefreshes()
        }
        .task(id: viewModel.searchQuery) {
            let query = viewModel.searchQuery
            let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
            if query == viewModel.lastExecutedSearchQuery && viewModel.hasLoadedOnce {
                return
            }
            if !trimmed.isEmpty {
                do {
                    try await Task.sleep(for: .milliseconds(180))
                } catch {
                    return
                }
            }
            guard !Task.isCancelled else { return }
            if query == viewModel.lastExecutedSearchQuery && viewModel.hasLoadedOnce {
                return
            }
            await viewModel.load()
        }
        .onChange(of: viewModel.coordinator.listRefreshNonce) { _, _ in
            viewModel.scheduleLoad(refresh: false)
        }
        .onChange(of: viewModel.preferences.filtersDocument) { _, nextDocument in
            guard nextDocument != viewModel.lastLoadedFiltersDocument else { return }
            viewModel.scheduleLoad(refresh: false)
        }
        .onDisappear {
            viewModel.cancelPendingLoad()
        }
        .confirmationDialog(
            viewModel.pendingConfirmation?.dialogTitle ?? "",
            isPresented: Binding(
                get: { viewModel.pendingConfirmation != nil },
                set: { if !$0 { viewModel.cancelConfirmation() } }
            ),
            titleVisibility: .visible
        ) {
            if let pending = viewModel.pendingConfirmation {
                Button(
                    pending.actionTitle,
                    role: pending.isDestructive ? .destructive : nil
                ) {
                    Task { await viewModel.confirmPendingAction(pending) }
                }
                Button(GoatL10n.string(.actionCancel, locale: effectiveLocale), role: .cancel) {
                    viewModel.cancelConfirmation()
                }
            }
        } message: {
            if let pending = viewModel.pendingConfirmation {
                Text(pending.dialogMessage)
            }
        }
        .alert(
            viewModel.activeAlert?.title ?? "",
            isPresented: Binding(
                get: { viewModel.activeAlert != nil },
                set: { if !$0 { viewModel.activeAlert = nil } }
            )
        ) {
            Button(GoatL10n.sourceText("OK", locale: effectiveLocale), role: .cancel) { viewModel.activeAlert = nil }
        } message: {
            Text(viewModel.activeAlert?.message ?? "")
        }
    }
}
