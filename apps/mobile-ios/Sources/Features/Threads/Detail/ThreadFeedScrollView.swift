import SwiftUI

/// Everything between the thread header and the composer: the RN feed rows (messages, turn folds, work-log
/// headers and rows, subagents, the thinking row) in one bottom-anchored scroll view.
///
/// Navigation the feed starts goes through the caller's closures when given, otherwise through the app's
/// `GoatNavigator` when it can open the destination (RN routes `Thread`, `ThreadReview`, `ArtifactViewer`). A control whose
/// destination cannot open is drawn without its tap, never as a button that does nothing.
public struct ThreadFeedScrollView: View {
    static let bottomAnchorID = "thread-feed-bottom-anchor"
    @Environment(\.goatPalette) private var palette
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    @Environment(\.threadFeedStaticRendering) private var staticRendering
    @Bindable public var viewModel: ThreadDetailViewModel
    public let detail: ThreadDetailSnapshot
    @Binding public var scrolledRowID: String?
    public let onOpenThread: (@MainActor @Sendable (String) -> Void)?
    public let onOpenTurnDiff: ((ThreadFeedCheckpoint) -> Void)?
    public let onOpenArtifact: ((GoatTurnArtifactItem) -> Void)?
    @State private var disclosureSettling = false
    /// Ambiguous cross-machine `goat-thread://v1/<id>` alert (RN `THREAD_LINK_AMBIGUOUS`, fail-closed).
    @State private var ambiguousThreadLinkAlert = false
    /// Coarse top-edge fade step (0 = at top, 1 = partial 0..<14pt, 2 = full >= 14pt).
    /// Constant past 14pt so steady 120Hz scrolling triggers zero SwiftUI view body re-evaluations.
    @State private var topFadeBucket: UInt8 = 0
    /// Non-observable mutable scroll/pagination/end-follow bookkeeping so 120Hz scroll events never invalidate SwiftUI body.
    @State private var scrollTracker = ThreadFeedScrollTracker()

    public init(
        viewModel: ThreadDetailViewModel,
        detail: ThreadDetailSnapshot,
        scrolledRowID: Binding<String?>,
        onOpenThread: (@MainActor @Sendable (String) -> Void)? = nil,
        onOpenTurnDiff: ((ThreadFeedCheckpoint) -> Void)? = nil,
        onOpenArtifact: ((GoatTurnArtifactItem) -> Void)? = nil
    ) {
        self.viewModel = viewModel
        self.detail = detail
        self._scrolledRowID = scrolledRowID
        self.onOpenThread = onOpenThread
        self.onOpenTurnDiff = onOpenTurnDiff
        self.onOpenArtifact = onOpenArtifact
    }

    private var feedState: ThreadFeedState { viewModel.feedState }

    /// The thread's environment: the screen's machine, else the one the loaded thread reports (empty when neither is known).
    private var environmentID: String { viewModel.machineID ?? detail.summary.machineID }

    /// A tapped thread link or child agent opens that thread on its owning machine across the fleet
    /// (RN `useOpenLinkedThread` + `resolveMobileThreadLink`, U3-19). Fails closed on ambiguity.
    private var openThread: (@MainActor @Sendable (String) -> Void)? {
        ThreadFeedNavigation.openThread(
            caller: onOpenThread,
            navigator: navigator,
            environmentID: environmentID,
            currentThreadID: viewModel.threadID,
            resolveLinkedThread: viewModel.resolveLinkedThread,
            onAmbiguous: { ambiguousThreadLinkAlert = true }
        )
    }

    private var openTurnDiff: ((ThreadFeedCheckpoint) -> Void)? {
        ThreadFeedNavigation.openTurnDiff(
            caller: onOpenTurnDiff, navigator: navigator,
            thread: GoatThreadRef(environmentId: environmentID, threadId: viewModel.threadID)
        )
    }

    /// A chip pushes the artifact viewer (RN `TurnArtifactChip.tsx:22`, U3-30); without a viewer no chip shows.
    private var openArtifact: ((GoatTurnArtifactItem) -> Void)? {
        ThreadFeedNavigation.openArtifact(
            caller: onOpenArtifact, navigator: navigator, environmentID: environmentID, machineLabel: detail.summary.machineName
        )
    }

