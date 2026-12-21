import SwiftUI

/// The native GOAT Bot chat (RN GoatBotScreen.tsx): header, chat tabs, proactive briefing, feed, live status,
/// approvals above the composer, and the composer.
public struct GoatBotChatView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.scenePhase) private var scenePhase
    @Bindable var viewModel: GoatBotFullViewModel
    /// Non-scrolling, non-interactive composition for headless renders.
    let staticLayout: Bool
    /// True while a modal sheet (such as Bot Home) covers this chat; pauses reading without ending the visit.
    let isCoveredBySheet: Bool
    @State private var feedWidth: CGFloat = 390
    /// The briefing's, approvals', questions' and proposals' own heights, measured; each caps its scroll so it never takes more than it needs.
    @State private var briefingHeight: CGFloat = 0
    @State private var approvalsHeight: CGFloat = 0
    @State private var questionsHeight: CGFloat = 0
    @State private var proposalsHeight: CGFloat = 0
    @State private var isFindOpen = false
    @State private var findViewModel = ConversationFindViewModel()
    @State private var scrollTracker = GoatBotFeedScrollTracker()
    @State private var isFollowingBottom = true
    @State private var topFadeBucket: UInt8 = 0
    @State private var isViewAppeared = false

    static let bottomAnchorID = "goat-bot-feed-bottom"
    static let scrollViewportSpace = "goat-bot-scroll-viewport"

    public init(viewModel: GoatBotFullViewModel, isCoveredBySheet: Bool = false) {
        self.init(viewModel: viewModel, staticLayout: false, isCoveredBySheet: isCoveredBySheet)
    }

    init(viewModel: GoatBotFullViewModel, staticLayout: Bool, isCoveredBySheet: Bool = false) {
        self.viewModel = viewModel
        self.staticLayout = staticLayout
        self.isCoveredBySheet = isCoveredBySheet
    }

    public var body: some View {
        Group {
            if staticLayout {
                staticColumn
            } else {
                liveColumn
            }
        }
        .background(ThreadRNFeedStyle.threadCanvas(for: palette).color.ignoresSafeArea())
        .task {
            guard !staticLayout else { return }
            await viewModel.start()
        }
        .onAppear {
            guard !staticLayout else { return }
            isViewAppeared = true
            viewModel.setScreenVisibility(focused: scenePhase != .background, reading: scenePhase == .active && !isCoveredBySheet)
            viewModel.resumeStreamingIfNeeded()
        }
        .onDisappear {
            guard !staticLayout else { return }
            isViewAppeared = false
            scrollTracker.lastDividerFrame = nil
            viewModel.setScreenVisibility(focused: false, reading: false)
            scrollTracker.cancelPendingScroll()
            scrollTracker.cancelDisclosureSettle()
            viewModel.cancelAllTasks()
        }
        .onChange(of: scenePhase) { _, nextPhase in
            guard !staticLayout, isViewAppeared else { return }
            if nextPhase == .background {
                viewModel.setScreenVisibility(focused: false, reading: false)
            } else {
                viewModel.setScreenVisibility(focused: true, reading: nextPhase == .active && !isCoveredBySheet)
            }
        }
        .onChange(of: isCoveredBySheet) { _, covered in
            guard !staticLayout, isViewAppeared else { return }
            viewModel.setScreenVisibility(focused: scenePhase != .background, reading: scenePhase == .active && !covered)
        }
        .onChange(of: viewModel.rowsRevision) { _, _ in
            guard isFindOpen else { return }
            syncFindEntries(viewModel.rows)
        }
        .confirmationDialog(
            GoatBotChatCopy.closeTitle,
            // Dismissal runs the cancel-role button; the setter stays empty so Confirm still finds the pending chat.
            isPresented: Binding(get: { viewModel.pendingCloseChatID != nil }, set: { _ in }),
            titleVisibility: .visible
        ) {
            Button(GoatBotChatCopy.closeConfirm, role: .destructive) { Task { await viewModel.confirmCloseChat() } }
            Button(GoatBotChatCopy.cancel, role: .cancel) { viewModel.cancelCloseChat() }
        } message: {
            Text(GoatBotChatCopy.closeMessage)
        }
        .alert(
            GoatBotChatCopy.resetMemoryTitle(viewModel.bot?.name ?? ""),
            isPresented: Binding(get: { viewModel.pendingMemoryReset }, set: { _ in })
        ) {
            Button(GoatBotChatCopy.cancel, role: .cancel) { viewModel.cancelResetBotMemory() }
            Button(GoatBotChatCopy.resetBotMemory, role: .destructive) { Task { await viewModel.confirmResetBotMemory() } }
        } message: {
            Text(GoatBotChatCopy.resetMemoryMessage(viewModel.bot?.name ?? ""))
        }
        .alert(item: Binding(get: { viewModel.alert }, set: { if $0 == nil { viewModel.dismissAlert() } })) { alert in
            Alert(title: Text(alert.title), message: Text(alert.message))
        }
        .alert(
            item: Binding(get: { viewModel.attachmentAlert }, set: { if $0 == nil { viewModel.dismissAttachmentAlert() } })
        ) { alert in
            Alert(title: Text(alert.title), message: Text(alert.message))
        }
        .navigationTitle("")
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        .toolbarBackground(.visible, for: .navigationBar)
        .toolbarBackground(ThreadRNFeedStyle.threadCanvas(for: palette).color, for: .navigationBar)
        #endif
        .toolbar { goatBotToolbar }
        .sheet(isPresented: $viewModel.isModelPickerPresented) {
            GoatBotModelPickerSheetHost(viewModel: viewModel)
                .environment(\.goatPalette, palette)
        }
        .modifier(GoatBotLiveVoicePresentationModifier(
            presentation: liveVoiceBinding,
            client: viewModel.liveVoiceClient,
            onDismiss: { viewModel.dismissLiveVoice() }
        ))
    }

    private var liveVoiceBinding: Binding<GoatBotLiveVoicePresentation?> {
        Binding(
            get: { viewModel.liveVoicePresentation },
            set: { if $0 == nil { viewModel.dismissLiveVoice() } }
        )
    }

    private static var trailingToolbarPlacement: ToolbarItemPlacement {
        #if os(iOS)
        .topBarTrailing
        #else
        .primaryAction
        #endif
    }

    @ToolbarContentBuilder
    private var goatBotToolbar: some ToolbarContent {
        if !staticLayout, viewModel.showsChatChrome {
            ToolbarItem(placement: .principal) {
                GoatBotToolbarTitleCluster(viewModel: viewModel)
            }
            ToolbarItem(placement: Self.trailingToolbarPlacement) {
                Button(action: toggleFind) {
                    Image(systemName: isFindOpen ? "xmark" : "magnifyingglass")
                        .font(.system(size: 16, weight: .medium))
                        .foregroundStyle(palette.icon.color)
                }
                .tint(palette.icon.color)
                .accessibilityLabel(isFindOpen ? "Close find" : "Find in conversation")
            }
        }
    }

    /// The live screen keeps the composer, and the / and @ menu inside it, above the keyboard. RN lifts the whole column
    /// with KeyboardAvoidingView (GoatBotScreen.tsx:282-289, 949-954), pins the briefing above the feed at its own
    /// height (up to three items until Show all, MobileProactiveBriefingCard.tsx:98), shows approvals in the feed, and
    /// lets the feed (`flex: 1`) shrink to nothing. Here only the header, chat tabs and composer keep their height;
    /// the feed gives way first, then the briefing and the approvals (RN's 240 pt cap, ChildThreadApprovals.tsx:117)
    /// share what is left, each never taller than itself. RN needs no such give because its header and chat tabs sit in
    /// the native navigation bar, while here they take about 100 pt of the screen (a Native look deviation).
    private var liveColumn: some View {
        VStack(spacing: 0) {
            chromeTop
            if let briefing = viewModel.briefing {
                ScrollView(.vertical) {
                    GoatBotBriefingCardView(briefing: briefing, viewModel: viewModel)
                        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { briefingHeight = $0 }
                }
                .scrollBounceBehavior(.basedOnSize)
                .frame(maxHeight: briefingHeight > 0 ? briefingHeight : nil)
                .layoutPriority(1)
            }
            feedArea
                .frame(maxHeight: .infinity)
            if viewModel.approvals.isEmpty,
               viewModel.questions.isEmpty,
               viewModel.bot?.isConnected == true,
               (viewModel.liveStatus != nil || !viewModel.activeWork.isEmpty) {
                GoatBotLiveStatusFooter(
                    phase: viewModel.liveStatus,
                    activeWork: viewModel.activeWork,
                    staticLayout: false,
                    onOpenActiveWork: { viewModel.openActiveWork($0) },
                    onOpenAllWork: { viewModel.navigation.openHome() }
                )
                .padding(.horizontal, GoatBotFullMetrics.feedGutter)
                .padding(.top, 2)
                .padding(.bottom, 4)
            }
            if let banner = viewModel.banner {
                bannerView(banner)
            }
            if !viewModel.approvals.isEmpty {
                ScrollView(.vertical) {
                    approvalCards
                        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { approvalsHeight = $0 }
                }
                .scrollBounceBehavior(.basedOnSize)
                .frame(maxHeight: min(GoatBotFullMetrics.approvalsMaxHeight, approvalsHeight > 0 ? approvalsHeight : .infinity))
                .layoutPriority(1)
            }
            if !viewModel.questions.isEmpty {
                ScrollView(.vertical) {
                    GoatBotQuestionCardsStack(viewModel: viewModel, staticLayout: false)
                        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { questionsHeight = $0 }
                }
                .scrollBounceBehavior(.basedOnSize)
                .frame(maxHeight: min(GoatBotFullMetrics.approvalsMaxHeight + 80, questionsHeight > 0 ? questionsHeight : .infinity))
                .layoutPriority(1)
            }
            if !viewModel.standaloneProposals.isEmpty {
                ScrollView(.vertical) {
                    GoatBotProposalCardsStack(viewModel: viewModel)
                        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { proposalsHeight = $0 }
                }
                .scrollBounceBehavior(.basedOnSize)
                .frame(maxHeight: min(GoatBotFullMetrics.approvalsMaxHeight + 80, proposalsHeight > 0 ? proposalsHeight : .infinity))
                .layoutPriority(1)
            }
            if viewModel.showsChatChrome {
                GoatBotComposerBar(viewModel: viewModel, staticLayout: false)
                    .layoutPriority(2)
            }
        }
    }

    /// Headless renders: one stack, nothing scrolls.
    private var staticColumn: some View {
        VStack(spacing: 0) {
            chromeTop
            if let briefing = viewModel.briefing { GoatBotBriefingCardView(briefing: briefing, viewModel: viewModel) }
            feedArea
            if let banner = viewModel.banner { bannerView(banner) }
            if !viewModel.approvals.isEmpty { approvalCards }
            if !viewModel.questions.isEmpty { GoatBotQuestionCardsStack(viewModel: viewModel, staticLayout: true) }
            if !viewModel.standaloneProposals.isEmpty { GoatBotProposalCardsStack(viewModel: viewModel) }
            if viewModel.showsChatChrome { GoatBotComposerBar(viewModel: viewModel, staticLayout: true).layoutPriority(1) }
        }
    }

    @ViewBuilder
    private var chromeTop: some View {
        if staticLayout, viewModel.showsChatChrome {
            GoatBotChatHeader(viewModel: viewModel, isFindOpen: isFindOpen, onToggleFind: toggleFind)
        }
        if viewModel.showsChatChrome, viewModel.showsChatSwitcher {
            GoatBotChatTabs(viewModel: viewModel, staticLayout: staticLayout)
        }
        if viewModel.showsChatChrome, isFindOpen, !staticLayout {
            ConversationFindBarView(
                viewModel: findViewModel,
                placeholder: "Find in conversation",
                onClose: { isFindOpen = false; findViewModel.close() }
            )
            .padding(.horizontal, 12)
            .padding(.vertical, 6)
        }
    }

    private func toggleFind() {
        isFindOpen.toggle()
        if isFindOpen {
            syncFindEntries(viewModel.rows)
            findViewModel.open()
        } else {
            findViewModel.close()
        }
    }

    private func syncFindEntries(_ rows: [GoatBotChatRow]) {
        let entries = rows.compactMap { row -> ConversationFindEntry? in
            guard !row.text.isEmpty else { return nil }
            return ConversationFindEntry(id: row.id, text: row.text)
        }
        findViewModel.updateEntries(entries)
    }

    @ViewBuilder
    private var feedArea: some View {
        switch viewModel.loadPhase {
        case .loaded where viewModel.botUnavailable:
            Text(GoatBotChatCopy.botUnavailable)
                .font(.callout)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
                .padding(.horizontal, 24)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .failed where viewModel.showsRosterRetry:
            // RN GoatBotRouteScreen.tsx:267-286: the syncing line and a Try again pill.
            let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
            VStack(spacing: 12) {
                Text(GoatBotChatCopy.localizedRosterSyncing(locale: effectiveLocale))
                    .font(.callout)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.center)
                Button(GoatBotChatCopy.localizedTryAgain(locale: effectiveLocale)) { viewModel.retry() }
                    .font(.callout.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .buttonStyle(.plain)
                    .padding(.horizontal, 16)
                    .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
                    .background(palette.rowSelected.color, in: Capsule())
            }
            .padding(.horizontal, 24)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .failed(let message) where viewModel.rows.isEmpty:
            Button(message) { viewModel.retry() }
                .font(.callout)
                .foregroundStyle(palette.danger.color)
                .buttonStyle(.plain)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        case .idle where viewModel.rows.isEmpty, .loading where viewModel.rows.isEmpty:
            ProgressView()
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        default:
            if staticLayout {
                feedStack(width: feedWidth)
            } else {
                liveScrollFeed
            }
        }
    }

    private var initialScrollAnchorKey: String {
        let chatKey = viewModel.chatID ?? "main"
        let hasItems = !viewModel.feedItems.isEmpty
        return "\(chatKey)|\(hasItems)"
    }

    private func anchorToBottom(proxy: ScrollViewProxy) {
        var transaction = Transaction()
        transaction.disablesAnimations = true
        withTransaction(transaction) {
            proxy.scrollTo(Self.bottomAnchorID, anchor: .bottom)
        }
    }

    /// Stabilizes `LazyVStack` across an inline disclosure expand/collapse (Build 17 real-iPhone
    /// blank-white viewport culling fix): suspends automatic geometry re-anchors during the collapse
    /// pass, then performs one clean non-animated settle clamp once layout finishes.
    private func handleDisclosureToggle(proxy: ScrollViewProxy) {
        scrollTracker.cancelPendingScroll()
        scrollTracker.cancelDisclosureSettle()
        let gen = scrollTracker.anchor.beginDisclosureToggle()
        scrollTracker.disclosureSettleTask = Task { @MainActor in
            await Task.yield()
            await Task.yield()
            guard !Task.isCancelled else { return }
            let shouldClamp = scrollTracker.anchor.finishDisclosureToggle(
                generation: gen,
                contentFits: scrollTracker.contentFits
            )
            if shouldClamp, !viewModel.feedItems.isEmpty {
                anchorToBottom(proxy: proxy)
            }
        }
    }

    private func loadOlderHistoryPreservingAnchor(proxy: ScrollViewProxy) async {
        // Anchor on the first stable message row ID (NOT `feedItems.first?.id`, which is an
        // ephemeral `.dayStamp` that disappears when prepended messages fall within `stampGap`).
        let anchorID = viewModel.rows.first?.id
        await viewModel.loadOlderHistory()
        if let anchorID, !viewModel.rows.isEmpty {
            proxy.scrollTo(anchorID, anchor: .top)
        }
    }

    private func olderHistoryHeader(proxy: ScrollViewProxy) -> some View {
        GoatBotOlderHistoryHeaderView(
            viewModel: viewModel,
            isFollowingBottom: scrollTracker.anchor.isFollowingBottom,
            onLoadOlder: { Task { await loadOlderHistoryPreservingAnchor(proxy: proxy) } }
        )
    }

    private var liveScrollFeed: some View {
        let chatID = viewModel.chatID ?? "main"
        let contentWidth = max(0, feedWidth - 2 * GoatBotFullMetrics.feedGutter)
        return ScrollViewReader { proxy in
            ScrollView {
                // Place `LazyVStack` DIRECTLY inside `ScrollView` (matching `ThreadFeedScrollView.swift:90`)
                // so iOS never miscomputes lazy viewport bounds on 15-page main-bot histories.
                LazyVStack(alignment: .leading, spacing: 0) {
                    if !viewModel.rows.isEmpty,
                       viewModel.hasOlderHistory || viewModel.isLoadingOlderHistory || viewModel.olderHistoryError != nil {
                        olderHistoryHeader(proxy: proxy)
                    }
                    if viewModel.rows.isEmpty, viewModel.loadPhase == .loaded, let bot = viewModel.bot {
                        GoatBotEmptyChatView(
                            botName: bot.name,
                            isConnected: bot.isConnected,
                            isMember: !bot.isMain,
                            canSend: viewModel.chatCanSend
                        ) { draft in
                            viewModel.applyStarterDraft(draft)
                        }
                    } else {
                        GoatBotChatFeedRows(
                            viewModel: viewModel,
                            width: contentWidth,
                            splitEagerTrailingWindow: false,
                            isFollowingBottom: isFollowingBottom,
                            scrollViewportSpace: Self.scrollViewportSpace,
                            onDividerFrameChange: { frame in
                                scrollTracker.lastDividerFrame = frame
                                viewModel.updateUnreadDividerViewport(
                                    frame: frame,
                                    viewportHeight: scrollTracker.viewportHeight,
                                    isAtBottom: scrollTracker.anchor.isFollowingBottom,
                                    contentFits: scrollTracker.contentFits
                                )
                            },
                            onDisclosureToggle: { handleDisclosureToggle(proxy: proxy) }
                        )
                        if let trailingMark = viewModel.activityPlacement.trailing {
                            let key: String = {
                                if case .steps(let line) = trailingMark { return line.key }
                                return ""
                            }()
                            GoatBotStepsMarkView(
                                mark: trailingMark,
                                isOpen: !key.isEmpty && viewModel.isActivityLineOpen(key),
                                onToggle: { viewModel.toggleActivityLine($0) },
                                onWillToggleDisclosure: { handleDisclosureToggle(proxy: proxy) }
                            )
                            .padding(.top, 8)
                        }
                    }
                    Color.clear
                        .frame(height: 1)
                        .id(Self.bottomAnchorID)
                        .accessibilityHidden(true)
                }
                .padding(.horizontal, GoatBotFullMetrics.feedGutter)
                .padding(.top, 8)
                .padding(.bottom, 12)
            }
            .id(chatID)
            .coordinateSpace(name: Self.scrollViewportSpace)
            // Keep initialOffset only for first bottom landing; omit sizeChanges/alignment anchors on
            // LazyVStack so iOS 18/26 never culls visible rows to blank white when a disclosure collapses.
            .defaultScrollAnchor(.bottom, for: .initialOffset)
            .scrollDismissesKeyboard(.interactively)
            .modifier(ThreadFeedTopEdgeEffectModifier())
            .overlay(alignment: .top) {
                ZStack(alignment: .top) {
                    ThreadFeedTopEdgeFadeOverlay(
                        canvas: ThreadRNFeedStyle.threadCanvas(for: palette).color,
                        topScrolledOffset: ThreadFeedCoarseScrollState.fadeOffset(forBucket: topFadeBucket)
                    )
                    if let unreadPill = viewModel.topUnreadPillCount {
                        GoatBotUnreadPillView(
                            count: unreadPill,
                            onJump: {
                                scrollTracker.cancelPendingScroll()
                                scrollTracker.anchor.releaseBottomFollowForJump()
                                if isFollowingBottom { isFollowingBottom = false }
                                viewModel.handleFeedScrollPosition(atEnd: false)
                                viewModel.jumpToUnreadDivider()
                                withAnimation(.easeOut(duration: 0.22)) {
                                    proxy.scrollTo(GoatBotFeedRules.unreadDividerID, anchor: .top)
                                }
                            },
                            onDismiss: { viewModel.dismissUnreadPill() }
                        )
                    }
                }
            }
            .overlay(alignment: .bottom) {
                if viewModel.newBelowCount > 0 {
                    GoatBotNewBelowPillView(count: viewModel.newBelowCount) {
                        viewModel.jumpToNewest()
                        scrollTracker.anchor.isFollowingBottom = true
                        isFollowingBottom = true
                        withAnimation(.easeOut(duration: 0.22)) {
                            proxy.scrollTo(Self.bottomAnchorID, anchor: .bottom)
                        }
                    }
                }
            }
            .refreshable {
                if viewModel.hasOlderHistory {
                    await loadOlderHistoryPreservingAnchor(proxy: proxy)
                } else {
                    await viewModel.refreshCurrentChat()
                }
            }
            .onGeometryChange(for: CGFloat.self) { $0.size.width } action: { newWidth in
                let changed = abs(feedWidth - newWidth) > 0.5
                feedWidth = newWidth
                if changed, scrollTracker.anchor.isFollowingBottom, !scrollTracker.anchor.userScrolling, !viewModel.feedItems.isEmpty {
                    anchorToBottom(proxy: proxy)
                }
            }
            .onScrollPhaseChange { _, phase in
                scrollTracker.anchor.handleScrollPhase(
                    interacting: phase == .interacting,
                    decelerating: phase == .decelerating
                )
                if phase == .interacting {
                    scrollTracker.cancelPendingScroll()
                }
            }
            .onScrollGeometryChange(for: GoatBotFeedScrollGeometry.self) { geometry in
                GoatBotFeedScrollGeometry.measure(
                    offsetY: geometry.contentOffset.y,
                    containerHeight: geometry.containerSize.height,
                    contentHeight: geometry.contentSize.height,
                    insetTop: geometry.contentInsets.top,
                    insetBottom: geometry.contentInsets.bottom
                )
            } action: { old, new in
                if new.topFadeBucket != topFadeBucket {
                    topFadeBucket = new.topFadeBucket
                }
                let nextViewport = CGFloat(new.roundedViewportHeight)
                let viewportChanged = abs(scrollTracker.viewportHeight - nextViewport) > 0.5 || scrollTracker.contentFits != new.contentFits
                if viewportChanged {
                    scrollTracker.viewportHeight = nextViewport
                    scrollTracker.contentFits = new.contentFits
                }
                let shouldAnchor = scrollTracker.anchor.handleGeometryChange(old: old, new: new)
                let followingChanged = isFollowingBottom != scrollTracker.anchor.isFollowingBottom
                if followingChanged {
                    isFollowingBottom = scrollTracker.anchor.isFollowingBottom
                    viewModel.handleFeedScrollPosition(atEnd: isFollowingBottom)
                }
                if (viewportChanged || followingChanged), viewModel.unreadDividerRowID != nil {
                    viewModel.updateUnreadDividerViewport(
                        frame: scrollTracker.lastDividerFrame,
                        viewportHeight: scrollTracker.viewportHeight,
                        isAtBottom: scrollTracker.anchor.isFollowingBottom,
                        contentFits: scrollTracker.contentFits
                    )
                }
                if shouldAnchor, !viewModel.feedItems.isEmpty {
                    scrollTracker.cancelPendingScroll()
                    scrollTracker.lastScrollWorkItem = Task { @MainActor in
                        await Task.yield()
                        guard !Task.isCancelled,
                              scrollTracker.anchor.isFollowingBottom,
                              !scrollTracker.anchor.userScrolling,
                              !viewModel.feedItems.isEmpty else { return }
                        anchorToBottom(proxy: proxy)
                    }
                }
            }
            .onChange(of: initialScrollAnchorKey, initial: true) { _, key in
                guard !viewModel.feedItems.isEmpty else { return }
                guard scrollTracker.anchor.beginLanding(key: key) else { return }
                if !isFollowingBottom { isFollowingBottom = true }
                anchorToBottom(proxy: proxy)
            }
            .task(id: initialScrollAnchorKey) {
                guard !viewModel.feedItems.isEmpty else { return }
                anchorToBottom(proxy: proxy)
                await Task.yield()
                if !Task.isCancelled && scrollTracker.anchor.isFollowingBottom && !scrollTracker.anchor.userScrolling && !viewModel.feedItems.isEmpty {
                    anchorToBottom(proxy: proxy)
                }
            }
            .onChange(of: viewModel.rows.last?.id) { _, lastID in
                guard lastID != nil, scrollTracker.anchor.isFollowingBottom, !scrollTracker.anchor.userScrolling else { return }
                anchorToBottom(proxy: proxy)
            }
            .onChange(of: viewModel.unreadDividerRowID) { _, dividerID in
                if dividerID == nil { scrollTracker.lastDividerFrame = nil }
                viewModel.updateUnreadDividerViewport(
                    frame: scrollTracker.lastDividerFrame,
                    viewportHeight: scrollTracker.viewportHeight,
                    isAtBottom: scrollTracker.anchor.isFollowingBottom,
                    contentFits: scrollTracker.contentFits
                )
            }
            .onChange(of: viewModel.chatID) { _, _ in
                scrollTracker.lastDividerFrame = nil
                scrollTracker.cancelPendingScroll()
                scrollTracker.cancelDisclosureSettle()
                scrollTracker.anchor.resetForChatSwitch()
                if !isFollowingBottom { isFollowingBottom = true }
                if topFadeBucket != 0 { topFadeBucket = 0 }
            }
        }
    }

    private func feedStack(width: CGFloat) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if viewModel.rows.isEmpty, viewModel.loadPhase == .loaded, let bot = viewModel.bot {
                GoatBotEmptyChatView(
                    botName: bot.name,
                    isConnected: bot.isConnected,
                    isMember: !bot.isMain,
                    canSend: viewModel.chatCanSend
                ) { draft in
                    viewModel.applyStarterDraft(draft)
                }
            } else {
                GoatBotChatFeedContent(
                    viewModel: viewModel,
                    width: width - 2 * GoatBotFullMetrics.feedGutter,
                    isLazy: false
                )
            }
            if viewModel.liveStatus != nil || !viewModel.activeWork.isEmpty {
                GoatBotLiveStatusFooter(
                    phase: viewModel.liveStatus,
                    activeWork: viewModel.activeWork,
                    staticLayout: true
                )
                .padding(.horizontal, GoatBotFullMetrics.feedGutter)
            }
        }
        .padding(.bottom, 12)
    }

    private var approvalCards: some View {
        GoatBotApprovalCardsStack(viewModel: viewModel)
    }

    private func bannerView(_ message: String) -> some View {
        GoatBotBannerView(message: message, onRetry: { viewModel.retry() }, onDismiss: { viewModel.dismissBanner() })
    }
}

