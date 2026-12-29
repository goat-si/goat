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
    @Environment(WorkspaceViewModel.self) private var workspace: WorkspaceViewModel?
    @Environment(\.threadFeedStaticRendering) private var staticRendering
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.locale) private var environmentLocale
    @Bindable public var viewModel: ThreadDetailViewModel
    public let detail: ThreadDetailSnapshot
    @Binding public var scrolledRowID: String?
    public let onOpenThread: (@MainActor @Sendable (String) -> Void)?
    public let onOpenTurnDiff: ((ThreadFeedCheckpoint) -> Void)?
    public let onOpenArtifact: ((GoatTurnArtifactItem) -> Void)?
    /// How much of the feed's top the find bar covers.
    private var findBarHeight: CGFloat = 0
    /// Ambiguous cross-machine `goat-thread://v1/<id>` alert (RN `THREAD_LINK_AMBIGUOUS`, fail-closed).
    @State private var ambiguousThreadLinkAlert = false
    private var effectiveLinkAlertLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale) }
    /// Coarse top-edge fade step (0 = at top, 1 = partial 0..<14pt, 2 = full >= 14pt). Only the edge itself reads it, so
    /// scrolling evaluates neither this view nor its rows.
    @State private var topFade = ThreadFeedTopFade()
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

    func findBar(height: CGFloat) -> Self {
        var view = self
        view.findBarHeight = height
        return view
    }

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
        let hasRows = !rows.isEmpty
        let openFile = ThreadFeedNavigation.openFile(
            navigator: navigator, thread: GoatThreadRef(environmentId: environmentID, threadId: viewModel.threadID),
            workspaceRoot: detail.workspaceRoot, client: viewModel.client
        )
        let loadMedia = ThreadFeedNavigation.workspaceMediaLoader(client: viewModel.client, threadID: viewModel.threadID)
        let _ = scrollTracker.keeper.preparer.use(.init(
            palette: palette, fontSize: GoatReadingPreferences.shared.metrics(for: dynamicTypeSize).pointSize(ThreadRNFeedStyle.bodyDesignSize),
            workspaceRoot: detail.workspaceRoot, canOpenFeedFile: openFile != nil, canOpenFeedMedia: loadMedia != nil
        ))
        let actions = scrollTracker.rowActions.actions(for: .init(
            rows: rows, detail: detail, thread: ObjectIdentifier(viewModel), environmentID: environmentID, navigator: navigator.map(ObjectIdentifier.init),
            opens: [
                openThread != nil, openTurnDiff != nil, openArtifact != nil, openFile != nil, loadMedia != nil,
                onOpenThread != nil, onOpenTurnDiff != nil, onOpenArtifact != nil,
            ]
        )) {
            ThreadFeedRowActions(
                disclose: { change in disclose(change) },
                openThread: rowOpenThread,
                openTurnDiff: openTurnDiff,
                openArtifact: openArtifact,
                loadDeferredWork: { runID in loadDeferredWork(runID: runID) },
                surroundings: .init(
                    openThreadReference: openThread.map { open in { @Sendable threadID in Task { @MainActor in open(threadID) } } },
                    openFile: openFile,
                    loadMedia: loadMedia,
                    mcpApp: (viewModel.client as? any GoatCoreMcpAppClient).map { client in
                        ThreadMcpAppFeedContext(client: client, viewModel: viewModel,
                                                environmentID: threadMcpEnvironmentID(machineID: viewModel.machineID, summaryMachineID: detail.summary.machineID))
                    },
                    useTemplate: Self.useTemplateAction(for: viewModel)
                )
            )
        }
        Group {
            let feedRow = { (row: ThreadFeedRow) in
                ThreadFeedRowHost(row: row, viewModel: viewModel, actions: actions, workspace: workspace)
                    .equatable()
                    .modifier(ThreadFeedRowBuildModifier(build: scrollTracker.keeper.build(of: row.id)))
                    .modifier(ThreadFeedRowMarker(rowID: row.id, places: scrollTracker.places))
                    .id(row.id)
            }
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    if viewModel.hasMoreHistory || viewModel.isLoadingOlderHistory || viewModel.olderHistoryError != nil {
                        ThreadFeedOlderHistoryHeader(
                            isLoading: viewModel.isLoadingOlderHistory,
                            errorMessage: viewModel.olderHistoryError,
                            onLoadEarlier: { loadOlderHistoryPreservingAnchor(anchorRowID: Self.firstRowID(rows)) }
                        )
                        .id("thread-older-history-header")
                    }
                    // Never a lazy stack: see `ThreadFeedWindow`.
                    ThreadFeedRowStack(rows: rows, keeper: scrollTracker.keeper, laysOutAll: staticRendering, row: feedRow)
                    ThreadLiveWorkReader(environmentID: viewModel.resolvedComposerEnvironmentID, threadID: viewModel.threadID) { work in
                        ThreadLiveWorkSection(work: work, shownIDs: ThreadWorkflowRowParts.shownIDs(rows), viewModel: viewModel)
                    }
                    Color.clear
                        .frame(height: 1)
                        .accessibilityHidden(true)
                        .modifier(ChatFeedTailProbe(tail: scrollTracker.tail) { recoverIfStranded() })
                        .id(Self.bottomAnchorID)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(GoatTokens.Layout.screenHorizontalPadding)
                .modifier(ThreadFeedLayoutProbe(keeper: scrollTracker.keeper, places: scrollTracker.places))
            }
            // Keep the feed permanently visible at opacity 1 (never hide behind `.opacity(isLandingSettling ? 0 : 1)`):
            // `.defaultScrollAnchor(.bottom, for: .initialOffset)` anchors initial load at the newest row without
            // risking a solid white screen during streaming or LazyVStack cell layout.
            .defaultScrollAnchor(.bottom, for: .initialOffset)
            // No scroll anchor for size changes or alignment: `ThreadFeedOffsetKeeper` alone moves the feed when sizes change.
            // A tap or a drag into the keyboard closes it. RN never closes it on scroll (`keyboardDismissMode="none"`,
            // `ThreadFeed.tsx:850`, U3-32); the owner asked for the native drag on 2026-12-22.
            .modifier(ChatKeyboardDismissModifier(scope: .composerOnly) {
                ChatComposerActivity(focusRequest: viewModel.composerFocusRequest?.id ?? 0, draft: viewModel.draftText)
            })
            .modifier(ThreadFeedTopEdgeEffectModifier())
            // Soft top-edge canvas fade prevents scrolled text from appearing razor-sliced mid-glyph under the glass header (`IMG_3496`).
            .overlay(alignment: .top) {
                ThreadFeedTopFadeView(fade: topFade, canvas: ThreadRNFeedStyle.threadCanvas(for: palette).color)
            }
            .refreshable { await viewModel.refreshFromPull() }
            .onScrollGeometryChange(for: ThreadFeedCoarseScrollState.self) { @Sendable geometry in
                ThreadFeedCoarseScrollState.from(
                    ThreadFeedScrollMetrics.measure(
                        offsetY: geometry.contentOffset.y, containerHeight: geometry.containerSize.height,
                        contentHeight: geometry.contentSize.height,
                        insetTop: geometry.contentInsets.top, insetBottom: geometry.contentInsets.bottom
                    )
                )
            } action: { old, new in
                if new.topFadeBucket != topFade.bucket { topFade.bucket = new.topFadeBucket }
                // A feed that fits is at its end. Updates non-observable `scrollTracker.endFollow`
                // without invalidating `ThreadFeedScrollView.body`.
                scrollTracker.handleGeometryChange(new)
                syncFeedEnd()
                scrollTracker.noteReadingPlace(in: rows)
                // Scroll-up pagination: when the reader scrolls near the top edge, automatically fetch earlier pages
                // while holding the currently topmost row anchored in place (`IMG_3499`), gated by single-flight + cooldown.
                loadOlderHistoryIfAtTop()
                recoverIfStranded()
                if new.roundedContentHeight != old.roundedContentHeight || new.roundedViewportHeight != old.roundedViewportHeight,
                   scrollTracker.endFollow.isSettling {
                    scheduleLandingSettle()
                }
            }
            .onScrollPhaseChange { old, phase in
                if old == .animating { scrollTracker.animatedScrollEnded() }
                viewModel.updateScrollDragging(phase == .interacting)
                // `.animating` is the reader too (a VoiceOver page): the feed's own scrolls never animate.
                let isReader = phase == .interacting || phase == .decelerating || phase == .animating
                // Said once more with the reader's hand on it: the geometry can be reported before the phase, or not again.
                scrollTracker.userScrolling = scrollTracker.userScrolling || isReader
                scrollTracker.noteReader()
                scrollTracker.userScrolling = isReader
                syncFeedEnd()
                if phase == .interacting {
                    scrollTracker.endFollow.userScrollBegan()
                    scrollTracker.cancelLandingTasks()
                    // At the top, and on a feed too short to scroll, the position does not change any more. The touch says it.
                    loadOlderHistoryIfAtTop(isDrag: true)
                } else if phase == .idle {
                    scrollTracker.noteReadingPlace(in: rows)
                    scrollTracker.keeper.settle()
                    recoverIfStranded()
                }
            }
            // The failed page is tried again once the connection is back.
            .onChange(of: viewModel.olderHistoryError) { _, error in
                if error == nil { loadOlderHistoryIfAtTop() }
            }
            .onAppear {
                scrollTracker.isOnScreen = true
                let tracker = scrollTracker
                tracker.keeper.follows = { [weak tracker] in tracker?.staysAtEnd ?? false }
                scrollTracker.keeper.onRows = { recheckRows() }
                scrollTracker.keeper.settle()
                recoverIfStranded()
            }
            // Rows can go, come or change their ID without any change of size or offset, and leave none on screen.
            .onChange(of: ThreadFeedRowsRevision(rows), initial: true) { _, new in
                scrollTracker.hasRows = new.count > 0
                recheckRows()
            }
            // The list opened or first filled: land at its newest row (RN `initialScrollAtEnd`; the list key is the thread plus
            // empty or filled, `ThreadFeed.tsx:381`).
            .onChange(of: ThreadFeedEndFollow.landingKey(threadID: viewModel.threadID, hasRows: !rows.isEmpty), initial: true) { _, key in
                guard scrollTracker.endFollow.begin(key: key) else { return }
                scrollTracker.landingStartedAt = Date()
                scrollTracker.cancelLandingTasks()
                viewModel.markJumpedToBottom()
                if hasRows { goToEnd() }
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
                    scrollTracker.endFollow.revealed()
                    syncFeedEnd()
                    ThreadFeedSearchReveal.show(target, in: feedState, rows: currentRows) { scrollToMessage(target) }
                    return
                }
                let toEnd = scrollTracker.endFollow.screenMoved(
                    to: rowID, jumped: jumped, tailRowIDs: rows.suffix(3).map(\.id), contentFits: scrollTracker.lastState?.contentFits ?? false
                )
                syncFeedEnd()
                if toEnd {
                    goToEnd()
                } else {
                    scrollTracker.keeper.show(rowID, at: .bottom)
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
                    if hasRows { goToEnd() }
                }
            }
            // Find in thread / history search revealed a match: stay on it even if `scrolledRowID` already held the
            // same row ID (e.g. re-revealing after scrolling away) or while the scroll view is still decelerating.
            .onChange(of: viewModel.scrollState.findReveals) { _, _ in
                Task { @MainActor in
                    let reveals = viewModel.scrollState.findReveals
                    guard scrollTracker.consumeFindReveal(reveals) else { return }
                    scrollTracker.endFollow.revealed()
                    syncFeedEnd()
                    if let targetID = scrolledRowID {
                        ThreadFeedSearchReveal.show(targetID, in: feedState, rows: currentRows) { scrollToMessage(targetID) }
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
        .environment(\.goatOpenThreadReference, actions.surroundings.openThreadReference)
        .environment(\.goatOpenFeedFile, actions.surroundings.openFile)
        .environment(\.threadWorkspaceMediaLoader, actions.surroundings.loadMedia)
        // Media and file-link menus resolve relative paths against the thread's root (#6617 review P2).
        .environment(\.threadWorkspaceRoot, detail.workspaceRoot)
        .environment(\.threadMcpAppContext, actions.surroundings.mcpApp)
        // Pooled web views (live visuals, MCP apps) follow the app into the background and back (#6703 review P2-3).
        .webViewPoolLifecycle()
        // Use template (RN ThreadDetailScreen.tsx:1372-1381).
        .environment(\.threadUseArtifactTemplate, actions.surroundings.useTemplate)
        .alert(GoatL10n.sourceText("Thread unavailable", locale: effectiveLinkAlertLocale), isPresented: $ambiguousThreadLinkAlert) {
            Button(GoatL10n.sourceText("OK", locale: effectiveLinkAlertLocale), role: .cancel) {}
        } message: {
            Text(GoatL10n.sourceText("More than one machine has a thread with this id.", locale: effectiveLinkAlertLocale))
        }
    }

    /// Loads older log lines. The keeper leaves the reader's row where it is when they arrive above it.
    private func loadOlderHistoryPreservingAnchor(anchorRowID: String?) {
        guard viewModel.hasMoreHistory, scrollTracker.beginOlderHistoryLoad(isLoading: viewModel.isLoadingOlderHistory) else { return }
        scrollTracker.endFollow.disclosed()
        syncFeedEnd()
        Task { @MainActor in
            let result = await viewModel.loadOlderHistory { () -> ThreadOlderPageLook in
                guard Self.firstRowID(currentRows) == anchorRowID else { return .newRows }
                return scrollTracker.isAtTop ? .sameRows : .readerLeft
            }
            // One frame for the new rows to take their place.
            if result == .newRows { try? await Task.sleep(for: .milliseconds(16)) }
            scrollTracker.finishOlderHistoryLoad(now: Date())
            // Without new rows the next touch goes on, so an idle reader never loads a whole thread.
            if result == .newRows { recheckTop() }
            recoverIfStranded()
        }
    }

    /// Loads the next page while the reader is at the top. A drag asks for it too on a feed too short to scroll.
    private func loadOlderHistoryIfAtTop(isDrag: Bool = false) {
        guard !staticRendering, viewModel.hasMoreHistory, viewModel.olderHistoryError == nil,
              scrollTracker.wantsOlderHistory(isDrag: isDrag, isLoading: viewModel.isLoadingOlderHistory, now: Date()) else { return }
        loadOlderHistoryPreservingAnchor(anchorRowID: Self.firstRowID(currentRows))
    }

    /// The first row that says something. The header of an open turn stays first whatever arrives below it.
    private static func firstRowID(_ rows: [ThreadFeedRow]) -> String? { (rows.first { !$0.isOpenTurnHeader } ?? rows.first)?.id }

    /// The feed reports only changes of its position. After a page that left the reader at the top nothing changes, and what
    /// changed during the pause between two loads was ignored, so the top is looked at once more.
    private func recheckTop() {
        scrollTracker.olderHistoryRecheck?.cancel()
        scrollTracker.olderHistoryRecheck = Task { @MainActor in
            try? await Task.sleep(for: .seconds(ThreadFeedScrollTracker.olderHistoryCooldownSeconds + 0.1))
            guard !Task.isCancelled, scrollTracker.isOnScreen else { return }
            loadOlderHistoryIfAtTop()
        }
    }

    /// Loads omitted intermediate lines for a deferred folded turn (`foldedTurns` `fromSeq..=toSeq`),
    /// falling back to older-history pagination only when no targeted digest range exists.
    private func loadDeferredWork(runID: String) {
        guard scrollTracker.beginOlderHistoryLoad(isLoading: viewModel.isLoadingOlderHistory) else { return }
        scrollTracker.endFollow.disclosed()
        syncFeedEnd()
        Task { @MainActor in
            defer { scrollTracker.finishOlderHistoryLoad(now: Date()) }
            let loaded = await viewModel.loadDeferredTurnWork(runID: runID)
            if !loaded, viewModel.hasMoreHistory { _ = await viewModel.loadOlderHistory() }
            scrollTracker.foldSettling = true
            settleDisclosure()
        }
    }

    /// Holds the toggled row in place while the opened or closed rows lay out (RN pauses end-following for
    /// the disclosure, `thread-feed/useThreadFeedDisclosureMotion.ts:96-141`).
    private func disclose(_ change: () -> Void) {
        scrollTracker.noteReadingPlace(in: currentRows)
        scrollTracker.foldSettling = true
        scrollTracker.endFollow.disclosed()
        syncFeedEnd()
        // Rows that join or leave a lazy stack in an animation can leave the viewport blank. The chevron turns on its own.
        withTransaction(Transaction(animation: nil)) { change() }
        settleDisclosure()
    }

    private func settleDisclosure() {
        scrollTracker.settleTask?.cancel()
        scrollTracker.settleTask = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(360))
            guard !Task.isCancelled else { return }
            scrollTracker.foldSettling = false
            scrollTracker.keeper.settle()
            recoverIfStranded()
        }
    }

    /// A feed that shows no row gives the reader back the place they were at. A feed that follows its end is put there. A reader
    /// who scrolled up is never moved.
    private func recoverIfStranded() {
        guard !staticRendering else { return }
        if scrollTracker.isBlank { return rescueBlankFeed() }
        if scrollTracker.isStranded(disclosing: scrollTracker.foldSettling) { scrollTracker.keeper.settle() }
    }

    private func scrollToMessage(_ messageID: String) {
        // A reveal waits a frame for a row that was hidden. A later one may have gone elsewhere by then.
        guard messageID == scrolledRowID, scrollTracker.endFollow.isHoldingReveal else { return }
        scrollTracker.keeper.show(ThreadFeedSearchReveal.rowID(of: messageID, in: currentRows), at: matchEdge(messageID))
    }

    /// The line of the match Find revealed, or the end of the message when only the message is known.
    private func matchEdge(_ messageID: String) -> ThreadFeedOffsetKeeper.Edge {
        guard let match = viewModel.scrollState.findMatch, match.entryId == messageID,
              let message = viewModel.branchVisibleMessages.first(where: { $0.id == messageID }) else { return .bottom }
        return .match(ThreadFeedMatchTarget(match: match, markdown: ConversationFindEntry(message: message).text, cover: findBarHeight))
    }

    /// The row Find holds the feed on.
    private func heldMatch() -> String? {
        guard scrollTracker.endFollow.isHoldingReveal, let target = scrolledRowID else { return nil }
        let rows = currentRows, row = ThreadFeedSearchReveal.rowID(of: target, in: rows)
        return rows.contains { $0.id == row } ? row : nil
    }

    /// Looks one frame after the rows changed, when they are laid out.
    private func recheckRows() {
        guard !staticRendering, scrollTracker.rowsRecheck == nil else { return }
        scrollTracker.rowsRecheck = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(ChatFeedBlankRescue.quickPauseMs))
            scrollTracker.rowsRecheck = nil
            guard !Task.isCancelled, scrollTracker.isOnScreen else { return }
            scrollTracker.noteReadingPlace(in: currentRows)
            recoverIfStranded()
        }
    }

    /// Goes on until a row is on screen or the screen is left. A task of its own, which neither a page load nor a fold cancels.
    private func rescueBlankFeed() {
        guard scrollTracker.blankRescue == nil, scrollTracker.isOnScreen else { return }
        scrollTracker.blankRescueNumber += 1
        let number = scrollTracker.blankRescueNumber
        scrollTracker.blankRescue = Task { @MainActor in
            defer { if scrollTracker.blankRescueNumber == number { scrollTracker.blankRescue = nil } }
            var rescue = ChatFeedBlankRescue()
            while true {
                try? await Task.sleep(for: .milliseconds(rescue.pauseMs))
                await ChatFeedBlankRescue.waitForForeground()
                guard !Task.isCancelled, scrollTracker.isOnScreen else { return }
                let isBlank = scrollTracker.isBlank
                // A finger and a fold in progress keep their own offset.
                if isBlank, scrollTracker.userScrolling || scrollTracker.foldSettling { continue }
                if isBlank, rescue.moves == 0 { scrollTracker.logBlank() }
                switch rescue.next(isBlank: isBlank, rowsPerScreen: scrollTracker.rowsPerScreen) {
                case .wait: continue
                case .nudge: scrollTracker.places.nudge()
                case .away(let rows): moveToReadingPlace(rowsAway: rows)
                case .back: moveToReadingPlace(rowsAway: 0)
                case .finished:
                    if !scrollTracker.endFollow.isFollowing, !scrollTracker.userScrolling, heldMatch() == nil, let place = scrollTracker.readingPlace, rescue.moves > 0 {
                        scrollTracker.places.correct(to: place)
                    }
                    // What was held back meanwhile, such as following a reply that grew. The rescue is over, or it would hold this back too.
                    scrollTracker.rescueEnded()
                    syncFeedEnd()
                    scrollTracker.keeper.settle()
                    return
                }
            }
        }
    }

    /// The end while the feed follows it, the match Find holds, or the row that was being read. `rowsAway` names a row that many
    /// places before it: a scroll to where the offset already is lays nothing out.
    private func moveToReadingPlace(rowsAway: Int) {
        let rows = currentRows, ids = rows.map(\.id)
        let match = heldMatch()
        let place = match == nil && !scrollTracker.endFollow.isFollowing ? scrollTracker.placeToReturn(among: ids) : nil
        guard let goal = (match ?? place?.rowID ?? (scrollTracker.endFollow.isFollowing ? ids.last : nil)).flatMap(ids.firstIndex(of:)) else { return }
        if rowsAway > 0 {
            let row = ChatFeedBlankRescue.awayRow(from: goal, rowsAway: rowsAway, rowsPerScreen: scrollTracker.rowsPerScreen, count: ids.count)
            scrollTracker.keeper.show(ids[row], at: .top(0))
        } else if match == nil, let place {
            scrollTracker.keeper.show(ids[goal], at: .top(place.top))
        } else {
            scrollTracker.keeper.show(ids[goal], at: match == nil ? .bottom : scrolledRowID.map(matchEdge) ?? .bottom)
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

    /// The landing, Latest and a send. They end a fold and a fling that is under way.
    private func goToEnd() {
        scrollTracker.foldSettling = false
        scrollTracker.userScrolling = false
        scrollTracker.settleTask?.cancel()
        scrollTracker.settleTask = nil
        scrollTracker.keeper.showEnd()
    }

    private var currentRows: [ThreadFeedRow] {
        // The rows on screen, so without those of a branch that is not shown.
        viewModel.feedDetail.map(viewModel.branchVisibleDetail).map {
            feedState.rows(for: feedState.resolved(for: $0, steerOrder: viewModel.turnControl.steerOrder))
        } ?? []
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