    public var body: some View {
        let openThread = openThread
        let openTurnDiff = openTurnDiff
        let openArtifact = openArtifact
        // Rows take a plain closure; nil keeps child rows from drawing a tap that opens nothing.
        let rowOpenThread: ((String) -> Void)? = openThread == nil ? nil : { threadID in openThread?(threadID) }
        let resolved = feedState.resolved(for: detail, steerOrder: viewModel.turnControl.steerOrder)
        let rows = feedState.rows(for: resolved)
        let lastRowID = rows.last?.id
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 0) {
                    if viewModel.hasMoreHistory || viewModel.isLoadingOlderHistory || viewModel.olderHistoryError != nil {
                        ThreadFeedOlderHistoryHeader(
                            isLoading: viewModel.isLoadingOlderHistory,
                            errorMessage: viewModel.olderHistoryError,
                            onLoadEarlier: {
                                loadOlderHistoryPreservingAnchor(proxy: proxy, anchorRowID: rows.first?.id)
                            }
                        )
                        .id("thread-older-history-header")
                    }
                    ForEach(rows) { row in
                        ThreadFeedRowView(
                            row: row,
                            viewModel: viewModel,
                            disclose: { change in disclose(proxy: proxy, change) },
                            onOpenThread: rowOpenThread,
                            onOpenTurnDiff: openTurnDiff,
                            onOpenArtifact: openArtifact,
                            onLoadDeferredWork: { runID in
                                loadDeferredWorkPreservingAnchor(runID: runID, proxy: proxy, anchorRowID: row.id)
                            }
                        )
                        .id(row.id)
                    }
                    Color.clear
                        .frame(height: 1)
                        .accessibilityHidden(true)
                        .modifier(ChatFeedTailProbe(tail: scrollTracker.tail) { recoverIfStranded(proxy: proxy) })
                        .id(Self.bottomAnchorID)
                }
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
            // Keep the feed permanently visible at opacity 1 (never hide behind `.opacity(isLandingSettling ? 0 : 1)`):
            // `.defaultScrollAnchor(.bottom, for: .initialOffset)` anchors initial load at the newest row without
            // risking a solid white screen during streaming or LazyVStack cell layout.
            .defaultScrollAnchor(.bottom, for: .initialOffset)
            // Do NOT attach `.defaultScrollAnchor(..., for: .sizeChanges)` or `.defaultScrollAnchor(..., for: .alignment)`
            // onto a LazyVStack ScrollView: on iOS 18/26/27, size-change and alignment anchor shifts fight LazyVStack's
            // visible-rect cache during open, scrolling, streaming, and live-html resizes, culling visible rows white.
            // Bottom following is handled exclusively by `scheduleCoalescedScrollToBottom` below.
            // A tap or a drag into the keyboard closes it. RN never closes it on scroll (`keyboardDismissMode="none"`,
            // `ThreadFeed.tsx:850`, U3-32); the owner asked for the native drag on 2026-12-22.
            .modifier(ChatKeyboardDismissModifier(scope: .composerOnly) {
                ChatComposerActivity(focusRequest: viewModel.composerFocusRequest?.id ?? 0, draft: viewModel.draftText)
            })
            .modifier(ThreadFeedTopEdgeEffectModifier())
            // Soft top-edge canvas fade prevents scrolled text from appearing razor-sliced mid-glyph under the glass header (`IMG_3496`).
            .overlay(alignment: .top) {
                ThreadFeedTopEdgeFadeOverlay(
                    canvas: ThreadRNFeedStyle.threadCanvas(for: palette).color,
                    topScrolledOffset: ThreadFeedCoarseScrollState.fadeOffset(forBucket: topFadeBucket)
                )
            }
            .refreshable { await viewModel.refreshFromPull() }
            .onScrollGeometryChange(for: ThreadFeedCoarseScrollState.self) { geometry in
                ThreadFeedCoarseScrollState.from(
                    ThreadFeedScrollMetrics.measure(
                        offsetY: geometry.contentOffset.y, containerHeight: geometry.containerSize.height,
                        contentHeight: geometry.contentSize.height,
                        insetTop: geometry.contentInsets.top, insetBottom: geometry.contentInsets.bottom
                    )
                )
            } action: { old, new in
                if new.topFadeBucket != topFadeBucket {
                    topFadeBucket = new.topFadeBucket
                }
                // A feed that fits is at its end. Updates non-observable `scrollTracker.endFollow`
                // without invalidating `ThreadFeedScrollView.body`.
                scrollTracker.handleGeometryChange(new)
                syncFeedEnd()
                // Scroll-up pagination: when the reader scrolls near the top edge, automatically fetch earlier pages
                // while holding the currently topmost row anchored in place (`IMG_3499`), gated by single-flight + cooldown.
                if !staticRendering,
                   !scrollTracker.endFollow.isSettling,
                   !scrollTracker.endFollow.isFollowing,
                   new.nearTop,
                   !new.contentFits,
                   viewModel.hasMoreHistory,
                   !viewModel.isLoadingOlderHistory,
                   scrollTracker.canStartOlderHistoryLoad(now: Date()),
                   viewModel.olderHistoryError == nil
                {
                    loadOlderHistoryPreservingAnchor(proxy: proxy, anchorRowID: rows.first?.id)
                }
                recoverIfStranded(proxy: proxy)
                guard new.roundedContentHeight != old.roundedContentHeight || new.roundedViewportHeight != old.roundedViewportHeight else { return }
                // Rows arrived or grew (streaming, live-html resize, photo send, keyboard move):
                // coalesce post-layout scroll-to-bottom instead of synchronously calling `proxy.scrollTo`
                // inside `.onScrollGeometryChange`, preventing iOS LazyVStack visible-cell culling.
                if scrollTracker.endFollow.shouldFollowContentGrowth(
                    atBottom: new.atBottom,
                    contentFits: new.contentFits,
                    disclosing: disclosureSettling
                ), lastRowID != nil {
                    scheduleCoalescedScrollToBottom(proxy: proxy, explicitJump: scrollTracker.endFollow.isSettling)
                }
                if scrollTracker.endFollow.isSettling { scheduleLandingSettle() }
            }
            .onScrollPhaseChange { old, phase in
                if old == .animating { scrollTracker.animatedScrollEnded() }
                viewModel.updateScrollDragging(phase == .interacting)
                // `.animating` is the reader too (a VoiceOver page): the feed's own scrolls never animate.
                scrollTracker.userScrolling = phase == .interacting || phase == .decelerating || phase == .animating
                if phase == .interacting {
                    scrollTracker.endFollow.userScrollBegan()
                    scrollTracker.cancelLandingTasks()
                    scrollTracker.cancelPendingBottomFollow()
                } else if phase == .idle {
                    recoverIfStranded(proxy: proxy)
                }
            }
            .onAppear {
                scrollTracker.isOnScreen = true
                recoverIfStranded(proxy: proxy)
            }
            // The list opened or first filled: land at its newest row (RN `initialScrollAtEnd`; the list key is the thread plus
            // empty or filled, `ThreadFeed.tsx:381`).
            .onChange(of: ThreadFeedEndFollow.landingKey(threadID: viewModel.threadID, hasRows: !rows.isEmpty), initial: true) { _, key in
                guard scrollTracker.endFollow.begin(key: key) else { return }
                scrollTracker.landingStartedAt = Date()
                scrollTracker.cancelLandingTasks()
                viewModel.markJumpedToBottom()
                if lastRowID != nil { scheduleCoalescedScrollToBottom(proxy: proxy, explicitJump: true) }
                armLandingHardDeadline()
                scheduleLandingSettle()
            }
            // The screen moved the feed: Latest or a send goes to the newest message, find in thread to a match.
            .onChange(of: scrolledRowID) { _, rowID in
                guard let rowID else { return }
                let jumps = viewModel.scrollState.latestJumps
                let jumped = jumps != scrollTracker.handledJumps
                let reveals = viewModel.scrollState.findReveals
                let revealed = reveals != scrollTracker.handledFindReveals
                guard jumped || revealed || !scrollTracker.userScrolling else { return }
                if jumped { scrollTracker.handledJumps = jumps }
                if revealed {
                    scrollTracker.handledFindReveals = reveals
                    scrollTracker.cancelPendingBottomFollow()
                    scrollTracker.endFollow.revealed()
                    syncFeedEnd()
                    ThreadFeedSearchReveal.show(rowID, in: feedState, rows: currentRows) { proxy.scrollTo(rowID, anchor: .bottom) }
                    return
                }
                let toEnd = scrollTracker.endFollow.screenMoved(
                    to: rowID, jumped: jumped, tailRowIDs: rows.suffix(3).map(\.id), contentFits: scrollTracker.lastState?.contentFits ?? false
                )
                syncFeedEnd()
                if toEnd {
                    scheduleCoalescedScrollToBottom(proxy: proxy, explicitJump: true)
                } else {
                    scrollTracker.cancelPendingBottomFollow()
                    proxy.scrollTo(rowID, anchor: .bottom)
                }
            }
            // A jump that wrote the same target as before changes no scroll target; act on the jump alone, after the target
            // handler above has had its turn.
            .onChange(of: viewModel.scrollState.latestJumps) { _, _ in
                Task { @MainActor in
                    let jumps = viewModel.scrollState.latestJumps
                    guard jumps != scrollTracker.handledJumps else { return }
                    scrollTracker.handledJumps = jumps
                    scrollTracker.endFollow.jumpedToEnd()
                    syncFeedEnd()
                    if feedState.rows(for: resolved).last != nil {
                        scheduleCoalescedScrollToBottom(proxy: proxy, explicitJump: true)
                    }
                }
            }
            // Find in thread / history search revealed a match: stay on it even if `scrolledRowID` already held the
            // same row ID (e.g. re-revealing after scrolling away) or while the scroll view is still decelerating.
            .onChange(of: viewModel.scrollState.findReveals) { _, _ in
                Task { @MainActor in
                    let reveals = viewModel.scrollState.findReveals
                    guard scrollTracker.consumeFindReveal(reveals) else { return }
                    scrollTracker.cancelPendingBottomFollow()
                    scrollTracker.endFollow.revealed()
                    syncFeedEnd()
                    if let targetID = scrolledRowID {
                        ThreadFeedSearchReveal.show(targetID, in: feedState, rows: currentRows) { proxy.scrollTo(targetID, anchor: .bottom) }
                    }
                }
            }
        }
        .onDisappear {
            scrollTracker.isOnScreen = false
            scrollTracker.cancelAllTasks()
        }
        .onChange(of: resolved.source.latestRun, initial: true) { _, latest in
            feedState.observeLatestRun(latest)
        }
        // goat-thread links and thread chips open the thread in the app (RN `useThreadFeedMarkdown.tsx:181-194`, U3-19).
        .environment(\.goatOpenThreadReference, openThread.map { open in
            { @Sendable threadID in Task { @MainActor in open(threadID) } }
        })
        .environment(\.goatOpenFeedFile, ThreadFeedNavigation.openFile(
            navigator: navigator, thread: GoatThreadRef(environmentId: environmentID, threadId: viewModel.threadID)
        ))
        .environment(\.threadWorkspaceMediaLoader, ThreadFeedNavigation.workspaceMediaLoader(client: viewModel.client, threadID: viewModel.threadID))
        // Media and file-link menus resolve relative paths against the thread's root (#6617 review P2).
        .environment(\.threadWorkspaceRoot, detail.workspaceRoot)
        .environment(\.threadMcpAppContext, (viewModel.client as? any GoatCoreMcpAppClient).map { client in
            ThreadMcpAppFeedContext(client: client, viewModel: viewModel,
                                    environmentID: threadMcpEnvironmentID(machineID: viewModel.machineID, summaryMachineID: detail.summary.machineID))
        })
        // Pooled web views (live visuals, MCP apps) follow the app into the background and back (#6703 review P2-3).
        .webViewPoolLifecycle()
        // Use template (RN ThreadDetailScreen.tsx:1372-1381).
        .environment(\.threadUseArtifactTemplate, Self.useTemplateAction(for: viewModel))
        .alert("Thread unavailable", isPresented: $ambiguousThreadLinkAlert) {
            Button("OK", role: .cancel) {}
        } message: {
            Text("More than one machine has a thread with this id.")
        }
    }

    /// Loads older log lines and keeps the reader's current top anchor row pinned so prepended rows
    /// appear smoothly above without jumping to the top or bottom of the feed or looping re-entrantly.
    private func loadOlderHistoryPreservingAnchor(proxy: ScrollViewProxy, anchorRowID: String?) {
        guard scrollTracker.beginOlderHistoryLoad(), viewModel.hasMoreHistory, !viewModel.isLoadingOlderHistory else {
            return
        }
        disclosureSettling = true
        scrollTracker.settleTask?.cancel()
        scrollTracker.cancelPendingBottomFollow()
        scrollTracker.endFollow.disclosed()
        syncFeedEnd()
        Task { @MainActor in
            defer { scrollTracker.finishOlderHistoryLoad(now: Date()) }
            let loaded = await viewModel.loadOlderHistory()
            if loaded, let anchorRowID {
                // Allow SwiftUI's LazyVStack a frame to commit the prepended rows before pinning the anchor
                // without spring animation (avoids fighting active deceleration on 120Hz scroll-up).
                try? await Task.sleep(for: .milliseconds(16))
                if !Task.isCancelled {
                    var transaction = Transaction()
                    transaction.disablesAnimations = true
                    withTransaction(transaction) {
                        proxy.scrollTo(anchorRowID, anchor: .top)
                    }
                }
            }
            settleDisclosure(proxy: proxy)
        }
    }

    /// Loads omitted intermediate lines for a deferred folded turn (`foldedTurns` `fromSeq..=toSeq`),
    /// falling back to older-history pagination only when no targeted digest range exists.
    private func loadDeferredWorkPreservingAnchor(runID: String, proxy: ScrollViewProxy, anchorRowID: String?) {
        guard scrollTracker.beginOlderHistoryLoad(), !viewModel.isLoadingOlderHistory else { return }
        disclosureSettling = true
        scrollTracker.settleTask?.cancel()
        scrollTracker.cancelPendingBottomFollow()
        scrollTracker.endFollow.disclosed()
        syncFeedEnd()
        Task { @MainActor in
            defer { scrollTracker.finishOlderHistoryLoad(now: Date()) }
            var loaded = await viewModel.loadDeferredTurnWork(runID: runID)
            if !loaded, viewModel.hasMoreHistory {
                loaded = await viewModel.loadOlderHistory()
            }
            if loaded, let anchorRowID {
                try? await Task.sleep(for: .milliseconds(16))
                if !Task.isCancelled {
                    var transaction = Transaction()
                    transaction.disablesAnimations = true
                    withTransaction(transaction) {
                        proxy.scrollTo(anchorRowID, anchor: .top)
                    }
                }
            }
            settleDisclosure(proxy: proxy)
        }
    }

    /// Holds the toggled row in place while the opened or closed rows lay out (RN pauses end-following for
    /// the disclosure, `thread-feed/useThreadFeedDisclosureMotion.ts:96-141`).
    private func disclose(proxy: ScrollViewProxy, _ change: () -> Void) {
        disclosureSettling = true
        scrollTracker.cancelPendingBottomFollow()
        scrollTracker.endFollow.disclosed()
        syncFeedEnd()
        change()
        settleDisclosure(proxy: proxy)
    }

    private func settleDisclosure(proxy: ScrollViewProxy) {
        scrollTracker.settleTask?.cancel()
        scrollTracker.settleTask = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(360))
            guard !Task.isCancelled else { return }
            disclosureSettling = false
            recoverIfStranded(proxy: proxy)
        }
    }

    /// Empty space fills the viewport (`ChatFeedEnd`): bring the newest row back. Never during a touch, a bounce or a fold.
    private func recoverIfStranded(proxy: ScrollViewProxy) {
        guard !staticRendering, scrollTracker.isStranded(disclosing: disclosureSettling) else { return }
        if scrollTracker.endFollow.isHoldingReveal, let match = scrolledRowID, currentRows.contains(where: { $0.id == match }) {
            proxy.scrollTo(match, anchor: .bottom)
            return
        }
        scheduleCoalescedScrollToBottom(proxy: proxy)
    }

    /// Latest reads the measured distance from the end, the fit of the content and the follow state together.
    private func syncFeedEnd() {
        viewModel.updateFeedEnd(
            contentFits: scrollTracker.lastState?.contentFits ?? false,
            nearEnd: scrollTracker.lastState?.nearBottom ?? false,
            following: scrollTracker.endFollow.isFollowing
        )
    }

    /// Throttles rapid content-height / viewport changes (streaming tokens, live-html resizes, photo sends)
    /// into post-layout, non-animated scrolls to the stable bottom sentinel without debounce starvation:
    /// - Passive growth reuses any already-scheduled timer (firing smoothly every ~32ms under 60Hz streams).
    /// - Explicit jumps (Latest, Send, Landing) supersede disclosure settling and deceleration immediately.
    /// - The scroll is checked against the real last row and repeated while row heights settle (`ChatFeedTailStabilizer`).
    private func scheduleCoalescedScrollToBottom(proxy: ScrollViewProxy, explicitJump: Bool = false) {
        if explicitJump {
            disclosureSettling = false
            scrollTracker.userScrolling = false
            scrollTracker.settleTask?.cancel()
            scrollTracker.settleTask = nil
            scrollTracker.cancelPendingBottomFollow()
        } else if scrollTracker.hasPendingBottomFollow {
            scrollTracker.grewWhileFollowing = true
            return
        }
        let token = scrollTracker.nextBottomFollowToken()
        scrollTracker.bottomFollowTask = Task { @MainActor in
            defer { scrollTracker.clearBottomFollowTaskIfMatching(token) }
            if explicitJump {
                await Task.yield()
            } else {
                try? await Task.sleep(for: .milliseconds(ThreadFeedScrollTracker.bottomFollowCoalesceIntervalMs))
            }
            let mayMove: @MainActor () -> Bool = {
                scrollTracker.isOnScreen && (scrollTracker.isStranded(disclosing: disclosureSettling)
                    || scrollTracker.shouldExecuteBottomFollow(explicitJump: explicitJump, disclosing: disclosureSettling))
            }
            guard !Task.isCancelled, mayMove() else { return }
            scrollTracker.grewWhileFollowing = false
            scrollToEnd(proxy: proxy)
            await ChatFeedTailStabilizer.follow(
                tail: { scrollTracker.tailPlacement }, takeGrowth: { scrollTracker.takeGrowth() }, mayMove: mayMove,
                move: { scrollToEnd(proxy: proxy, viaRowFromEnd: $0) }
            )
        }
    }

    private var currentRows: [ThreadFeedRow] {
        viewModel.feedDetail.map { feedState.rows(for: feedState.resolved(for: $0, steerOrder: viewModel.turnControl.steerOrder)) } ?? []
    }

    private func scrollToEnd(proxy: ScrollViewProxy, viaRowFromEnd fromEnd: Int? = nil) {
        let rows = currentRows
        var transaction = Transaction()
        transaction.disablesAnimations = true
        withTransaction(transaction) {
            if let fromEnd, let row = rows.suffix(fromEnd).first {
                proxy.scrollTo(row.id, anchor: .top)
            } else {
                proxy.scrollTo(Self.bottomAnchorID, anchor: .bottom)
            }
        }
    }

    /// Settles landing once rows hold still briefly, settling synchronously once `maxLandingSettleDuration`
    /// has elapsed so continuous 60/120Hz streaming geometry updates can never wedge `isSettling == true`.
    private func scheduleLandingSettle() {
        let elapsed = scrollTracker.landingStartedAt.map { Date().timeIntervalSince($0) } ?? 0
        if scrollTracker.endFollow.settleIfExpired(elapsed: elapsed) {
            scrollTracker.cancelLandingTasks()
            return
        }
        scrollTracker.landingTask?.cancel()
        let wait = max(0, min(0.15, ThreadFeedEndFollow.maxLandingSettleDuration - elapsed))
        scrollTracker.landingTask = Task { @MainActor in
            if wait > 0 {
                try? await Task.sleep(for: .seconds(wait))
            }
            guard !Task.isCancelled else { return }
            scrollTracker.endFollow.settled()
            scrollTracker.cancelLandingTasks()
        }
    }

    /// Hard uncancelled landing deadline guaranteeing `isSettling` clears even under nonstop geometry churn.
    private func armLandingHardDeadline() {
        scrollTracker.landingDeadlineTask?.cancel()
        scrollTracker.landingDeadlineTask = Task { @MainActor in
            try? await Task.sleep(for: .seconds(ThreadFeedEndFollow.maxLandingSettleDuration))
            guard !Task.isCancelled else { return }
            scrollTracker.endFollow.settled()
            scrollTracker.cancelLandingTasks()
        }
    }
}

