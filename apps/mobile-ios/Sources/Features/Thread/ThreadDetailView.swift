import SwiftUI

/// 120Hz bottom-anchored Thread Detail surface using `ScrollView` + `LazyVStack` +
/// `.defaultScrollAnchor(.bottom)` + `.scrollPosition(id:anchor:.bottom)` +
/// `.onScrollGeometryChange` + `.onScrollPhaseChange` (zero `List`, zero `scaleY: -1`).
public struct ThreadDetailView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.threadHeaderLayout) private var headerLayoutOverride
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    #if os(iOS)
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    #endif
    @Bindable public var viewModel: ThreadDetailViewModel
    @State private var chrome: ThreadChromeViewModel
    @State private var scrolledMessageID: String?
    @State private var windowMetrics: ThreadWindowMetrics?
    private let destinations: ThreadChromeDestinations

    /// `destinations` come from the shell's navigator; a destination left nil hides its control.
    /// `boardService` makes the thread's Board reachable from Thread actions.
    public init(
        viewModel: ThreadDetailViewModel,
        destinations: ThreadChromeDestinations = .none,
        boardService: (any ThreadBoardServiceProtocol)? = nil
    ) {
        self.viewModel = viewModel
        self.destinations = destinations
        _chrome = State(initialValue: ThreadChromeViewModel(
            threadID: viewModel.threadID,
            client: viewModel.client,
            boardService: boardService
        ))
    }

    public var body: some View {
        ThreadComposerColumn {
            ZStack(alignment: .bottomTrailing) {
                feedBody
                    // RN handleFeedTouchStart/End (ThreadDetailScreen.tsx:1393-1405): a tap on the feed, not a scroll,
                    // closes the keyboard; links and buttons in the feed still get their tap.
                    .simultaneousGesture(TapGesture().onEnded { viewModel.requestKeyboardDismissal() })

                if !viewModel.scrollState.isPinnedToBottom && !viewModel.messages.isEmpty {
                    JumpToBottomPill(unreadCount: viewModel.scrollState.unreadWhileDetachedCount) {
                        scrolledMessageID = viewModel.messages.last?.id
                        viewModel.markJumpedToBottom()
                    }
                    .padding(.trailing, GoatTokens.Layout.screenHorizontalPadding)
                    .padding(.bottom, 12)
                }
            }
            .overlay(alignment: .top) {
                findBar
            }
        } pending: {
            // Pending approvals and questions hook (lane s7 owns ThreadPendingRequestsView). Queued messages are in the
            // feed (ThreadQueuedMessages), so many long ones never take this capped slot from the feed.
            ThreadPendingRequestsView(viewModel: viewModel)
        } composer: {
            // Composer hooks (P8B1-03, P8B1-11). Media Studio comes from the composer's own navigator read (#6652);
            // Status, Fork and Clear stay nil until their screens and client calls exist, which hides their rows.
            ThreadComposerBarView(
                viewModel: viewModel,
                onOpenBoard: composerBoardOpener,
                onOpenSideChat: sideChatOpener
            ) {
                // RN ThreadDetailScreen.tsx:1319-1333: follow the end, close the keyboard, then scroll on the next turn so
                // the scroll does not freeze the keyboard inset.
                viewModel.markJumpedToBottom()
                viewModel.requestKeyboardDismissal()
                Task { @MainActor in
                    await Task.yield()
                    scrolledMessageID = viewModel.messages.last?.id
                }
            }
        }
        .onChange(of: viewModel.keyboardDismissRequests) { _, _ in
            (navigator?.effects ?? .platformDefault).dismissKeyboard()
        }
        .background(ThreadRNFeedStyle.threadCanvas(for: palette).color.ignoresSafeArea())
        .navigationTitle(navigationTitle)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .modifier(ThreadNavigationSubtitle(subtitle: navigationSubtitle))
        .toolbar { headerToolbar }
        #if os(iOS)
        .navigationBarBackButtonHidden(headerLayout.usesSplitView)
        .background { ThreadWindowMetricsReader(metrics: $windowMetrics) }
        #endif
        .alert(
            chrome.alert?.title ?? "",
            isPresented: Binding(get: { chrome.alert != nil }, set: { if !$0 { chrome.alert = nil } }),
            presenting: chrome.alert
        ) { _ in
            Button("OK", role: .cancel) {}
        } message: { alert in
            Text(alert.message)
        }
        // RN `confirmTerminalClose`: one destructive confirmation naming every terminal it closes.
        .alert(
            chrome.pendingTerminalClose?.title ?? "",
            isPresented: Binding(get: { chrome.pendingTerminalClose != nil }, set: { if !$0 { chrome.cancelTerminalClose() } }),
            presenting: chrome.pendingTerminalClose
        ) { request in
            // The alert's dismissal clears the pending request before this task runs, so it carries the request.
            Button("Confirm", role: .destructive) { Task { await chrome.confirmTerminalClose(request) } }
            Button("Cancel", role: .cancel) { chrome.cancelTerminalClose() }
        } message: { request in
            Text(request.message)
        }
        .sheet(isPresented: localModelPickerPresented) {
            ComposerModelPickerSheet(
                models: viewModel.availableModels,
                currentConfig: viewModel.composerConfig
            ) { updated in
                Task { await viewModel.updateComposerConfiguration(updated) }
            }
            .environment(\.goatPalette, palette)
        }
        .onChange(of: viewModel.isModelPickerPresented) { _, presented in
            if presented, !ComposerPickerNavigation.usesLocalSheetFallback(navigator: navigator) {
                ComposerPickerNavigation.open(for: viewModel, navigator: navigator)
            }
        }
        .sheet(isPresented: boardPresented) {
            if let board = chrome.boardViewModel {
                ThreadBoardSheet(viewModel: board, window: windowMetrics) { chrome.closeBoard() }
                    .environment(\.goatPalette, palette)
            }
        }
        .onChange(of: viewModel.messages) { _, messages in
            chrome.updateFindEntries(messages)
        }
        .task(id: viewModel.loadTaskKey) {
            await viewModel.load()
            scrolledMessageID = viewModel.messages.last?.id
            viewModel.markJumpedToBottom()
        }
        .task(id: viewModel.threadID) {
            await chrome.load()
        }
    }

    private var localModelPickerPresented: Binding<Bool> {
        Binding(
            get: {
                viewModel.isModelPickerPresented
                    && ComposerPickerNavigation.usesLocalSheetFallback(navigator: navigator)
            },
            set: { viewModel.isModelPickerPresented = $0 }
        )
    }

    private var boardPresented: Binding<Bool> {
        Binding(
            get: { chrome.boardViewModel != nil },
            set: { presented in if !presented { chrome.closeBoard() } }
        )
    }

    /// The shell's destinations for this thread's project (View PR needs it, RN `useOpenPullRequest`).
    private var resolvedDestinations: ThreadChromeDestinations {
        destinations.resolved(projectId: chrome.snapshot.projectId)
    }

    /// RN `onOpenBoard: board?.open` (`ThreadComposer.tsx:373`): /board exists only while the thread has a board.
    private var composerBoardOpener: (() -> Void)? {
        guard ThreadHeaderLogic.composerOpensBoard(
            snapshot: chrome.snapshot,
            available: chrome.available(with: resolvedDestinations)
        ) else { return nil }
        return { chrome.perform(.openBoard, destinations: resolvedDestinations, messages: viewModel.messages) }
    }

    /// RN opens the side chat a /side or /btw started (`useSideChatCommand.ts`, `useOpenLinkedThread.ts:21-34`).
    private var sideChatOpener: ((ThreadSummary) -> Void)? {
        destinations.openThread.map { open in { child in open(child.id) } }
    }

    private var navigationTitle: String {
        if case .loaded(let detail) = viewModel.loadState {
            return ThreadHeaderLogic.title(snapshot: chrome.snapshot, threadTitle: detail.summary.title)
        }
        return "Thread"
    }

    private var navigationSubtitle: String? {
        guard case .loaded(let detail) = viewModel.loadState else { return nil }
        return ThreadHeaderLogic.subtitle(
            snapshot: chrome.snapshot,
            projectName: detail.summary.projectName,
            machineName: detail.summary.machineName
        )
    }

    private var headerLayout: ThreadHeaderLayout {
        if let headerLayoutOverride { return headerLayoutOverride }
        #if os(iOS)
        return ThreadHeaderLayout.derive(
            isPad: UIDevice.current.userInterfaceIdiom == .pad,
            horizontalRegular: horizontalSizeClass == .regular,
            window: windowMetrics
        )
        #else
        return .phone
        #endif
    }

    @ToolbarContentBuilder
    private var headerToolbar: some ToolbarContent {
        let available = chrome.available(with: resolvedDestinations)
        let snapshot = chrome.snapshot
        let layout = headerLayout
        ThreadHeaderToolbar(
            items: ThreadHeaderLogic.items(snapshot: snapshot, layout: layout, available: available),
            gitEntries: ThreadGitMenuLogic.menuEntries(snapshot: snapshot, available: available),
            terminalEntries: ThreadHeaderLogic.terminalMenuEntries(snapshot: snapshot, available: available),
            threadActionEntries: ThreadHeaderLogic.threadActionEntries(snapshot: snapshot, layout: layout, available: available),
            tint: palette.foreground.color,
            showsNewTask: ThreadHeaderLogic.showsNewTask(snapshot: snapshot, layout: layout, available: available),
            onAction: { action in
                chrome.perform(action, destinations: resolvedDestinations, messages: viewModel.messages)
            }
        )
    }

    /// RN mounts the find bar over the top of the conversation (`ThreadDetailScreen.tsx:1543-1557`).
    @ViewBuilder
    private var findBar: some View {
        if let find = chrome.findViewModel {
            let available = chrome.available(with: resolvedDestinations)
            ConversationFindBarView(
                viewModel: find,
                placeholder: "Find in thread",
                onReveal: { match in scrolledMessageID = match.entryId },
                onSearchHistory: ThreadHeaderLogic.showsSearchHistory(snapshot: chrome.snapshot, available: available)
                    ? destinations.openHistorySearch
                    : nil,
                onClose: { chrome.closeFind() }
            )
            .padding(.horizontal, 12)
            .padding(.top, 8)
        }
    }

    @ViewBuilder
    private var feedBody: some View {
        switch viewModel.loadState {
        case .idle, .loading:
            // RN ThreadFeed.tsx:737-753.
            ThreadFeedPlaceholderView(title: ThreadFeedPlaceholderView.syncing.title, detail: ThreadFeedPlaceholderView.syncing.detail, loading: true)
        case .failed(let message):
            GoatErrorStateView(
                title: "Could not load thread",
                message: message,
                onRetry: { Task { await viewModel.load() } }
            )
        case .loaded(let loaded):
            // Queued outbox messages end the thread inside the feed (RN renderMessageEntry.tsx:550-585).
            let detail = viewModel.feedDetail ?? loaded
            // RN ThreadFeed.tsx:965-984: an empty, ready thread with no work running shows RN's placeholder.
            if let placeholder = ThreadFeedPlaceholderView.loadedContent(for: detail) {
                ThreadFeedPlaceholderView(title: placeholder.title, detail: placeholder.detail)
            } else {
                // Feed hook (lane s7 owns ThreadFeedScrollView).
                ThreadFeedScrollView(viewModel: viewModel, detail: detail, scrolledRowID: $scrolledMessageID)
            }
        }
    }
}

/// iOS 26 shows the RN glass header's subtitle line (`useThreadHeaderOptions.tsx:140`); earlier systems show none, as RN does.
private struct ThreadNavigationSubtitle: ViewModifier {
    let subtitle: String?

    func body(content: Content) -> some View {
        #if os(iOS)
        if #available(iOS 26.0, *), let subtitle {
            content.navigationSubtitle(subtitle)
        } else {
            content
        }
        #else
        content
        #endif
    }
}
