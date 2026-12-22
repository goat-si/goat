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
        scrollToEnd(proxy: proxy)
        guard scrollTracker.stabilizeTask == nil else { return }
        // Rows measured by that scroll change the content height again: repeat until the last row is really on screen.
        scrollTracker.stabilizeTask = Task { @MainActor in
            defer { scrollTracker.stabilizeTask = nil }
            var stabilizer = ChatFeedTailStabilizer()
            while true {
                try? await Task.sleep(for: .milliseconds(ChatFeedTailStabilizer.sampleIntervalMs))
                guard scrollTracker.mayMoveToEnd, !viewModel.feedItems.isEmpty else { return }
                switch stabilizer.step(scrollTracker.tailPlacement) {
                case .wait: continue
                case .scrollToRow(let fromEnd): scrollToEnd(proxy: proxy, via: viewModel.rows.suffix(fromEnd).first?.id)
                case .scrollToEnd: scrollToEnd(proxy: proxy)
                case .finished: return
                }
            }
        }
    }

    /// Empty space fills the viewport (`ChatFeedEnd`): bring the newest row back.
    func recoverIfStranded(proxy: ScrollViewProxy) {
        guard scrollTracker.isStranded, !viewModel.feedItems.isEmpty else { return }
        anchorToBottom(proxy: proxy)
    }

    private func scrollToEnd(proxy: ScrollViewProxy, via rowID: String? = nil) {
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
        guard let targetID = GoatBotFindRevealCoordinator.resolveRowID(
            requestedID: findRevealTargetID,
            rows: viewModel.rows
        ) else { return }
        scrollTracker.cancelPendingScroll()
        scrollTracker.cancelDisclosureSettle()
        let jumpGen = scrollTracker.anchor.beginProgrammaticJump()
        if isFollowingBottom { isFollowingBottom = false }
        viewModel.handleFeedScrollPosition(atEnd: false)
        withAnimation(.easeOut(duration: 0.22)) {
            proxy.scrollTo(targetID, anchor: .center)
        }
        scrollTracker.disclosureSettleTask = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(260))
            guard !Task.isCancelled else { return }
            scrollTracker.anchor.finishProgrammaticJump(generation: jumpGen)
        }
    }

    /// Stabilizes `LazyVStack` across an inline disclosure expand/collapse (Build 17 real-iPhone
    /// blank-white viewport culling fix): suspends automatic geometry re-anchors across at least one
    /// committed CoreAnimation frame (~50ms, cancellable on subsequent toggle/chat switch) so
    /// `onScrollGeometryChange` finishes processing the collapsed layout before clamping (`P1-4`).
    func handleDisclosureToggle(proxy: ScrollViewProxy) {
        scrollTracker.cancelPendingScroll()
        scrollTracker.cancelDisclosureSettle()
        let gen = scrollTracker.anchor.beginDisclosureToggle()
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
            proxy.scrollTo(anchorID, anchor: .top)
        }
    }

    func olderHistoryHeader(proxy: ScrollViewProxy) -> some View {
        GoatBotOlderHistoryHeaderView(
            viewModel: viewModel,
            isFollowingBottom: scrollTracker.anchor.isFollowingBottom,
            onLoadOlder: { Task { await loadOlderHistoryPreservingAnchor(proxy: proxy) } }
        )
    }

    func feedStack(width: CGFloat) -> some View {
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
                recoverIfStranded()
            }
            .onScrollPhaseChange { _, phase in
                // A bounce past the end returns by itself; only a chat at rest in empty space needs help.
                guard phase == .idle else { return }
                Task { @MainActor in recoverIfStranded() }
            }
    }
}