/// Coarse equatable scroll state observed by `.onScrollGeometryChange`: strips continuous per-frame
/// pixel offsets so steady 120Hz scrolling fires ZERO SwiftUI body updates.
struct ThreadFeedCoarseScrollState: Equatable {
    let nearBottom: Bool
    let atBottom: Bool
    let nearTop: Bool
    let contentFits: Bool
    /// 0 = at top (alpha 0), 1 = within fade band (0..<14pt), 2 = scrolled past fade band (>= 14pt).
    let topFadeBucket: UInt8
    let roundedContentHeight: Int
    let roundedViewportHeight: Int
    /// Empty space below the last row fills the bottom of the viewport.
    let pastEnd: Bool

    init(
        nearBottom: Bool,
        nearTop: Bool,
        contentFits: Bool,
        topFadeBucket: UInt8,
        roundedContentHeight: Int,
        roundedViewportHeight: Int,
        atBottom: Bool = false,
        pastEnd: Bool = false
    ) {
        self.nearBottom = nearBottom
        self.atBottom = atBottom
        self.nearTop = nearTop
        self.contentFits = contentFits
        self.topFadeBucket = topFadeBucket
        self.roundedContentHeight = roundedContentHeight
        self.roundedViewportHeight = roundedViewportHeight
        self.pastEnd = pastEnd
    }

