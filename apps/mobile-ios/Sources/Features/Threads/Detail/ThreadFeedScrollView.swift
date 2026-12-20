import SwiftUI

/// Everything between the thread header and the composer: the RN feed rows (messages, turn folds, work-log
/// headers and rows, subagents, the thinking row) in one bottom-anchored scroll view.
///
/// Navigation the feed starts goes through the caller's closures when given, otherwise through the app's
/// `GoatNavigator` when it can open the destination (RN routes `Thread`, `ThreadReview`, `ArtifactViewer`). A control whose
/// destination cannot open is drawn without its tap, never as a button that does nothing.
public struct ThreadFeedScrollView: View {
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
    /// Landing at the newest row and following it (RN `ThreadFeed.tsx:381,407,808-825,855-856`).
    @State private var endFollow = ThreadFeedEndFollow()
    /// Coarse top-edge fade step (0 = at top, 1 = partial 0..<14pt, 2 = full >= 14pt).
    /// Constant past 14pt so steady 120Hz scrolling triggers zero SwiftUI view body re-evaluations.
    @State private var topFadeBucket: UInt8 = 0
    /// Non-observable mutable scroll/pagination bookkeeping so 120Hz scroll events never invalidate SwiftUI body.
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
        let resolved = feedState.resolved(for: detail)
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
                            disclose: disclose,
                            onOpenThread: rowOpenThread,
                            onOpenTurnDiff: openTurnDiff,
                            onOpenArtifact: openArtifact,
                            onLoadDeferredWork: { runID in
                                loadDeferredWorkPreservingAnchor(runID: runID, proxy: proxy, anchorRowID: row.id)
                            }
                        )
                        .id(row.id)
                    }
                }
                .scrollTargetLayout()
                .padding(GoatTokens.Layout.screenHorizontalPadding)
            }
            // RN hides the list until it has landed at the end, so the reader never sees it jump (`ThreadFeed.tsx:407,767`).
            .opacity(endFollow.isSettling && !staticRendering ? 0 : 1)
            .defaultScrollAnchor(.bottom, for: .initialOffset)
            .defaultScrollAnchor(.bottom, for: .alignment)
            // Opening or closing a row keeps the toggled row in place (`useThreadFeedDisclosureMotion.ts:96-141`);
            // otherwise a growing reply stays pinned to the bottom.
            .defaultScrollAnchor(disclosureSettling ? .top : .bottom, for: .sizeChanges)
            // RN's feed never dismisses the keyboard on scroll (`keyboardDismissMode="none"`, `ThreadFeed.tsx:844-845`, U3-32).
            .scrollDismissesKeyboard(.never)
            .modifier(ThreadFeedTopEdgeEffectModifier())
            // Soft top-edge canvas fade prevents scrolled text from appearing razor-sliced mid-glyph under the glass header (`IMG_3496`).
            .overlay(alignment: .top) {
                ThreadFeedTopEdgeFadeOverlay(
                    canvas: ThreadRNFeedStyle.threadCanvas(for: palette).color,
                    topScrolledOffset: ThreadFeedCoarseScrollState.fadeOffset(forBucket: topFadeBucket)
                )
            }
            .onScrollGeometryChange(for: ThreadFeedCoarseScrollState.self) { geometry in
                ThreadFeedCoarseScrollState.from(
                    ThreadFeedScrollMetrics.measure(
                        offsetY: geometry.contentOffset.y, containerHeight: geometry.containerSize.height,
                        contentHeight: geometry.contentSize.height,
                        insetTop: geometry.contentInsets.top, insetBottom: geometry.contentInsets.bottom
                    )
                )
            } action: { old, new in
                scrollTracker.lastState = new
                if new.topFadeBucket != topFadeBucket {
                    topFadeBucket = new.topFadeBucket
                }
                // A feed that fits is at its end.
                endFollow.geometryChanged(nearBottom: new.nearBottom || new.contentFits, userScrolling: scrollTracker.userScrolling)
                syncFeedEnd()
                // Scroll-up pagination: when the reader scrolls near the top edge, automatically fetch earlier pages
                // while holding the currently topmost row anchored in place (`IMG_3499`), gated by single-flight + cooldown.
                if !staticRendering,
                   !endFollow.isSettling,
                   !endFollow.isFollowing,
                   new.nearTop,
                   !new.contentFits,
                   viewModel.hasMoreHistory,
                   !viewModel.isLoadingOlderHistory,
                   scrollTracker.canStartOlderHistoryLoad(now: Date()),
                   viewModel.olderHistoryError == nil
                {
                    loadOlderHistoryPreservingAnchor(proxy: proxy, anchorRowID: rows.first?.id)
                }
                guard new.roundedContentHeight != old.roundedContentHeight || new.roundedViewportHeight != old.roundedViewportHeight else { return }
                // Rows arrived or grew (a second load step, a streamed reply, measured heights): stay at the end while following.
                if endFollow.shouldScrollToEnd(nearBottom: new.nearBottom, disclosing: disclosureSettling), let lastRowID {
                    proxy.scrollTo(lastRowID, anchor: .bottom)
                }
                if endFollow.isSettling { scheduleLandingSettle() }
            }
            .onScrollPhaseChange { _, phase in
                viewModel.updateScrollDragging(phase == .interacting)
                scrollTracker.userScrolling = phase == .interacting || phase == .decelerating
                if phase == .interacting {
                    endFollow.userScrollBegan()
                    scrollTracker.landingTask?.cancel()
                }
            }
            // The list opened or first filled: land at its newest row (RN `initialScrollAtEnd`; the list key is the thread plus
            // empty or filled, `ThreadFeed.tsx:381`).
            .onChange(of: ThreadFeedEndFollow.landingKey(threadID: viewModel.threadID, hasRows: !rows.isEmpty), initial: true) { _, key in
                guard endFollow.begin(key: key) else { return }
                scrollTracker.landingStartedAt = Date()
                viewModel.markJumpedToBottom()
                if let lastRowID { proxy.scrollTo(lastRowID, anchor: .bottom) }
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
                    endFollow.revealed()
                    syncFeedEnd()
                    proxy.scrollTo(rowID, anchor: .bottom)
                    return
                }
                let toEnd = endFollow.screenMoved(
                    to: rowID, jumped: jumped, tailRowIDs: rows.suffix(3).map(\.id), contentFits: scrollTracker.lastState?.contentFits ?? false
                )
                syncFeedEnd()
                let targetID = (toEnd ? lastRowID : nil) ?? rowID
                proxy.scrollTo(targetID, anchor: .bottom)
            }
            // A jump that wrote the same target as before changes no scroll target; act on the jump alone, after the target
            // handler above has had its turn.
            .onChange(of: viewModel.scrollState.latestJumps) { _, _ in
                Task { @MainActor in
                    let jumps = viewModel.scrollState.latestJumps
                    guard jumps != scrollTracker.handledJumps else { return }
                    scrollTracker.handledJumps = jumps
                    endFollow.jumpedToEnd()
                    syncFeedEnd()
                    if let lastRowID = feedState.rows(for: resolved).last?.id { proxy.scrollTo(lastRowID, anchor: .bottom) }
                }
            }
            // Find in thread / history search revealed a match: stay on it even if `scrolledRowID` already held the
            // same row ID (e.g. re-revealing after scrolling away) or while the scroll view is still decelerating.
            .onChange(of: viewModel.scrollState.findReveals) { _, _ in
                Task { @MainActor in
                    let reveals = viewModel.scrollState.findReveals
                    guard scrollTracker.consumeFindReveal(reveals) else { return }
                    endFollow.revealed()
                    syncFeedEnd()
                    if let targetID = scrolledRowID {
                        proxy.scrollTo(targetID, anchor: .bottom)
                    }
                }
            }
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
        .environment(\.threadMcpAppFeed, detail.feed)
        .environment(\.threadMcpAppFeedGeneration, viewModel.feedUpdateGeneration)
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
        endFollow.disclosed()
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
            scrollTracker.settleTask?.cancel()
            scrollTracker.settleTask = Task { @MainActor in
                try? await Task.sleep(for: .milliseconds(360))
                guard !Task.isCancelled else { return }
                disclosureSettling = false
            }
        }
    }

    /// Loads omitted intermediate lines for a deferred folded turn (`foldedTurns` `fromSeq..=toSeq`),
    /// falling back to older-history pagination only when no targeted digest range exists.
    private func loadDeferredWorkPreservingAnchor(runID: String, proxy: ScrollViewProxy, anchorRowID: String?) {
        guard scrollTracker.beginOlderHistoryLoad(), !viewModel.isLoadingOlderHistory else { return }
        disclosureSettling = true
        scrollTracker.settleTask?.cancel()
        endFollow.disclosed()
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
            scrollTracker.settleTask?.cancel()
            scrollTracker.settleTask = Task { @MainActor in
                try? await Task.sleep(for: .milliseconds(360))
                guard !Task.isCancelled else { return }
                disclosureSettling = false
            }
        }
    }

    /// Holds the toggled row in place while the opened or closed rows lay out (RN pauses end-following for
    /// the disclosure, `thread-feed/useThreadFeedDisclosureMotion.ts:96-141`).
    private func disclose(_ change: () -> Void) {
        disclosureSettling = true
        endFollow.disclosed()
        syncFeedEnd()
        change()
        scrollTracker.settleTask?.cancel()
        scrollTracker.settleTask = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(360))
            guard !Task.isCancelled else { return }
            disclosureSettling = false
        }
    }

    /// Latest reads the measured distance from the end, the fit of the content and the follow state together.
    private func syncFeedEnd() {
        viewModel.updateFeedEnd(
            contentFits: scrollTracker.lastState?.contentFits ?? false,
            nearEnd: scrollTracker.lastState?.nearBottom ?? false,
            following: endFollow.isFollowing
        )
    }

    /// Reveals the landed feed once its rows hold still for a moment, and at the latest half a second after landing began
    /// (RN reveals when the list settles, with a 500 ms fallback, `ThreadFeed.tsx:871-890`).
    private func scheduleLandingSettle() {
        scrollTracker.landingTask?.cancel()
        let elapsed = scrollTracker.landingStartedAt.map { Date().timeIntervalSince($0) } ?? 0
        let wait = max(0, min(0.15, 0.5 - elapsed))
        scrollTracker.landingTask = Task { @MainActor in
            try? await Task.sleep(for: .seconds(wait))
            guard !Task.isCancelled else { return }
            endFollow.settled()
        }
    }
}

