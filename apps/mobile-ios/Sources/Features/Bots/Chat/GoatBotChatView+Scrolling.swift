import SwiftUI

/// Scroll-anchoring, disclosure-settle, and static feed stack helpers extracted from `GoatBotChatView.swift`
/// so `GoatBotChatView.swift` remains strictly under the 600-line design-gate cap (`Wave12AGoatBotFullRulesTests`).
extension GoatBotChatView {
    var initialScrollAnchorKey: String {
        let chatKey = viewModel.chatID ?? "main"
        let hasItems = !viewModel.feedItems.isEmpty
        return "\(chatKey)|\(hasItems)"
    }

    /// The chat goes to its newest message and follows it again, whatever moved it until now.
    func goToEnd() {
        scrollTracker.cancelDisclosureSettle()
        scrollTracker.anchor.userScrolling = false
        scrollTracker.anchor.followEnd()
        syncFollowing()
        scrollTracker.placeKeeper.showEnd()
    }

    /// Tells the pills whether the chat follows its end.
    func syncFollowing() {
        guard isFollowingBottom != scrollTracker.anchor.isFollowingBottom else { return }
        isFollowingBottom = scrollTracker.anchor.isFollowingBottom
        viewModel.handleFeedScrollPosition(atEnd: isFollowingBottom)
    }

    /// A message the person just sent brings the chat to its end from anywhere (RN GoatBotScreen.tsx:530). Any other new
    /// row only keeps a chat there that was there, which the keeper does.
    func followNewestRow() {
        guard let last = viewModel.rows.last, Self.isJustSent(last), !scrollTracker.staysAtEnd else { return }
        goToEnd()
    }

    /// A long reply folds once it is written. Not under somebody who is in the middle of it.
    func keepOpen(_ written: String?) {
        guard let written, !scrollTracker.anchor.isFollowingBottom, scrollTracker.placeKeeper.topRow == written else { return }
        // The row can already have the ID it was saved under.
        let id = viewModel.savedReplyIDs[written] ?? written
        guard let row = viewModel.rows.last(where: { $0.id == id }), GoatBotBubbleCollapseRules.shouldCollapse(text: row.text, isStreaming: false)
        else { return }
        viewModel.isDetailOpen(id).wrappedValue = true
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

    /// Scrolls the bot transcript to the matched row when Find reveals a hit (`S2-P1-5`).
    /// Uses a brief programmatic-jump settle gate so early geometry callbacks near the bottom
    /// cannot flip `isFollowingBottom` back to `true` mid-jump (`P2-3`).
    func revealFindTarget() {
        guard let targetID = findRevealRowID else { return }
        viewModel.openFoldedRow(rowID: targetID)
        jump(to: viewModel.listItemID(for: targetID), at: .center)
    }

    func jumpToUnread() {
        viewModel.jumpToUnreadDivider()
        jump(to: GoatBotFeedRules.unreadDividerID, at: .top)
    }

    private func jump(to rowID: String, at edge: GoatBotFeedOffsetKeeper.Edge) {
        scrollTracker.cancelDisclosureSettle()
        let jumpGen = scrollTracker.anchor.beginProgrammaticJump()
        if isFollowingBottom { isFollowingBottom = false }
        viewModel.handleFeedScrollPosition(atEnd: false)
        scrollTracker.placeKeeper.show(rowID, at: edge)
        scrollTracker.disclosureSettleTask = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(260))
            guard !Task.isCancelled else { return }
            scrollTracker.anchor.finishProgrammaticJump(generation: jumpGen)
        }
    }

    /// Something in the chat opens or folds. The keeper sees the new heights in the same layout pass: the row at the top stays, or the end
    /// does when the chat follows it. `opensReply` is Show more on a long reply: the chat stays at the line the reader tapped.
    func handleDisclosureToggle(opensReply: Bool = false) {
        scrollTracker.cancelDisclosureSettle()
        let gen = scrollTracker.anchor.beginDisclosureToggle(keepsPlace: opensReply)
        syncFollowing()
        scrollTracker.disclosureSettleTask = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(50))
            guard !Task.isCancelled else { return }
            if scrollTracker.anchor.finishDisclosureToggle(generation: gen, contentFits: scrollTracker.contentFits) {
                scrollTracker.placeKeeper.settle()
            }
        }
    }

    /// The rows tell this screen what happens in them, while it is shown.
    func connectRows() {
        scrollTracker.rowActions.connect(
            onDividerFrameChange: { frame in
                scrollTracker.lastDividerFrame = frame
                viewModel.updateUnreadDividerViewport(
                    frame: frame,
                    viewportHeight: scrollTracker.viewportHeight,
                    isAtBottom: scrollTracker.anchor.isFollowingBottom,
                    contentFits: scrollTracker.contentFits
                )
            },
            onDisclosureToggle: { handleDisclosureToggle() },
            onReplyToggle: { handleDisclosureToggle(opensReply: $0) }
        )
    }

    func feedStack(width: CGFloat) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if viewModel.rows.isEmpty, viewModel.loadPhase == .loaded, let bot = viewModel.bot {
                GoatBotEmptyChatView(viewModel: viewModel, bot: bot)
            } else {
                GoatBotChatFeedContent(
                    viewModel: viewModel,
                    width: width - 2 * GoatBotFullMetrics.feedGutter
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
    /// The reader touches the chat, or came to rest.
    var onReaderMove: @MainActor (_ isDrag: Bool) -> Void = { _ in }

    func body(content: Content) -> some View {
        content
            .onAppear {
                tracker.placeKeeper.settle()
            }
            .onDisappear { tracker.leftScreen() }
            .modifier(ChatKeyboardDismissModifier(scope: .anyInput) {
                ChatComposerActivity(focusRequest: UInt64(viewModel.composerFocusRequestRevision), draft: viewModel.composerText)
            })
            .onScrollGeometryChange(for: Bool.self) { @Sendable geometry in
                ChatFeedEnd.isPastEnd(
                    offsetY: geometry.contentOffset.y, contentHeight: geometry.contentSize.height,
                    containerHeight: geometry.containerSize.height,
                    insetTop: geometry.contentInsets.top, insetBottom: geometry.contentInsets.bottom
                )
            } action: { _, pastEnd in
                tracker.pastEnd = pastEnd
                tracker.placeKeeper.settle()
            }
            // One handler, in this order: the place is taken once the finger no longer counts.
            .onScrollPhaseChange { old, phase in
                let wasReader = tracker.anchor.userScrolling || tracker.anchor.isAnimatedScroll
                tracker.anchor.handleScrollPhase(interacting: phase == .interacting, decelerating: phase == .decelerating)
                if phase == .interacting {
                    onReaderMove(true)
                }
                if phase == .animating {
                    tracker.anchor.animatedScrollBegan()
                } else if old == .animating {
                    tracker.anchor.animatedScrollEnded(atEnd: tracker.tailPlacement.isAtEnd)
                }
                tracker.noteReader(isReader: wasReader || tracker.anchor.userScrolling || tracker.anchor.isAnimatedScroll)
                // A bounce past the end returns by itself; only a chat at rest in empty space needs help.
                guard phase == .idle else { return }
                onReaderMove(false)
                tracker.placeKeeper.settle()
            }
    }
}