    static func from(_ metrics: ThreadFeedScrollMetrics) -> Self {
        let bucket: UInt8
        if metrics.topScrolledOffset <= 0.5 {
            bucket = 0
        } else if metrics.topScrolledOffset < ThreadFeedTopEdgeFadeOverlay.fadeHeight {
            bucket = 1
        } else {
            bucket = 2
        }
        return Self(
            nearBottom: metrics.nearBottom,
            nearTop: metrics.nearTop,
            contentFits: metrics.contentFits,
            topFadeBucket: bucket,
            roundedContentHeight: Int(metrics.contentHeight.rounded()),
            roundedViewportHeight: Int(metrics.viewportHeight.rounded()),
            atBottom: metrics.atBottom,
            pastEnd: metrics.pastEnd
        )
    }

    static func fadeOffset(forBucket bucket: UInt8) -> CGFloat {
        switch bucket {
        case 0: return 0
        case 1: return ThreadFeedTopEdgeFadeOverlay.fadeHeight * 0.5
        default: return ThreadFeedTopEdgeFadeOverlay.fadeHeight
        }
    }
}

/// Non-observable scroll/pagination controller owned by `ThreadFeedScrollView` so 120Hz scroll bookkeeping
/// and single-flight/cooldown pagination guards never trigger SwiftUI body invalidations.
@MainActor
final class ThreadFeedScrollTracker {
    static let olderHistoryCooldownSeconds: TimeInterval = 0.35
    static let bottomFollowCoalesceIntervalMs: UInt64 = 32

