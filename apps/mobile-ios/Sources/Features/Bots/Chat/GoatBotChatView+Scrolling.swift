import SwiftUI

/// Scroll-anchoring, disclosure-settle, and static feed stack helpers extracted from `GoatBotChatView.swift`
/// so `GoatBotChatView.swift` remains strictly under the 600-line design-gate cap (`Wave12AGoatBotFullRulesTests`).
extension GoatBotChatView {
    var initialScrollAnchorKey: String {
        let chatKey = viewModel.chatID ?? "main"
        let hasItems = !viewModel.feedItems.isEmpty
        return "\(chatKey)|\(hasItems)"
    }

    func anchorToBottom(proxy: ScrollViewProxy) {
        // Asked for by the first report of a reader's animated scroll, before the chat knew whose scroll it was.
        guard !scrollTracker.anchor.isAnimatedScroll else { return }
        scrollToEnd(proxy: proxy)
        // Rows measured by that scroll change the content height again: repeat until the last row is really on screen.
        let chatID = viewModel.chatID ?? "main"
        guard scrollTracker.stabilizingChatID != chatID else { return }
        scrollTracker.stabilizeTask?.cancel()
        scrollTracker.stabilizingChatID = chatID
        scrollTracker.stabilizeTask = Task { @MainActor in
            await ChatFeedTailStabilizer.follow(
                tail: { scrollTracker.tailPlacement },
                mayMove: { scrollTracker.mayMoveToEnd && !viewModel.feedItems.isEmpty },
                move: { fromEnd in scrollToEnd(proxy: proxy, via: fromEnd.flatMap { viewModel.rows.suffix($0).first?.id }) }
            )
            // Cancelled means another chat's follow has taken over.
            if !Task.isCancelled { scrollTracker.stabilizingChatID = nil }
        }
    }

    /// A message the person just sent brings the chat to its end from anywhere (RN GoatBotScreen.tsx:530). Any other new
    /// row only keeps a chat there that was there.
    func followNewestRow(proxy: ScrollViewProxy) {
        guard let last = viewModel.rows.last else { return }
        if Self.isJustSent(last), !isFollowingBottom {
            scrollTracker.cancelDisclosureSettle()
            scrollTracker.anchor.followEnd()
            isFollowingBottom = true
            viewModel.handleFeedScrollPosition(atEnd: true)
        }
        guard scrollTracker.anchor.isFollowingBottom, !scrollTracker.anchor.userScrolling else { return }
        anchorToBottom(proxy: proxy)
    }

    /// A row that returned because its send failed is not a new message.
    static func isJustSent(_ row: GoatBotChatRow) -> Bool {
        row.kind == .user && row.id.hasPrefix("local-") && (row.delivery == .sending || row.delivery == .waitingForConnection)
    }

    /// The row that holds what Find asked for, folded as the list on screen is.
    private var findRevealRowID: String? {
        GoatBotFindRevealCoordinator.resolveRowID(
            requestedID: findRevealTargetID, rows: viewModel.rows, calendar: viewModel.clock.calendar,
            unreadFirstRowID: viewModel.unreadDividerRowID
        )
    }

    /// Empty space fills the viewport (`ChatFeedEnd`), or a jump to the newest row stopped early: bring that row back.
    func recoverIfStranded(proxy: ScrollViewProxy) {
        guard scrollTracker.isStranded || scrollTracker.isShortOfEnd, !viewModel.feedItems.isEmpty else { return }
        if !scrollTracker.anchor.isFollowingBottom, let match = findRevealRowID {
            scrollTracker.placeKeeper.forget()
            proxy.scrollTo(viewModel.listItemID(for: match), anchor: .center)
            return
        }
        anchorToBottom(proxy: proxy)
    }

    private func scrollToEnd(proxy: ScrollViewProxy, via rowID: String? = nil) {
        scrollTracker.placeKeeper.forget()
        var transaction = Transaction()
        transaction.disablesAnimations = true
        withTransaction(transaction) {
            if let rowID {
                proxy.scrollTo(rowID, anchor: .top)
            } else {
                proxy.scrollTo(Self.bottomAnchorID, anchor: .bottom)
            }
        }
    }

    /// Scrolls the bot transcript to the matched row when Find reveals a hit (`S2-P1-5`).
    /// Uses a brief programmatic-jump settle gate so early geometry callbacks near the bottom
    /// cannot flip `isFollowingBottom` back to `true` mid-jump (`P2-3`).
    func revealFindTarget(proxy: ScrollViewProxy) {
        guard let targetID = findRevealRowID else { return }
        viewModel.openFoldedRow(rowID: targetID)
        jump(to: viewModel.listItemID(for: targetID), anchor: .center, proxy: proxy)
    }

    func jumpToUnread(proxy: ScrollViewProxy) {
        viewModel.jumpToUnreadDivider()
        jump(to: GoatBotFeedRules.unreadDividerID, anchor: .top, proxy: proxy)
    }

