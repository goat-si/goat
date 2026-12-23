import SwiftUI

/// Pushed Pull Request detail screen (`GoatRoute.pullRequest`).
/// Never wraps its own `NavigationStack` and never shows inline Approve / Request Changes buttons.
public struct PullRequestDetailView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.openURL) private var openURL
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?

    @State private var viewModel: PullRequestDetailViewModel
    @State private var scrollToFilesNonce = 0
    @State private var pendingFilesScroll = false

    public init(
        target: GoatPullRequestTarget,
        coordinator: PullRequestCoordinatorStore,
        viewModel: PullRequestDetailViewModel? = nil
    ) {
        self._viewModel = State(
            initialValue: viewModel ?? PullRequestDetailViewModel(target: target, coordinator: coordinator)
        )
    }

    private var effectiveLocale: Locale {
        GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
    }

    private var subtitleText: String {
        viewModel.isConnected
            ? viewModel.target.repository
            : "\(viewModel.target.repository) · \(GoatL10n.string(.commonOffline, locale: effectiveLocale))"
    }

    private var canDrawDraftThread: Bool {
        PullRequestThreadNavigationHelper.canDrawDraft(navigator: navigator)
    }

    private var drawableLinkedThreads: [PullRequestLinkedThread] {
        PullRequestThreadNavigationHelper.drawableLinkedThreads(
            from: viewModel.linkedThreads,
            target: viewModel.target,
            navigator: navigator
        )
    }

    private var canSubmitReview: Bool {
        guard let detail = viewModel.detail else { return false }
        let isOpen = detail.entry.state == .open || detail.entry.state == .draft
        return viewModel.isConnected && isOpen && !detail.capabilities.reviewPermissions.verdicts.isEmpty
    }

    private var canAddComment: Bool {
        viewModel.isConnected && (viewModel.detail?.capabilities.comment == true)
    }

    private var canEditChangeRequest: Bool {
        viewModel.isConnected && (viewModel.detail?.capabilities.canEditChangeRequest == true)
    }

    private var canEditMaintainerEdits: Bool {
        viewModel.isConnected && (viewModel.detail?.capabilities.canEditMaintainerEdits == true)
    }

    private var showSubmitReview: Bool {
        viewModel.pendingReviewCommentCount > 0 && canSubmitReview
    }

    private var showPrimaryToolbarAction: Bool {
        showSubmitReview || !drawableLinkedThreads.isEmpty || canDrawDraftThread
    }

    private var showAIHelpers: Bool {
        // Prompted AI helpers require a draft-capable destination (or composer-draft injection once #6567 lands)
        // so task prompts are never silently discarded on existing threads.
        canDrawDraftThread
    }

    public var body: some View {
        VStack(spacing: 0) {
            fallbackSubtitleHeader
            if let feedback = viewModel.feedbackMessage {
                feedbackBanner(feedback, isError: viewModel.feedbackIsError)
            }
            tabBody
        }
        .background(palette.screen.color.ignoresSafeArea())
        .safeAreaInset(edge: .bottom, spacing: 0) { floatingBottomToolbar }
        .navigationTitle(PullRequestNumberFormatting.numberTag(viewModel.target.number))
        .modifier(PullRequestNavigationSubtitleModifier(subtitle: subtitleText))
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .toolbar {
            ToolbarItem(placement: trailingPlacement) { overflowMenu }
        }
        .confirmationDialog(
            viewModel.pendingConfirmation?.title ?? "",
            isPresented: Binding(
                get: { viewModel.pendingConfirmation != nil },
                set: { if !$0 { viewModel.pendingConfirmation = nil } }
            ),
            titleVisibility: .visible
        ) {
            if let confirmation = viewModel.pendingConfirmation {
                Button(confirmation.confirmTitle, role: confirmation.isDestructive ? .destructive : nil) {
                    Task { await viewModel.confirmPendingAction() }
                }
                Button(GoatL10n.string(.actionCancel, locale: effectiveLocale), role: .cancel) { viewModel.pendingConfirmation = nil }
            }
        } message: {
            if let confirmation = viewModel.pendingConfirmation { Text(confirmation.message) }
        }
        .task(id: viewModel.target.storageKey) {
            if viewModel.detail == nil { await viewModel.loadAll() }
            await viewModel.observeLivePullRequest()
        }
        .task(id: viewModel.coordinator.refreshNonce(for: viewModel.target)) {
            if viewModel.coordinator.refreshNonce(for: viewModel.target) > 0 { await viewModel.loadAll() }
        }
    }

    private var trailingPlacement: ToolbarItemPlacement {
        #if os(iOS)
        return .topBarTrailing
        #else
        return .primaryAction
        #endif
    }

    // MARK: - Header & Tabs

    @ViewBuilder
    private var fallbackSubtitleHeader: some View {
        if #available(iOS 26.0, macOS 26.0, *) {
            EmptyView()
        } else {
            HStack {
                Text(subtitleText)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
                Spacer(minLength: 0)
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.top, 4)
            .padding(.bottom, 2)
        }
    }

    private var sharedTabHeader: some View {
        VStack(alignment: .leading, spacing: 12) {
            PullRequestIdentityHeaderView(viewModel: viewModel)
            Picker(
                "Pull request section",
                selection: Binding(get: { viewModel.selectedTab }, set: { viewModel.selectedTab = $0 })
            ) {
                ForEach(viewModel.availableTabs) { tab in
                    Text(tab.localizedTitle(locale: effectiveLocale)).tag(tab)
                }
            }
            .pickerStyle(.segmented)
        }
    }

    @ViewBuilder
    private var tabBody: some View {
        if viewModel.isLoading && viewModel.detail == nil {
            GoatLoadingSkeletonView(label: "Loading pull request…", rowCount: 4)
        } else if let errorMessage = viewModel.loadErrorMessage, viewModel.detail == nil {
            GoatErrorStateView(
                title: "Couldn't load pull request",
                message: errorMessage,
                onRetry: { Task { await viewModel.loadAll() } }
            )
        } else {
            switch viewModel.selectedTab {
            case .overview:
                ScrollViewReader { proxy in
                    tabScrollContainer {
                        PullRequestOverviewContentView(viewModel: viewModel, showsIdentity: false)
                    }
                    .task(id: scrollToFilesNonce) {
                        guard pendingFilesScroll else { return }
                        await Task.yield()
                        withAnimation { proxy.scrollTo("pr-overview-files", anchor: .top) }
                        pendingFilesScroll = false
                    }
                }
            case .guide:
                tabScrollContainer {
                    PullRequestGuideTabContentView(
                        target: viewModel.target,
                        coordinator: viewModel.coordinator,
                        envelope: viewModel.guideEnvelope,
                        isBusy: viewModel.isGuideBusy,
                        errorMessage: viewModel.guideErrorMessage,
                        onRefresh: { await viewModel.loadGuide() },
                        onGenerate: { await viewModel.generateGuide() }
                    )
                }
            case .activity:
                tabScrollContainer {
                    PullRequestActivityContentView(viewModel: viewModel)
                }
            case .workflows:
                tabScrollContainer {
                    if viewModel.supportsExtendedTabs {
                        PullRequestWorkflowRunsTabView(
                            target: viewModel.target,
                            headSha: viewModel.detail?.entry.headSha ?? "",
                            canWrite: viewModel.canWrite,
                            refreshNonce: viewModel.coordinator.refreshNonce(for: viewModel.target) &+ viewModel.tabRefreshNonce,
                            canDispatch: viewModel.canPerform(.dispatchWorkflow),
                            client: viewModel.coordinator.client
                        )
                    }
                }
            case .deployments:
                tabScrollContainer {
                    if viewModel.supportsExtendedTabs {
                        PullRequestDeploymentsTabView(
                            target: viewModel.target,
                            canWrite: viewModel.canWrite,
                            refreshNonce: viewModel.coordinator.refreshNonce(for: viewModel.target) &+ viewModel.tabRefreshNonce,
                            client: viewModel.coordinator.client
                        )
                    }
                }
            }
        }
    }

    private func tabScrollContainer<Content: View>(@ViewBuilder content: () -> Content) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: GoatTokens.Layout.sectionSpacing) {
                sharedTabHeader
                content()
            }
            .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
            .padding(.top, 6)
            .padding(.bottom, 24)
        }
        .refreshable { await viewModel.refresh() }
    }

    private func feedbackBanner(_ message: String, isError: Bool) -> some View {
        HStack(spacing: 8) {
            Image(systemName: isError ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(isError ? palette.danger.color : palette.statusOnline.color)
            Text(message)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(2)
            Spacer(minLength: 4)
            Button { viewModel.clearFeedback() } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .frame(width: 28, height: 28)
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Dismiss message")
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(
                    isError ? palette.danger.color.opacity(0.45) : palette.border.color,
                    lineWidth: GoatTokens.Layout.borderWidth
                )
        )
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.top, 4)
    }

    // MARK: - Overflow Menu (RN 10-item order & capability gating)

    private var overflowMenu: some View {
        let detail = viewModel.detail
        let entry = detail?.entry
        let capabilities = detail?.capabilities
        let providerName = entry?.providerName ?? "provider"
        let prURLString = entry?.url ?? viewModel.target.navigationUrl ?? ""
        let prURL = URL(string: prURLString)
        let isOpen = entry?.state == .open || entry?.state == .draft
        let isMerged = entry?.state == .merged
        let hasLeadingActions = canSubmitReview || canAddComment || canEditChangeRequest || canEditMaintainerEdits

        return Menu {
            if canSubmitReview {
                Button {
                    navigator?.navigate(.pullRequestReview(.init(target: viewModel.target, mode: .review)))
                } label: { Label("Submit review", systemImage: "text.bubble") }
            }
            if canAddComment {
                Button {
                    navigator?.navigate(.pullRequestReview(.init(target: viewModel.target, mode: .comment)))
                } label: { Label("Add comment", systemImage: "plus.bubble") }
            }
            if canEditChangeRequest {
                Button {
                    navigator?.navigate(.pullRequestEdit(.init(target: viewModel.target, field: .title)))
                } label: { Label("Edit title", systemImage: "pencil") }
                Button {
                    navigator?.navigate(.pullRequestEdit(.init(target: viewModel.target, field: .body)))
                } label: { Label("Edit description", systemImage: "doc.text") }
            }
            if let detail, canEditMaintainerEdits {
                Button { Task { await viewModel.toggleMaintainerEdits() } } label: {
                    Label("Allow edits from maintainers", systemImage: detail.maintainerCanModify ? "checkmark" : "circle")
                }
                .disabled(!viewModel.canWrite || viewModel.isPerformingAction)
            }
            if hasLeadingActions { Divider() }

            if let prURL {
                Button { openURL(prURL) } label: { Label("Open on \(providerName)", systemImage: "arrow.up.right") }
            }
            if !prURLString.isEmpty {
                Button {
                    PullRequestClipboardHelper.copy(prURLString)
                    viewModel.showFeedback("Link copied.", isError: false)
                } label: { Label("Copy link", systemImage: "link") }
            }
            if let prURL {
                ShareLink(item: prURL) { Label(GoatL10n.string(.actionShare, locale: effectiveLocale), systemImage: "square.and.arrow.up") }
            }

            if entry != nil, !isMerged, viewModel.canWrite {
                let singular = entry?.changeRequestSingular ?? "pull request"
                Divider()
                Button(role: isOpen ? .destructive : nil) {
                    viewModel.requestConfirmation(for: isOpen ? .close : .reopen)
                } label: {
                    Label(
                        isOpen ? "Close \(singular)" : "Reopen \(singular)",
                        systemImage: isOpen ? "xmark.circle" : "arrow.uturn.left.circle"
                    )
                }
                .disabled(viewModel.isPerformingAction)
            }
            if entry != nil, capabilities?.deleteBranch == true, !isOpen {
                Button(role: .destructive) { viewModel.requestConfirmation(for: .deleteBranch) } label: {
                    Label("Delete branch", systemImage: "trash")
                }
                .disabled(!viewModel.canWrite || viewModel.isPerformingAction)
            }
        } label: {
            Image(systemName: "ellipsis.circle")
                .font(.system(size: 18, weight: .medium))
                .foregroundStyle(palette.icon.color)
                .frame(minWidth: 36, minHeight: 36)
        }
        .accessibilityLabel("Pull request actions")
    }

    // MARK: - Bottom Floating Toolbar

    private var floatingBottomToolbar: some View {
        HStack(spacing: 10) {
            if showAIHelpers { aiHelpersMenu }
            if showPrimaryToolbarAction {
                primaryToolbarButton.frame(maxWidth: .infinity)
            } else {
                Spacer(minLength: 0)
            }
            Button {
                pendingFilesScroll = true
                if viewModel.selectedTab != .overview { viewModel.selectedTab = .overview }
                scrollToFilesNonce &+= 1
            } label: {
                Image(systemName: "doc.text.magnifyingglass")
                    .font(.system(size: 16, weight: .medium))
                    .foregroundStyle(palette.icon.color)
                    .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.groupedCard.color)
                    .clipShape(Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Changed files")
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .reviewFloatingGlass(cornerRadius: GoatTokens.Radius.floatingDock)
        .padding(.horizontal, GoatTokens.Layout.screenHorizontalPadding)
        .padding(.bottom, 8)
    }

    private var aiHelpersMenu: some View {
        let detail = viewModel.detail
        let entry = detail?.entry
        let shortLabel = entry?.shortLabel ?? "PR"
        let singular = entry?.changeRequestSingular ?? "pull request"
        let repo = viewModel.target.repository
        let num = viewModel.target.number
        let isOpen = entry?.state == .open || entry?.state == .draft
        let canWatch = (detail?.capabilities.canWatch ?? true) && viewModel.canWrite
        return Menu {
            aiHelperMenuItem(
                title: "Explain this \(shortLabel)",
                systemImage: "book",
                prompt: "Explain \(singular) #\(num) in \(repo).",
                isDisabled: !viewModel.isConnected
            )
            aiHelperMenuItem(
                title: "Address feedback",
                systemImage: "wrench.and.screwdriver",
                prompt: "Address review feedback on \(singular) #\(num) in \(repo).",
                isDisabled: !viewModel.isConnected || !isOpen
            )
            aiHelperMenuItem(
                title: "Resolve conflicts",
                systemImage: "arrow.triangle.branch",
                prompt: "Resolve merge conflicts on \(singular) #\(num) in \(repo).",
                isDisabled: !viewModel.isConnected || !isOpen || entry?.mergeability != .conflicting
            )
            aiHelperMenuItem(
                title: "Watch \(shortLabel)",
                systemImage: "eye",
                prompt: "Watch \(singular) #\(num) in \(repo) for CI and review updates.",
                isDisabled: !viewModel.isConnected || !isOpen || !canWatch
            )
        } label: {
            Image(systemName: "wrench")
                .font(.system(size: 16, weight: .medium))
                .foregroundStyle(palette.icon.color)
                .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                .background(palette.groupedCard.color)
                .clipShape(Circle())
        }
        .accessibilityLabel("Pull request helpers")
    }

    private func aiHelperMenuItem(title: String, systemImage: String, prompt: String, isDisabled: Bool) -> some View {
        Button { launchPullRequestThread(prompt: prompt) } label: {
            Label(title, systemImage: systemImage)
        }
        .disabled(isDisabled || !canDrawDraftThread)
    }

    @ViewBuilder
    private var primaryToolbarButton: some View {
        let threads = drawableLinkedThreads
        let singular = viewModel.detail?.entry.changeRequestSingular ?? "pull request"
        let workPrompt = "Work on \(singular) #\(viewModel.target.number) in \(viewModel.target.repository)."
        if showSubmitReview {
            GoatPrimaryButton("Submit review · \(viewModel.pendingReviewCommentCount)", systemImage: "text.bubble", isFullWidth: true) {
                navigator?.navigate(.pullRequestReview(.init(target: viewModel.target, mode: .review)))
            }
        } else if PullRequestThreadNavigationHelper.shouldChooseThread(threads: threads) {
            let style = GoatChromeStyleResolver.primaryButton(palette: palette, isEnabled: true)
            Menu {
                PullRequestAgentThreadMenuContent(
                    threads: threads,
                    allowArchived: true,
                    canStartNew: canDrawDraftThread,
                    onStartNew: { launchPullRequestThread(prompt: workPrompt) },
                    onSelectThread: { openLinkedThread($0) }
                )
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: "bubble.left.and.text.bubble.right").font(.system(size: 14, weight: .semibold))
                    Text("Continue thread")
                        .font(GoatTokens.Typography.pill)
                        .lineLimit(1)
                        .minimumScaleFactor(GoatChromeMetrics.pillMinimumScaleFactor)
                        .allowsTightening(true)
                }
                .foregroundStyle(style.foreground.color)
                .padding(.horizontal, 16)
                .frame(maxWidth: .infinity, minHeight: GoatChromeMetrics.minimumTouchTarget)
                .background(Capsule(style: .continuous).fill(style.background.color))
                .contentShape(Capsule(style: .continuous))
            }
        } else if let linked = PullRequestThreadNavigationHelper.singleDefaultThread(from: threads) {
            GoatPrimaryButton("Continue thread", systemImage: "bubble.left.and.text.bubble.right", isFullWidth: true) {
                openLinkedThread(linked)
            }
        } else if canDrawDraftThread {
            let shortLabel = viewModel.detail?.entry.shortLabel ?? "PR"
            GoatPrimaryButton("Work on \(shortLabel)", systemImage: "hammer", isFullWidth: true) {
                launchPullRequestThread(prompt: workPrompt)
            }
        }
    }

    private func openLinkedThread(_ thread: PullRequestLinkedThread) {
        PullRequestThreadNavigationHelper.openLinkedThread(thread, target: viewModel.target, navigator: navigator)
    }

    private func launchPullRequestThread(prompt: String) {
        PullRequestThreadNavigationHelper.launchDraftThread(prompt: prompt, target: viewModel.target, navigator: navigator)
    }
}

private struct PullRequestNavigationSubtitleModifier: ViewModifier {
    let subtitle: String
    func body(content: Content) -> some View {
        if #available(iOS 26.0, macOS 26.0, *) { content.navigationSubtitle(subtitle) } else { content }
    }
}