    /// Landing & end-follow state lives off SwiftUI `@State` so steady 120Hz `roundedContentHeight`
    /// geometry updates never invalidate `ThreadFeedScrollView.body`.
    var endFollow = ThreadFeedEndFollow()
    var lastState: ThreadFeedCoarseScrollState?
    var userScrolling = false
    var handledJumps = 0
    var handledFindReveals = 0
    var landingStartedAt: Date?
    var landingTask: Task<Void, Never>?
    var landingDeadlineTask: Task<Void, Never>?
    var settleTask: Task<Void, Never>?
    var bottomFollowTask: Task<Void, Never>?
    /// Rows changed while a follow was already under way; that follow scrolls once more.
    var grewWhileFollowing = false
    /// Where the feed's last row really is.
    let tail = ChatFeedTail()
    /// False once the screen is covered or closed: nothing lays out rows then.
    var isOnScreen = true
    private var bottomFollowToken: UInt64 = 0
    private(set) var olderHistoryRequestInFlight = false
    private(set) var lastOlderHistoryCompletedAt: Date?

    var hasPendingBottomFollow: Bool {
        bottomFollowTask != nil
    }

    func nextBottomFollowToken() -> UInt64 {
        bottomFollowToken &+= 1
        return bottomFollowToken
    }

    func clearBottomFollowTaskIfMatching(_ token: UInt64) {
        if bottomFollowToken == token {
            bottomFollowTask = nil
        }
    }