private struct ThreadFeedTopEdgeEffectModifier: ViewModifier {
    func body(content: Content) -> some View {
        #if os(iOS)
        if #available(iOS 26.0, *) {
            content.scrollEdgeEffectHidden(true, for: .top)
        } else {
            content
        }
        #else
        content
        #endif
    }
}

/// Quiet top-edge gradient fade that softens scrolled prose before the top clip boundary beneath the glass header.
struct ThreadFeedTopEdgeFadeOverlay: View {
    nonisolated static let fadeHeight: CGFloat = 14
    let canvas: Color
    let topScrolledOffset: CGFloat

    static func opacity(for topScrolledOffset: CGFloat) -> Double {
        min(1, max(0, Double(topScrolledOffset) / Double(fadeHeight)))
    }

    var body: some View {
        let alpha = Self.opacity(for: topScrolledOffset)
        if alpha > 0.001 {
            LinearGradient(
                colors: [canvas, canvas.opacity(0)],
                startPoint: .top,
                endPoint: .bottom
            )
            .frame(height: Self.fadeHeight)
            .opacity(alpha)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
        }
    }
}

/// Top-of-feed older history indicator / manual fallback trigger matching RN's scroll-up history pagination.
private struct ThreadFeedOlderHistoryHeader: View {
    @Environment(\.goatPalette) private var palette
    let isLoading: Bool
    let errorMessage: String?
    let onLoadEarlier: () -> Void