    private func jump(to rowID: String, anchor: UnitPoint, proxy: ScrollViewProxy) {
        scrollTracker.cancelPendingScroll()
        scrollTracker.cancelDisclosureSettle()
        scrollTracker.placeKeeper.forget()
        let jumpGen = scrollTracker.anchor.beginProgrammaticJump()
        if isFollowingBottom { isFollowingBottom = false }
        viewModel.handleFeedScrollPosition(atEnd: false)
        withAnimation(.easeOut(duration: 0.22)) {
            proxy.scrollTo(rowID, anchor: anchor)
        }
        scrollTracker.disclosureSettleTask = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(260))
            guard !Task.isCancelled else { return }
            scrollTracker.anchor.finishProgrammaticJump(generation: jumpGen)
            scrollTracker.placeKeeper.remember()
        }
    }

    /// Stabilizes `LazyVStack` across an inline disclosure expand/collapse (Build 17 real-iPhone
    /// blank-white viewport culling fix): suspends automatic geometry re-anchors across at least one
    /// committed CoreAnimation frame (~50ms, cancellable on subsequent toggle/chat switch) so
    /// `onScrollGeometryChange` finishes processing the collapsed layout before clamping (`P1-4`).
    /// `opensReply` is Show more on a long reply: the chat stays at the line the reader tapped.
    func handleDisclosureToggle(proxy: ScrollViewProxy, opensReply: Bool = false) {
        scrollTracker.cancelPendingScroll()
        scrollTracker.cancelDisclosureSettle()
        let gen = scrollTracker.anchor.beginDisclosureToggle(keepsPlace: opensReply)
        if opensReply, isFollowingBottom {
            isFollowingBottom = false
            viewModel.handleFeedScrollPosition(atEnd: false)
        }
        scrollTracker.disclosureSettleTask = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(50))
            guard !Task.isCancelled else { return }
            let shouldClamp = scrollTracker.anchor.finishDisclosureToggle(
                generation: gen,
                contentFits: scrollTracker.contentFits
            )
            if shouldClamp || scrollTracker.isStranded, !viewModel.feedItems.isEmpty {
                anchorToBottom(proxy: proxy)
            }
        }
    }

    func loadOlderHistoryPreservingAnchor(proxy: ScrollViewProxy) async {
        let anchorID = viewModel.rows.first?.id
        await viewModel.loadOlderHistory()
        if let anchorID, !viewModel.rows.isEmpty {
            scrollTracker.placeKeeper.forget()
            proxy.scrollTo(anchorID, anchor: .top)
        }
    }

    func olderHistoryHeader(proxy: ScrollViewProxy) -> some View {
        GoatBotOlderHistoryHeaderView(
            viewModel: viewModel,
            isFollowingBottom: { scrollTracker.anchor.isFollowingBottom },
            onLoadOlder: { Task { await loadOlderHistoryPreservingAnchor(proxy: proxy) } }
        )
    }

    /// Rows of the live chat, in the lazy stack or below it.
    func feedRows(_ items: ArraySlice<GoatBotChatListItem>, width: CGFloat, proxy: ScrollViewProxy) -> some View {
        GoatBotChatFeedRows(
            viewModel: viewModel,
            items: items,
            places: scrollTracker.places,
            width: width,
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
            onDisclosureToggle: { handleDisclosureToggle(proxy: proxy) },
            onReplyToggle: { handleDisclosureToggle(proxy: proxy, opensReply: $0) }
        )
    }

    func feedStack(width: CGFloat) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if viewModel.rows.isEmpty, viewModel.loadPhase == .loaded, let bot = viewModel.bot {
                GoatBotEmptyChatView(viewModel: viewModel, bot: bot)
            } else {
                GoatBotChatFeedContent(
                    viewModel: viewModel,
                    width: width - 2 * GoatBotFullMetrics.feedGutter,
                    isLazy: false
                )
            }
            if viewModel.showsLiveStatusFooter {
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
}

/// Keyboard and end-of-feed care for the live bot chat, applied once to its scroll view.
struct GoatBotFeedInteractionModifier: ViewModifier {
    let viewModel: GoatBotFullViewModel
    let tracker: GoatBotFeedScrollTracker
    /// Brings the chat back to its last row when it shows only empty space.
    let recoverIfStranded: @MainActor () -> Void

    func body(content: Content) -> some View {
        content
            .onAppear {
                tracker.isOnScreen = true
                recoverIfStranded()
            }
            .onDisappear { tracker.isOnScreen = false }
            .modifier(ChatKeyboardDismissModifier(scope: .anyInput) {
                ChatComposerActivity(focusRequest: UInt64(viewModel.composerFocusRequestRevision), draft: viewModel.composerText)
            })
            .onScrollGeometryChange(for: Bool.self) { geometry in
                ChatFeedEnd.isPastEnd(
                    offsetY: geometry.contentOffset.y, contentHeight: geometry.contentSize.height,
                    containerHeight: geometry.containerSize.height,
                    insetTop: geometry.contentInsets.top, insetBottom: geometry.contentInsets.bottom
                )
            } action: { _, pastEnd in
                tracker.pastEnd = pastEnd
                // After this layout pass: scrolling inside it can blank the lazy rows.
                Task { @MainActor in recoverIfStranded() }
            }
            // One handler, in this order: the place is taken once the finger no longer counts.
            .onScrollPhaseChange { old, phase in
                tracker.anchor.handleScrollPhase(interacting: phase == .interacting, decelerating: phase == .decelerating)
                if phase == .interacting { tracker.cancelPendingScroll() }
                if phase == .animating {
                    tracker.anchor.animatedScrollBegan()
                } else if old == .animating {
                    tracker.anchor.animatedScrollEnded(atEnd: tracker.tailPlacement.isAtEnd)
                }
                // A bounce past the end returns by itself; only a chat at rest in empty space needs help.
                guard phase == .idle else { return }
                tracker.placeKeeper.remember()
                Task { @MainActor in recoverIfStranded() }
            }
    }
}