    /// Passive growth respects disclosure settling and active user scrolling; explicit jumps (Latest/Send/Landing)
    /// execute even during scroll deceleration or right after a disclosure, yielding only to a fresh finger touch
    /// (`phase == .interacting` cancels `bottomFollowTask`) or loss of `endFollow.isFollowing`.
    func shouldExecuteBottomFollow(explicitJump: Bool, disclosing: Bool) -> Bool {
        guard endFollow.isFollowing else { return false }
        if explicitJump { return true }
        return !disclosing && !userScrolling
    }

    func cancelPendingBottomFollow() {
        bottomFollowTask?.cancel()
        bottomFollowTask = nil
    }

    func cancelLandingTasks() {
        landingTask?.cancel()
        landingTask = nil
        landingDeadlineTask?.cancel()
        landingDeadlineTask = nil
    }

    func cancelAllTasks() {
        cancelLandingTasks()
        settleTask?.cancel()
        settleTask = nil
        bottomFollowTask?.cancel()
        bottomFollowTask = nil
    }

    /// Applies a scroll geometry update off SwiftUI `@State` and returns `true` only when
    /// `endFollow.isSettling` transitioned (the sole property mirrored into view `@State`).
    @discardableResult
    func handleGeometryChange(_ new: ThreadFeedCoarseScrollState) -> Bool {
        let wasSettling = endFollow.isSettling
        lastState = new
        endFollow.geometryChanged(nearBottom: new.nearBottom || new.contentFits, userScrolling: userScrolling)
        return endFollow.isSettling != wasSettling
    }