    var body: some View {
        HStack {
            Spacer(minLength: 0)
            if isLoading {
                HStack(spacing: 8) {
                    ProgressView()
                        .controlSize(.small)
                    Text("Loading earlier messages…")
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .padding(.vertical, 10)
            } else if errorMessage != nil {
                Button(action: onLoadEarlier) {
                    Text("Couldn't load earlier messages · Tap to retry")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.danger.color)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 8)
                }
                .buttonStyle(.plain)
            } else {
                Button(action: onLoadEarlier) {
                    Text("Load earlier messages")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 8)
                }
                .buttonStyle(.plain)
            }
            Spacer(minLength: 0)
        }
        .padding(.bottom, 6)
    }
}

/// Coarse equatable scroll state observed by `.onScrollGeometryChange`: strips continuous per-frame
/// pixel offsets so steady 120Hz scrolling fires ZERO SwiftUI body updates.
struct ThreadFeedCoarseScrollState: Equatable {
    let nearBottom: Bool
    let nearTop: Bool
    let contentFits: Bool
    /// 0 = at top (alpha 0), 1 = within fade band (0..<14pt), 2 = scrolled past fade band (>= 14pt).
    let topFadeBucket: UInt8
    let roundedContentHeight: Int
    let roundedViewportHeight: Int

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
            roundedViewportHeight: Int(metrics.viewportHeight.rounded())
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

