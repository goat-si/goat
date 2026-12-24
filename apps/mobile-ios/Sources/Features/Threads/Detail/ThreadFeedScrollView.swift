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
        let parts = scrollTracker.split(rows)
        ScrollViewReader { proxy in
            let feedRow = { (row: ThreadFeedRow, isLazy: Bool) in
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
                .modifier(ThreadFeedRowMarker(rowID: row.id, isLazy: isLazy, places: scrollTracker.places))
                .id(row.id)
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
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
                        ForEach(parts.lazy) { feedRow($0, true) }
                    }
                    // Never in the lazy stack: see `ThreadFeedEagerRows`.
                    ForEach(parts.eager) { feedRow($0, false) }
                    Color.clear
                        .frame(height: 1)
                        .accessibilityHidden(true)
                        .modifier(ChatFeedTailProbe(tail: scrollTracker.tail) { recoverIfStranded(proxy: proxy) })
                        .id(Self.bottomAnchorID)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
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
                scrollTracker.noteReadingPlace(in: rows)
                // Scroll-up pagination: when the reader scrolls near the top edge, automatically fetch earlier pages
                // while holding the currently topmost row anchored in place (`IMG_3499`), gated by single-flight + cooldown.
                loadOlderHistoryIfAtTop(proxy: proxy)
                recoverIfStranded(proxy: proxy)
                guard new.roundedContentHeight != old.roundedContentHeight || new.roundedViewportHeight != old.roundedViewportHeight else { return }
                // Rows arrived or grew (streaming, live-html resize, photo send, keyboard move):
                // coalesce post-layout scroll-to-bottom instead of synchronously calling `proxy.scrollTo`
                // inside `.onScrollGeometryChange`, preventing iOS LazyVStack visible-cell culling.
                if scrollTracker.endFollow.shouldFollowContentGrowth(
                    atBottom: new.atBottom,
                    contentFits: new.contentFits,
                    disclosing: scrollTracker.foldSettling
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
                    // At the top, and on a feed too short to scroll, the position does not change any more. The touch says it.
                    loadOlderHistoryIfAtTop(proxy: proxy, isDrag: true)
                } else if phase == .idle {
                    scrollTracker.noteReadingPlace(in: rows)
                    recoverIfStranded(proxy: proxy)
                }
            }
            // The failed page is tried again once the connection is back.
            .onChange(of: viewModel.olderHistoryError) { _, error in
                if error == nil { loadOlderHistoryIfAtTop(proxy: proxy) }
            }
            .onAppear {
                scrollTracker.isOnScreen = true
                scrollTracker.places.onEmpty = { recheckRows(proxy: proxy) }
                recoverIfStranded(proxy: proxy)
            }
            // Rows can go, come or change their ID without any change of size or offset, and leave none on screen.
            .onChange(of: ThreadFeedRowsRevision(rows), initial: true) { old, new in
                scrollTracker.hasRows = new.count > 0
                // A finished turn folds up at once. The end is reached in the same update, before an empty frame is drawn.
                if new.count < old.count, scrollTracker.shouldExecuteBottomFollow(explicitJump: false, disclosing: scrollTracker.foldSettling) {
                    scrollToEnd(proxy: proxy)
                }
                recheckRows(proxy: proxy)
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
            .onChange(of: scrolledRowID) { _, target in
                guard let target else { return }
                let rowID = ThreadFeedSearchReveal.rowID(of: target, in: currentRows)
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
                    ThreadFeedSearchReveal.show(target, in: feedState, rows: currentRows) { scrollToMessage(target, proxy: proxy) }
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
                        ThreadFeedSearchReveal.show(targetID, in: feedState, rows: currentRows) { scrollToMessage(targetID, proxy: proxy) }
                    }
                }
            }
        }
        .onDisappear {
            scrollTracker.leftScreen()
        }
        .onChange(of: resolved.source.latestRun, initial: true) { _, latest in
            feedState.observeLatestRun(latest)
        }
        // goat-thread links and thread chips open the thread in the app (RN `useThreadFeedMarkdown.tsx:181-194`, U3-19).
        .environment(\.goatOpenThreadReference, openThread.map { open in
            { @Sendable threadID in Task { @MainActor in open(threadID) } }
        })
        .environment(\.goatOpenFeedFile, ThreadFeedNavigation.openFile(
            navigator: navigator, thread: GoatThreadRef(environmentId: environmentID, threadId: viewModel.threadID),
            workspaceRoot: detail.workspaceRoot, client: viewModel.client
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
        guard viewModel.hasMoreHistory, scrollTracker.beginOlderHistoryLoad(isLoading: viewModel.isLoadingOlderHistory) else { return }
        scrollTracker.cancelPendingBottomFollow()
        scrollTracker.endFollow.disclosed()
        syncFeedEnd()
        Task { @MainActor in
            // Read right after a page arrived, while the old layout still stands.
            var place: ThreadFeedReadingPlace?, wasAtTop = true
            let result = await viewModel.loadOlderHistory { () -> ThreadOlderPageLook in
                wasAtTop = scrollTracker.isAtTop
                place = wasAtTop ? nil : scrollTracker.places.current
                let rows = currentRows
                guard rows.first?.id == anchorRowID else {
                    // Only while the new rows take their place. The wait for the network holds nothing back.
                    scrollTracker.foldSettling = true
                    return .newRows
                }
                return wasAtTop ? .sameRows : .readerLeft
            }
            if result == .newRows {
                // Allow SwiftUI's LazyVStack a frame to commit the prepended rows before pinning the anchor
                // without spring animation (avoids fighting active deceleration on 120Hz scroll-up).
                try? await Task.sleep(for: .milliseconds(16))
                await holdPlace(place, firstRowID: wasAtTop ? anchorRowID : nil, proxy: proxy)
            }
            scrollTracker.finishOlderHistoryLoad(now: Date())
            // Without new rows the next touch goes on, so an idle reader never loads a whole thread.
            if result == .newRows { recheckTop(proxy: proxy) }
            settleDisclosure(proxy: proxy)
        }
    }

    /// Older rows arrived above. A reader at the top keeps the row that was first. One who scrolled on meanwhile keeps the row on
    /// screen, and one who went to the newest message stays there.
    private func holdPlace(_ place: ThreadFeedReadingPlace?, firstRowID: String?, proxy: ScrollViewProxy) async {
        guard !Task.isCancelled else { return }
        guard !scrollTracker.endFollow.isFollowing else { return scheduleCoalescedScrollToBottom(proxy: proxy, explicitJump: true) }
        guard let rowID = place?.rowID ?? firstRowID else { return }
        var transaction = Transaction()
        transaction.disablesAnimations = true
        withTransaction(transaction) { proxy.scrollTo(rowID, anchor: place?.anchor ?? .top) }
        guard let place else { return }
        try? await Task.sleep(for: .milliseconds(16))
        guard !scrollTracker.endFollow.isFollowing else { return }
        scrollTracker.places.correct(to: place)
    }

    /// Loads the next page while the reader is at the top. A drag asks for it too on a feed too short to scroll.
    private func loadOlderHistoryIfAtTop(proxy: ScrollViewProxy, isDrag: Bool = false) {
        guard !staticRendering, viewModel.hasMoreHistory, viewModel.olderHistoryError == nil,
              scrollTracker.wantsOlderHistory(isDrag: isDrag, isLoading: viewModel.isLoadingOlderHistory, now: Date()) else { return }
        loadOlderHistoryPreservingAnchor(proxy: proxy, anchorRowID: currentRows.first?.id)
    }

    /// The feed reports only changes of its position. After a page that left the reader at the top nothing changes, and what
    /// changed during the pause between two loads was ignored, so the top is looked at once more.
    private func recheckTop(proxy: ScrollViewProxy) {
        scrollTracker.olderHistoryRecheck?.cancel()
        scrollTracker.olderHistoryRecheck = Task { @MainActor in
            try? await Task.sleep(for: .seconds(ThreadFeedScrollTracker.olderHistoryCooldownSeconds + 0.1))
            guard !Task.isCancelled, scrollTracker.isOnScreen else { return }
            loadOlderHistoryIfAtTop(proxy: proxy)
        }
    }

    /// Loads omitted intermediate lines for a deferred folded turn (`foldedTurns` `fromSeq..=toSeq`),
    /// falling back to older-history pagination only when no targeted digest range exists.
    private func loadDeferredWorkPreservingAnchor(runID: String, proxy: ScrollViewProxy, anchorRowID: String?) {
        guard scrollTracker.beginOlderHistoryLoad(isLoading: viewModel.isLoadingOlderHistory) else { return }
        scrollTracker.cancelPendingBottomFollow()
        scrollTracker.endFollow.disclosed()
        syncFeedEnd()
        Task { @MainActor in
            defer { scrollTracker.finishOlderHistoryLoad(now: Date()) }
            var loaded = await viewModel.loadDeferredTurnWork(runID: runID)
            if !loaded, viewModel.hasMoreHistory {
                loaded = await viewModel.loadOlderHistory()
            }
            scrollTracker.foldSettling = true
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
        scrollTracker.noteReadingPlace(in: currentRows)
        scrollTracker.foldSettling = true
        scrollTracker.cancelPendingBottomFollow()
        scrollTracker.endFollow.disclosed()
        syncFeedEnd()
        // Rows that join or leave a lazy stack in an animation can leave the viewport blank. The chevron turns on its own.
        withTransaction(Transaction(animation: nil)) { change() }
        settleDisclosure(proxy: proxy)
    }

    private func settleDisclosure(proxy: ScrollViewProxy) {
        scrollTracker.settleTask?.cancel()
        scrollTracker.settleTask = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(360))
            guard !Task.isCancelled else { return }
            scrollTracker.foldSettling = false
            recoverIfStranded(proxy: proxy)
        }
    }

    /// Empty space fills the viewport (`ChatFeedEnd`): bring the newest row back. Never during a touch, a bounce or a fold.
    /// With no row at all on screen, the reader gets back the place they were at.
    private func recoverIfStranded(proxy: ScrollViewProxy) {
        guard !staticRendering else { return }
        if scrollTracker.isBlank { return rescueBlankFeed(proxy: proxy) }
        guard scrollTracker.isStranded(disclosing: scrollTracker.foldSettling) else { return }
        if let match = heldMatch() {
            proxy.scrollTo(match, anchor: .bottom)
            return
        }
        scheduleCoalescedScrollToBottom(proxy: proxy)
    }

    private func scrollToMessage(_ messageID: String, proxy: ScrollViewProxy) {
        proxy.scrollTo(ThreadFeedSearchReveal.rowID(of: messageID, in: currentRows), anchor: .bottom)
    }

    /// The row Find holds the feed on.
    private func heldMatch() -> String? {
        guard scrollTracker.endFollow.isHoldingReveal, let target = scrolledRowID else { return nil }
        let rows = currentRows, row = ThreadFeedSearchReveal.rowID(of: target, in: rows)
        return rows.contains { $0.id == row } ? row : nil
    }

    /// Looks one frame after the rows changed, when the lazy stack has laid them out.
    private func recheckRows(proxy: ScrollViewProxy) {
        guard !staticRendering, scrollTracker.rowsRecheck == nil else { return }
        scrollTracker.rowsRecheck = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(ChatFeedBlankRescue.quickPauseMs))
            scrollTracker.rowsRecheck = nil
            guard !Task.isCancelled, scrollTracker.isOnScreen else { return }
            scrollTracker.noteReadingPlace(in: currentRows)
            recoverIfStranded(proxy: proxy)
        }
    }

    /// Goes on until a row is on screen or the screen is left. A task of its own, which neither a page load nor a fold cancels.
    private func rescueBlankFeed(proxy: ScrollViewProxy) {
        guard scrollTracker.blankRescue == nil, scrollTracker.isOnScreen else { return }
        scrollTracker.blankRescueNumber += 1
        let number = scrollTracker.blankRescueNumber
        scrollTracker.blankRescue = Task { @MainActor in
            defer { if scrollTracker.blankRescueNumber == number { scrollTracker.blankRescue = nil } }
            var rescue = ChatFeedBlankRescue()
            while true {
                try? await Task.sleep(for: .milliseconds(rescue.pauseMs))
                guard !Task.isCancelled, scrollTracker.isOnScreen else { return }
                let isBlank = scrollTracker.isBlank
                // A finger and a fold in progress keep their own offset.
                if isBlank, scrollTracker.userScrolling || scrollTracker.foldSettling { continue }
                if isBlank, rescue.moves == 0 { scrollTracker.logBlank() }
                switch rescue.next(isBlank: isBlank, rowsPerScreen: scrollTracker.rowsPerScreen) {
                case .wait: continue
                case .nudge: scrollTracker.places.nudge()
                case .away(let rows): moveToReadingPlace(proxy: proxy, rowsAway: rows)
                case .back: moveToReadingPlace(proxy: proxy, rowsAway: 0)
                case .finished:
                    if !scrollTracker.endFollow.isFollowing, !scrollTracker.userScrolling, heldMatch() == nil, let place = scrollTracker.readingPlace, rescue.moves > 0 {
                        scrollTracker.places.correct(to: place)
                    }
                    // What was held back meanwhile, such as following a reply that grew. The rescue is over, or it would hold this back too.
                    scrollTracker.rescueEnded()
                    syncFeedEnd()
                    if scrollTracker.endFollow.isFollowing, scrollTracker.lastState?.atBottom == false { scheduleCoalescedScrollToBottom(proxy: proxy) }
                    return
                }
            }
        }
    }

    /// The end while the feed follows it, the match Find holds, or the row that was being read. `rowsAway` names a row that many
    /// places before it: a scroll to where the offset already is lays nothing out.
    private func moveToReadingPlace(proxy: ScrollViewProxy, rowsAway: Int) {
        let rows = currentRows, ids = rows.map(\.id)
        let match = heldMatch()
        let place = match == nil && !scrollTracker.endFollow.isFollowing ? scrollTracker.placeToReturn(among: ids) : nil
        guard let goal = (match ?? place?.rowID).flatMap(ids.firstIndex(of:)) else {
            return scrollToEnd(proxy: proxy, viaRowFromEnd: rowsAway > 0 ? rowsAway : nil)
        }
        withTransaction(Transaction(animation: nil)) {
            if rowsAway > 0 {
                let row = ChatFeedBlankRescue.awayRow(from: goal, rowsAway: rowsAway, rowsPerScreen: scrollTracker.rowsPerScreen, count: ids.count)
                proxy.scrollTo(ids[row], anchor: .top)
            } else {
                proxy.scrollTo(ids[goal], anchor: match != nil ? .bottom : place?.anchor ?? .top)
            }
        }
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
            scrollTracker.foldSettling = false
            scrollTracker.userScrolling = false
            scrollTracker.settleTask?.cancel()
            scrollTracker.settleTask = nil
            scrollTracker.cancelPendingBottomFollow()
        } else if scrollTracker.blankRescue != nil {
            // It goes to the end itself while the feed follows it, and hands over after that.
            return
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
                scrollTracker.isOnScreen && (scrollTracker.isStranded(disclosing: scrollTracker.foldSettling)
                    || scrollTracker.shouldExecuteBottomFollow(explicitJump: explicitJump, disclosing: scrollTracker.foldSettling))
            }
            guard !Task.isCancelled, mayMove() else { return }
            scrollTracker.grewWhileFollowing = false
            scrollToEnd(proxy: proxy)
            await ChatFeedTailStabilizer.follow(
                tail: { scrollTracker.tailPlacement }, takeGrowth: { scrollTracker.takeGrowth() }, mayMove: mayMove,
                // Never further back than a screen of rows, or the first messages of the thread flash by.
                move: { scrollToEnd(proxy: proxy, viaRowFromEnd: $0.map { min($0, scrollTracker.rowsPerScreen) }) }
            )
            if !Task.isCancelled, scrollTracker.isBlank { rescueBlankFeed(proxy: proxy) }
        }
    }

    private var currentRows: [ThreadFeedRow] {
        // The rows on screen, so without those of a branch that is not shown.
        viewModel.feedDetail.map(viewModel.branchVisibleDetail).map {
            feedState.rows(for: feedState.resolved(for: $0, steerOrder: viewModel.turnControl.steerOrder))
        } ?? []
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

extension ThreadFeedScrollView {
    /// What a feed template card's Use template does: RN's prompt in the draft, then the composer takes focus with
    /// the cursor at the end (ComposerFocusHook).
    static func useTemplateAction(for viewModel: ThreadDetailViewModel) -> @MainActor (ThreadArtifactTemplate) -> Void {
        { [viewModel] template in
            viewModel.applyArtifactTemplate(template)
        }
    }
}