    func consumeFindReveal(_ currentReveals: Int) -> Bool {
        guard currentReveals != handledFindReveals else { return false }
        handledFindReveals = currentReveals
        return true
    }

    func canStartOlderHistoryLoad(now: Date) -> Bool {
        guard !olderHistoryRequestInFlight else { return false }
        if let completedAt = lastOlderHistoryCompletedAt,
           now.timeIntervalSince(completedAt) < Self.olderHistoryCooldownSeconds
        {
            return false
        }
        return true
    }

    @discardableResult
    func beginOlderHistoryLoad() -> Bool {
        guard !olderHistoryRequestInFlight else { return false }
        olderHistoryRequestInFlight = true
        return true
    }

    func finishOlderHistoryLoad(now: Date) {
        olderHistoryRequestInFlight = false
        lastOlderHistoryCompletedAt = now
    }
}

/// What the feed reads from its scroll geometry: whether the newest row is in view, whether the reader reached the
/// top edge for older-history pagination, and the content and viewport heights whose changes mean rows arrived, grew
/// or the keyboard moved.
struct ThreadFeedScrollMetrics: Equatable {
    let nearBottom: Bool
    let atBottom: Bool
    let nearTop: Bool
    /// How many points the scroll view has scrolled past its resting top edge (drives the subtle top-edge fade).
    let topScrolledOffset: CGFloat
    /// The whole content shows between the insets: there is nothing below to go to.
    let contentFits: Bool
    let contentHeight: CGFloat
    let viewportHeight: CGFloat
    /// The offset lies past the end of the content: only empty space shows below the last row.
    let pastEnd: Bool

    /// The distance from the end counts the bottom inset the feed scrolls under (the floating control band); within 48 pt is
    /// at the end. Within 80 pt of the top edge triggers scroll-up history pagination.
    static func measure(offsetY: CGFloat, containerHeight: CGFloat, contentHeight: CGFloat, insetTop: CGFloat, insetBottom: CGFloat) -> Self {
        let distanceFromBottom = contentHeight + insetBottom - (offsetY + containerHeight)
        let topOffset = max(0, offsetY + insetTop)
        let pastEnd = ChatFeedEnd.isPastEnd(
            offsetY: offsetY, contentHeight: contentHeight, containerHeight: containerHeight,
            insetTop: insetTop, insetBottom: insetBottom
        )
        return ThreadFeedScrollMetrics(
            nearBottom: distanceFromBottom <= 48,
            atBottom: distanceFromBottom <= 4 && !pastEnd,
            nearTop: topOffset <= 80,
            topScrolledOffset: topOffset,
            contentFits: containerHeight > 0 && contentHeight + insetTop + insetBottom <= containerHeight + 0.5,
            contentHeight: contentHeight,
            viewportHeight: containerHeight,
            pastEnd: pastEnd
        )
    }
}