    var lastState: ThreadFeedCoarseScrollState?
    var userScrolling = false
    var handledJumps = 0
    var handledFindReveals = 0
    var landingStartedAt: Date?
    var landingTask: Task<Void, Never>?
    var settleTask: Task<Void, Never>?
    private(set) var olderHistoryRequestInFlight = false
    private(set) var lastOlderHistoryCompletedAt: Date?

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
    let nearTop: Bool
    /// How many points the scroll view has scrolled past its resting top edge (drives the subtle top-edge fade).
    let topScrolledOffset: CGFloat
    /// The whole content shows between the insets: there is nothing below to go to.
    let contentFits: Bool
    let contentHeight: CGFloat
    let viewportHeight: CGFloat

    /// The distance from the end counts the bottom inset the feed scrolls under (the floating control band); within 48 pt is
    /// at the end. Within 80 pt of the top edge triggers scroll-up history pagination.
    static func measure(offsetY: CGFloat, containerHeight: CGFloat, contentHeight: CGFloat, insetTop: CGFloat, insetBottom: CGFloat) -> Self {
        let distanceFromBottom = contentHeight + insetBottom - (offsetY + containerHeight)
        let topOffset = max(0, offsetY + insetTop)
        return ThreadFeedScrollMetrics(
            nearBottom: distanceFromBottom <= 48,
            nearTop: topOffset <= 80,
            topScrolledOffset: topOffset,
            contentFits: containerHeight > 0 && contentHeight + insetTop + insetBottom <= containerHeight + 0.5,
            contentHeight: contentHeight,
            viewportHeight: containerHeight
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
        // RN selects the checkpoint's review section, then opens the review (ThreadFeed.tsx:159-170). A checkpoint without
        // its turn count names no section, so an earlier selection is cleared rather than reused.
        return { checkpoint in
            ThreadReviewSelection.shared.select(sectionID: checkpoint.turnCount.map { "turn:\($0)" }, for: thread)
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

/// One feed row (RN `renderFeedEntry`, `features/threads/thread-feed/renderFeedEntry.tsx:34-345`).
public struct ThreadFeedRowView: View {
    @Environment(\.goatOpenFeedFile) private var openFeedFile
    public let row: ThreadFeedRow
    @Bindable public var viewModel: ThreadDetailViewModel
    public let disclose: (() -> Void) -> Void
    public let onOpenThread: ((String) -> Void)?
    public let onOpenTurnDiff: ((ThreadFeedCheckpoint) -> Void)?
    public let onOpenArtifact: ((GoatTurnArtifactItem) -> Void)?
    public let onLoadDeferredWork: ((String) -> Void)?

    public init(
        row: ThreadFeedRow,
        viewModel: ThreadDetailViewModel,
        disclose: @escaping (() -> Void) -> Void,
        onOpenThread: ((String) -> Void)?,
        onOpenTurnDiff: ((ThreadFeedCheckpoint) -> Void)?,
        onOpenArtifact: ((GoatTurnArtifactItem) -> Void)? = nil,
        onLoadDeferredWork: ((String) -> Void)? = nil
    ) {
        self.row = row
        self.viewModel = viewModel
        self.disclose = disclose
        self.onOpenThread = onOpenThread
        self.onOpenTurnDiff = onOpenTurnDiff
        self.onOpenArtifact = onOpenArtifact
        self.onLoadDeferredWork = onLoadDeferredWork
    }

    private var feedState: ThreadFeedState { viewModel.feedState }

    public var body: some View {
        switch row {
        case .message(let model):
            messageRow(model)
        case .runFold(let model):
            ThreadRunFoldRowView(
                model: model,
                onToggle: {
                    let willExpand = !model.isExpanded
                    disclose { feedState.toggleRunFold(model.runID) }
                    if willExpand, model.loadsDeferredWork {
                        onLoadDeferredWork?(model.runID)
                    }
                },
                onOpenTurnDiff: onOpenTurnDiff
            )
        case .workToggle(let model):
            ThreadWorkToggleRowView(
                model: model,
                onToggle: { disclose { feedState.toggleWorkGroup(model.groupID) } },
                onOpenTurnDiff: onOpenTurnDiff
            )
            .padding(.bottom, model.continuesWorkLog ? 0 : ThreadWorkLogMetrics.blockBottomMargin)
        case .workLog(let model):
            workLog(model)
                .padding(.bottom, model.continuesWorkLog ? 0 : ThreadWorkLogMetrics.blockBottomMargin)
        case .subagents(let model):
            ThreadSubagentGroupView(
                model: model,
                isExpanded: feedState.isRowExpanded(model.id),
                onToggle: { disclose { feedState.toggleWorkRow(model.id, standInGroupID: nil) } },
                onOpenThread: onOpenThread
            )
        case .thinking(_, let label):
            ThreadThinkingRowView(label: label)
        case .item(let item):
            ThreadFeedRetainedItemView(item: item)
        }
    }

    @ViewBuilder
    private func workLog(_ model: ThreadWorkLogRowsModel) -> some View {
        // RN `ThreadWorkLog` (`thread-work-log.tsx:582-598`): an expanded reasoning-only group renders
        // its indented reasoning markdown directly under the "Thought" toggle instead of nesting a
        // second collapsed reasoning row.
        if model.isGroupDetail, !model.rows.isEmpty, model.rows.allSatisfy({ $0.activity.kind == .reasoning }) {
            ThreadFeedScrollBox(maxHeight: ThreadWorkLogMetrics.reasoningGroupMaxHeight) {
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(model.rows) { row in
                        if let detail = row.activity.detail,
                           !detail.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                            ThreadMarkdownRendererView(
                                blocks: MarkdownBlockParser.parseCached(detail),
                                isMutedProse: true,
                                trailingFenceOpen: (row.activity.isStreaming || row.activity.lifecycle == .inProgress)
                                    && ThreadRichFenceRoute.endsInsideOpenFence(detail)
                            )
                            .environment(\.genUiHost, GenUiHostActions(openFile: openFeedFile))
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.trailing, 8)
            }
            .padding(.leading, ThreadWorkLogMetrics.detailIndent)
            .padding(.vertical, 4)
        } else if model.isGroupDetail {
            ThreadWorkGroupDetailList(
                groupID: model.id,
                initialOffset: feedState.groupScrollOffsets[model.id] ?? 0,
                onSaveOffset: { feedState.groupScrollOffsets[model.id] = $0 }
            ) {
                ForEach(model.rows) { activityRow($0) }
            }
        } else {
            VStack(alignment: .leading, spacing: ThreadWorkLogMetrics.rowGap) {
                ForEach(model.rows) { activityRow($0) }
            }
        }
    }

    private func activityRow(_ row: ThreadWorkActivityRow) -> some View {
        ThreadWorkActivityRowView(
            row: row,
            isExpanded: feedState.isRowExpanded(row.id),
            isCopied: feedState.copiedRowID == row.id,
            onToggle: { disclose { feedState.toggleWorkRow(row.id, standInGroupID: row.standInGroupID) } },
            onCopied: { feedState.markCopied(row.id) },
            onOpenThread: onOpenThread
        )
    }

    private func forkAction(for model: ThreadFeedMessageRow) -> (@MainActor @Sendable () -> Void)? {
        let message = model.message.item
        guard message.role == .assistant,
              !message.isStreaming,
              model.showsAssistantMeta,
              let runID = model.message.runID,
              !runID.isEmpty,
              viewModel.canForkThread else { return nil }
        let vm = viewModel
        return {
            Task { @MainActor in
                await vm.forkThread(runID: runID)
            }
        }
    }

    private func editQueuedAction(for message: ThreadMessageItem) -> (@MainActor @Sendable () -> Void)? {
        guard case .queued(let entry) = message.localTime,
              entry.status != .sending,
              !viewModel.inFlightOutboxIDs.contains(entry.id) else { return nil }
        let vm = viewModel
        return {
            vm.beginEditingQueuedMessage(entry)
        }
    }

    private func cancelQueuedAction(for message: ThreadMessageItem) -> (@MainActor @Sendable () -> Void)? {
        guard case .queued(let entry) = message.localTime else { return nil }
        let vm = viewModel
        let entryID = entry.id
        return {
            Task { @MainActor in
                await vm.cancelOutboxEntry(id: entryID)
            }
        }
    }

    @ViewBuilder
    private func messageRow(_ model: ThreadFeedMessageRow) -> some View {
        let message = model.message.item
        let askDecisionID = message.askRequest?.decisionID ?? message.id
        let isForkBusy = model.message.runID != nil && viewModel.forkingRunID == model.message.runID
        VStack(alignment: .leading, spacing: 0) {
            ThreadMessageCardView(
                message: message,
                streamingTail: message.isStreaming ? viewModel.streamingTail : nil,
                askDraftText: Binding(
                    get: { viewModel.inlineAskDrafts[askDecisionID] ?? "" },
                    set: { viewModel.inlineAskDrafts[askDecisionID] = $0 }
                ),
                showsAssistantMeta: model.showsAssistantMeta,
                canReadResponse: model.canReadResponse,
                onResolveApproval: { decisionID, action in
                    Task { await viewModel.resolveInlineApproval(decisionID: decisionID, action: action) }
                },
                onAnswerAsk: { decisionID, answer in
                    Task { await viewModel.answerInlineAsk(decisionID: decisionID, answer: answer) }
                },
                onRetryQueued: { outboxID in
                    Task { await viewModel.retryOutboxEntry(id: outboxID) }
                }
            )
            .equatable()
            .environment(\.threadMessageForkAction, forkAction(for: model))
            .environment(\.threadMessageForkBusy, isForkBusy)
            .environment(\.threadMessageEditQueuedAction, editQueuedAction(for: message))
            .environment(\.threadMessageCancelQueuedAction, cancelQueuedAction(for: message))
            // Role-qualified identity prevents LazyVStack from reusing trailing user-bubble layout state
            // for a leading assistant/system message (or vice versa) during scroll recycling.
            .id("\(message.id)::\(message.role.rawValue)")
            if model.showsAssistantMeta, let checkpoint = model.checkpoint {
                ThreadTurnDiffStatView(checkpoint: checkpoint, onOpen: onOpenTurnDiff)
            }
            if model.showsAssistantMeta, !model.artifacts.isEmpty, let onOpenArtifact {
                // RN mounts the turn's artifact chips under its last reply (`renderMessageEntry.tsx:691`).
                TurnArtifactCardsStackView(
                    items: model.artifacts.map { ref in
                        GoatTurnArtifactItem(
                            id: ref.id,
                            artifactId: ref.artifactID,
                            title: ref.title,
                            version: ref.version,
                            threadId: viewModel.threadID,
                            pendingSourceItemId: ref.pendingSourceItemID
                        )
                    },
                    threadId: viewModel.threadID,
                    resolveOutput: { [client = viewModel.client, threadID = viewModel.threadID] itemID in
                        try? await client.loadKeptItemOutput(threadID: threadID, itemID: itemID)
                    },
                    onOpen: onOpenArtifact
                )
            }
        }
        .padding(.top, message.role == .user ? 8 : 0)
        .padding(.bottom, message.role == .user || model.showsAssistantMeta ? 20 : 4)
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