/// Where the feed's links go. Each returns nil when neither the caller nor the app's navigator can open the
/// destination, and the control is then drawn without a tap.
enum ThreadFeedNavigation {
    /// Loads workspace images and video for the media viewer, or nil while the client cannot serve them (P5B1-04).
    @MainActor
    static func workspaceMediaLoader(
        client: any GoatCoreClientProtocol, threadID: String
    ) -> (@MainActor @Sendable (String) async throws -> URL)? {
        guard client.canLoadWorkspaceMedia else { return nil }
        return { path in try await client.loadWorkspaceMedia(threadID: threadID, path: path) }
    }

    @MainActor
    static func openFile(navigator: GoatNavigator?, thread: GoatThreadRef) -> (@MainActor @Sendable (String, Int?) -> Void)? {
        guard let navigator, navigator.canOpen(.threadFile) else { return nil }
        return { path, line in _ = navigator.navigate(.threadFile(GoatFilesContext(thread), path: path, line: line)) }
    }
    /// A child agent's row or `goat-thread://v1/<id>` link opens its thread on its owning machine across the fleet
    /// (RN `useOpenLinkedThread` + `resolveMobileThreadLink`, `thread-work-log.tsx:1297-1309`). Fails closed on ambiguity.
    @MainActor
    static func openThread(
        caller: (@MainActor @Sendable (String) -> Void)?,
        navigator: GoatNavigator?,
        environmentID: String,
        currentThreadID: String = "",
        resolveLinkedThread: (@MainActor @Sendable (_ threadID: String, _ currentEnvironmentID: String, _ currentThreadID: String) -> WorkspaceViewModel.LinkedThreadResolution)? = nil,
        onAmbiguous: (@MainActor @Sendable () -> Void)? = nil
    ) -> (@MainActor @Sendable (String) -> Void)? {
        if let caller { return caller }
        guard let navigator, navigator.canOpen(.thread) else { return nil }
        return { threadID in
            if let resolveLinkedThread {
                switch resolveLinkedThread(threadID, environmentID, currentThreadID) {
                case .resolved(let ref):
                    navigator.openLinkedThread(ref)
                case .ambiguous:
                    onAmbiguous?()
                }
            } else {
                // Shell hook (S1, P15B-01): back to the thread below instead of a duplicate card (RN `useOpenLinkedThread`).
                navigator.openLinkedThread(GoatThreadRef(environmentId: environmentID, threadId: threadID))
            }
        }
    }

    /// The diff stat pushes the thread's review (RN `TurnDiffStat.tsx:17-20`, `ThreadFeed.tsx:159-168`, U3-23).
    @MainActor
    static func openTurnDiff(
        caller: ((ThreadFeedCheckpoint) -> Void)?, navigator: GoatNavigator?, thread: GoatThreadRef
    ) -> ((ThreadFeedCheckpoint) -> Void)? {
        if let caller { return caller }
        guard let navigator, navigator.canOpen(.threadReview) else { return nil }
        // RN selects the checkpoint's review section, then opens the review (ThreadFeed.tsx:159-170). Without a turn count
        // the run names the section, and with neither an earlier selection is cleared.
        return { checkpoint in
            ThreadReviewSelection.shared.select(sectionID: checkpoint.turnCount.map { "turn:\($0)" } ?? (checkpoint.runID.isEmpty ? nil : "run:\(checkpoint.runID)"), for: thread)
            _ = navigator.navigate(.threadReview(thread))
        }
    }

    /// A turn's artifact chip pushes the viewer with RN's params (`TurnArtifactChip.tsx:20-23`): the environment, the machine
    /// label ("Machine" when unknown), the artifact and its version. With no environment the viewer cannot open, so no chip
    /// shows (P7T1b-01).
    @MainActor
    static func openArtifact(
        caller: ((GoatTurnArtifactItem) -> Void)?, navigator: GoatNavigator?, environmentID: String?, machineLabel: String?
    ) -> ((GoatTurnArtifactItem) -> Void)? {
        if let caller { return caller }
        guard let navigator, navigator.canOpen(.artifactViewer), let environmentID, !environmentID.isEmpty else { return nil }
        let label = machineLabel?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty ?? "Machine"
        return { item in
            guard let artifactID = item.artifactId else { return }
            var params = ["environmentId": environmentID, "machineLabel": label, "artifactId": artifactID]
            if let version = item.version { params["version"] = String(version) }
            _ = navigator.navigate(.artifactViewer(GoatRouteParams(params)))
        }
    }
}

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}


extension ThreadFeedScrollView {
    /// What a feed template card's Use template does: RN's prompt in the draft, then the composer takes focus with
    /// the cursor at the end (ComposerFocusHook).
    static func useTemplateAction(for viewModel: ThreadDetailViewModel) -> @MainActor (ThreadArtifactTemplate) -> Void {
        { [viewModel] template in
            viewModel.applyArtifactTemplate(template)
        }
    }
}
