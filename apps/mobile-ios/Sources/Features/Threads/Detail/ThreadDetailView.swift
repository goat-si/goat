import SwiftUI

/// 120Hz bottom-anchored Thread Detail surface using `ScrollView` + `LazyVStack` +
/// `.defaultScrollAnchor(.bottom)` + `.scrollPosition(id:anchor:.bottom)` +
/// `.onScrollGeometryChange` + `.onScrollPhaseChange` (zero `List`, zero `scaleY: -1`).
public struct ThreadDetailView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.threadHeaderLayout) private var headerLayoutOverride
    @Environment(GoatNavigator.self) private var navigator: GoatNavigator?
    @Environment(\.openURL) private var openURL
    #if os(iOS)
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    #endif
    @Bindable public var viewModel: ThreadDetailViewModel
    @State private var chrome: ThreadChromeViewModel
    @State private var floating = ThreadFloatingControlModel()
    @State private var worktreeSetup = ThreadWorktreeSetupController()
    /// The open find bar's height with its top inset, kept above the band when the feed is short (P16N-02).
    @State private var findBarHeight: CGFloat = 0
    /// The composer's open '@' or '/' menu height (ComposerPopoverHeightKey).
    @State private var composerPopoverHeight: CGFloat = 0
    /// The floating capsule's measured height, which grows with Dynamic Type (P18B-06).
    @State private var floatingCapsuleHeight: CGFloat = ThreadFloatingControlLogic.controlHeight
    /// The feed's bottom and the composer's top in the column, whose gap is the pending card slot (P18B-07).
    @State private var feedBottom: CGFloat = 0
    @State private var composerTop: CGFloat = 0
    nonisolated private static let columnSpace = "threadComposerColumn"
    @State private var scrolledMessageID: String?
    @State private var windowMetrics: ThreadWindowMetrics?
    @State private var historySearchViewModel: HistorySearchViewModel?
    @State private var isSessionStatusSheetPresented = false
    @State private var confirmsDeleteSideChat = false
    @State private var showsSideChatsSheetFromMenu = false
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    private let destinations: ThreadChromeDestinations
    private let liveSurfaces: LiveSurfaceClients

    /// `destinations` come from the shell's navigator; a destination left nil hides its control.
    /// `boardService` makes the thread's Board reachable from Thread actions.
    /// `liveSurfaces` are the device and browser clients whose counts the floating control shows.
    public init(
        viewModel: ThreadDetailViewModel,
        destinations: ThreadChromeDestinations = .none,
        boardService: (any ThreadBoardServiceProtocol)? = nil,
        liveSurfaces: LiveSurfaceClients = .current
    ) {
        self.viewModel = viewModel
        self.destinations = destinations
        self.liveSurfaces = liveSurfaces
        _chrome = State(initialValue: ThreadChromeViewModel(
            threadID: viewModel.threadID,
            client: viewModel.client,
            boardService: boardService
        ))
    }

    /// A screen whose header model is supplied (tests open Find on it before it is shown).
    init(viewModel: ThreadDetailViewModel, destinations: ThreadChromeDestinations, chrome: ThreadChromeViewModel) {
        self.viewModel = viewModel
        self.destinations = destinations
        self.liveSurfaces = .current
        _chrome = State(initialValue: chrome)
    }

    private var isAttachmentHostOffline: Bool { SentAttachmentAccess.isOffline(viewModel.client, for: sentAttachmentThreadRef) }

    public var body: some View {
        ThreadComposerColumn(
            pendingTopReserve: bandReserve,
            pendingMaxHeight: ThreadPendingRequestsLayout.effectiveMaxHeight(
                hasSimultaneousCards: ThreadPendingRequestsLayout.hasSimultaneousCards(messages: viewModel.messages)
            )
        ) {
            feedBody
                .environment(\.goatActiveThreadRef, sentAttachmentThreadRef)
                .environment(\.sentAttachmentLoader, viewModel.sentAttachmentLoader(
                    host: SentAttachmentAccess.loader(viewModel.client, for: sentAttachmentThreadRef), isHostOffline: isAttachmentHostOffline
                ))
                .environment(\.sentAttachmentHostOffline, isAttachmentHostOffline)
                .environment(\.sentAttachmentConnection, viewModel.opening.liveSocketID)
                .environment(\.threadFeedAttachmentURL, viewModel.threadFeedAttachmentURLResolver())
                .environment(\.threadFeedAttachmentURLLoader, viewModel.makeThreadFeedAttachmentURLLoader())
                .environment(\.threadFeedAttachmentURLInvalidator, viewModel.makeThreadFeedAttachmentURLInvalidator())
                .environment(\.threadFeedAttachmentScope, viewModel.resolvedAttachmentCacheScope)
                .environment(\.threadDeliveryContext, deliveryContext)
                .environment(\.threadMessageBranchHost, viewModel)
                // RN handleFeedTouchStart/End and collapseComposer (ThreadDetailScreen.tsx:1368-1371, 1393-1425): a tap
                // on the feed, not a scroll, blurs the composer editor and nothing else, so Find and a card's field keep
                // their keyboard; links and buttons in the feed still get their tap. On iOS a UIKit recognizer, because
                // SwiftUI's tap does not fire over the feed's selectable text views (pass 11 P11T-04).
                #if canImport(UIKit)
                .background(ThreadFeedTapRecognizer { viewModel.requestComposerBlur() })
                #else
                .simultaneousGesture(TapGesture().onEnded { viewModel.requestComposerBlur() })
                #endif
                // RN floats the working control over the feed above the composer and insets the list by its
                // coverage (`ThreadDetailScreen.tsx:1603-1665`); the feed scrolls under the band.
                .safeAreaInset(edge: .bottom, spacing: 0) {
                    ThreadFloatingControlBand(
                        state: floatingState,
                        actions: floatingActions,
                        lift: ThreadFloatingControlLogic.popoverLift(
                            popoverHeight: composerPopoverHeight, composerHidden: viewModel.isComposerSlotHidden,
                            pendingSlotHeight: max(0, composerTop - feedBottom)
                        ),
                        onCapsuleHeight: { floatingCapsuleHeight = $0 },
                        capsuleHeight: floatingCapsuleHeight
                    )
                    .threadFeedTapExcluded()
                }
                .overlay { ThreadLiveBrowserFloatMount(viewModel: viewModel, clients: liveSurfaces, thread: floatingThread, isDraft: chrome.snapshot.isDraft) }
                .overlay(alignment: .top) {
                    findBar
                }
                .onGeometryChange(for: CGFloat.self) { $0.frame(in: .named(Self.columnSpace)).maxY } action: { feedBottom = $0 }
        } pending: {
            // Worktree setup progress/failure card (`B18-THR-01`).
            if let setupSnapshot = worktreeSetup.visibleSnapshot(for: currentLoadedDetail) {
                ThreadWorktreeSetupCardView(
                    snapshot: setupSnapshot,
                    turnStarted: currentLoadedDetail?.feed?.latestRun?.startedAt != nil,
                    detailsOpen: worktreeSetup.isSheetPresented,
                    isCancelling: worktreeSetup.isCancelling,
                    cancelErrorMessage: worktreeSetup.cancelErrorMessage,
                    onOpenDetails: { worktreeSetup.isSheetPresented = true },
                    onCancel: { Task { await worktreeSetup.cancelSetup(viewModel: viewModel) } }
                )
                .workingLocally(viewModel, cancelling: worktreeSetup, openThread: resolvedDestinations.openThread)
            }
            // Pending approvals, questions, secret requests, human handoffs, usage-limit recovery, and queue/revert strips.
            ThreadTurnNoticesView(viewModel: viewModel)
            ThreadRewoundBranchBannerView(viewModel: viewModel)
            ThreadHeldTurnStopBannerView(viewModel: viewModel)
            ThreadQueueStripView(viewModel: viewModel)
            ThreadDetailResendCardsContainerView(viewModel: viewModel)
            ThreadRequestCheckNotice(viewModel: viewModel)
            ThreadPendingRequestsView(viewModel: viewModel).opensChildThreads(sideChatOpener)
            if let tasks = ThreadTasksProgressSnapshot.latest(
                in: currentLoadedDetail?.feed, isBusy: viewModel.isStreamingActive, keepsListAcrossRuns: viewModel.resolvedThreadProviderDriver == "claudeAgent"
            ) {
                ThreadTasksProgressBannerView(snapshot: tasks)
            }
        } composer: {
            // Force stop and the one status pill (computer use with Emergency Stop, goal, agents, background work, tabs, devices)
            // sit outside the cards' capped scroll, so no card or keyboard can push a stop out of view.
            ThreadRunStopBannerView(viewModel: viewModel)
            ThreadStatusLineMount(
                viewModel: viewModel, floating: floating, thread: floatingThread, isDraft: chrome.snapshot.isDraft,
                destinations: resolvedDestinations, liveSurfaces: liveSurfaces,
                externalSideChatsPresented: $showsSideChatsSheetFromMenu
            )
            // A question alone takes input on its card. An approval keeps the feedback editor mounted and visible.
            // Composer hooks (P8B1-03, P8B1-11). Media Studio comes from the composer's own navigator read (#6652);
            // Status, Fork and Clear stay nil until their screens and client calls exist, which hides their rows.
            Group {
                if viewModel.turnControl.control.isProviderSubagent { providerSubagentBar } else {
                    ThreadComposerBarView(
                        viewModel: viewModel,
                        onOpenStatus: { isSessionStatusSheetPresented = true },
                        onOpenBoard: composerBoardOpener,
                        onFork: viewModel.canForkThread ? { Task { await viewModel.forkThread() } } : nil,
                        onClear: viewModel.canClearSession ? { Task { await viewModel.clearSession() } } : nil,
                        onOpenSideChat: sideChatOpener
                    ) {
                        // RN ThreadDetailScreen.tsx:1319-1333: follow the end, close the keyboard, then scroll on the next
                        // turn so the scroll does not freeze the keyboard inset.
                        viewModel.markJumpedToBottom()
                        viewModel.requestKeyboardDismissal()
                        Task { @MainActor in
                            await Task.yield()
                            scrolledMessageID = viewModel.branchVisibleMessages.last?.id
                        }
                    }
                }
            }
            .environment(\.threadOpenModel, viewModel)
            .threadComposerSlotHidden(viewModel.isComposerSlotHidden)
            .onChange(of: chrome.findViewModel != nil, initial: true) { _, isOpen in viewModel.isFindOpen = isOpen }
            .onChange(of: viewModel.isFindOpen) { _, isOpen in if !isOpen { chrome.closeFind() } }
            .onGeometryChange(for: CGFloat.self) { $0.frame(in: .named(Self.columnSpace)).minY } action: { composerTop = $0 }
            // A question that arrives while the composer is focused takes its keyboard away with it.
            .onChange(of: viewModel.isComposerSlotHidden) { _, hidden in
                if hidden { viewModel.requestComposerBlur() }
            }
        }
        .coordinateSpace(.named(Self.columnSpace))
        .threadAdaptiveChatColumn(usesSplitView: headerLayout.usesSplitView)
        .modifier(ThreadForgeLinksModifier(viewModel: viewModel, destinations: destinations, projectID: forgeProjectID))
        .onPreferenceChange(ComposerPopoverHeightKey.self) { composerPopoverHeight = $0 }
        // RN mounts the Git action toast on the screen, before and outside the thread's content, under the header
        // (ThreadRouteScreen.tsx:1220-1224). Over the column, not the feed: an overlay on the feed's scroll view
        // left its text and buttons out of the accessibility tree.
        .overlay(alignment: .top) {
            ThreadGitProgressOverlay(
                thread: gitActionThread,
                store: .shared,
                openChangeRequest: resolvedDestinations.openChangeRequest
            )
            .padding(.horizontal, 12)
            .padding(.top, 8)
            .accessibilitySortPriority(1)
        }
        // Limit taps from overflowing feed rows, pending cards and floating controls to the detail column.
        .contentShape(.interaction, Rectangle())
        .ownsKeyboard()
        .onChange(of: viewModel.keyboardDismissRequests) { _, _ in
            (navigator?.effects ?? .platformDefault).dismissKeyboard()
        }
        .background(ThreadRNFeedStyle.threadCanvas(for: palette).color.ignoresSafeArea().allowsHitTesting(false))
        .navigationTitle(usesCompactHeader ? "" : navigationTitle)
        #if os(iOS)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .modifier(ThreadNavigationSubtitle(subtitle: usesCompactHeader ? nil : navigationSubtitle))
        .toolbar { headerToolbar }
        #if os(iOS)
        .navigationBarBackButtonHidden(ThreadDetailBackPolicy.hidesBackButton(navigator: navigator, isSideChatScreen: isSideChatScreen, usesSplitView: headerLayout.usesSplitView))
        .background { ThreadWindowMetricsReader(metrics: $windowMetrics) }
        .modifier(ThreadMcpAppAlertHost())
        #endif
        .alert(
            ThreadSideChatCopy(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)).deleteConfirmTitle,
            isPresented: $confirmsDeleteSideChat
        ) {
            let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
            let copy = ThreadSideChatCopy(locale: effectiveLocale)
            Button(copy.deleteAction, role: .destructive) { resolvedDestinations.deleteSideChat?() }
            Button(GoatL10n.string(.actionCancel, locale: effectiveLocale), role: .cancel) {}
        } message: {
            Text(ThreadSideChatCopy(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)).deleteConfirmMessage(navigationTitle))
        }
        .alert(
            GoatL10n.sourceText("Could not stop background work", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
            isPresented: Binding(
                get: { floating.backgroundStopFailure != nil },
                set: { if !$0 { floating.backgroundStopFailure = nil } }
            )
        ) {
            Button(GoatL10n.sourceText("OK", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), role: .cancel) {}
        } message: {
            Text(floating.backgroundStopFailure ?? "")
        }
        .modifier(ThreadSessionActionsModifier(viewModel: viewModel, onOpenForked: sideChatOpener))
        .alert(
            chrome.alert?.title ?? "",
            isPresented: Binding(get: { chrome.alert != nil }, set: { if !$0 { chrome.alert = nil } }),
            presenting: chrome.alert
        ) { _ in
            Button(GoatL10n.sourceText("OK", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), role: .cancel) {}
        } message: { alert in
            Text(alert.message)
        }
        // RN `confirmTerminalClose`: one destructive confirmation naming every terminal it closes.
        .alert(
            chrome.pendingTerminalClose?.title ?? "",
            isPresented: Binding(get: { chrome.pendingTerminalClose != nil }, set: { if !$0 { chrome.cancelTerminalClose() } }),
            presenting: chrome.pendingTerminalClose
        ) { request in
            let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
            // The alert's dismissal clears the pending request before this task runs, so it carries the request.
            Button(GoatL10n.string(.actionConfirm, locale: effectiveLocale), role: .destructive) { Task { await chrome.confirmTerminalClose(request) } }
            Button(GoatL10n.string(.actionCancel, locale: effectiveLocale), role: .cancel) { chrome.cancelTerminalClose() }
        } message: { request in
            Text(request.message)
        }
        .sheet(isPresented: localModelPickerPresented) {
            ComposerModelPickerSheet(
                models: viewModel.availableModels,
                currentConfig: viewModel.composerConfig, favorites: .thread(viewModel),
                onModelPick: { viewModel.pickedModel($0) }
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
        .modifier(ThreadDetailLiveStateModifier(viewModel: viewModel))
        .modifier(AIDataConsentPrompt(scope: viewModel.aiDataFeedScope))
        .problemReports()
        .stopsReadingAloud(leaving: viewModel.threadID)
        .sheet(isPresented: $worktreeSetup.isSheetPresented) {
            if let snapshot = worktreeSetup.heldSnapshot {
                ThreadWorktreeSetupSheetView(
                    snapshot: snapshot,
                    isCancelling: worktreeSetup.isCancelling,
                    cancelErrorMessage: worktreeSetup.cancelErrorMessage,
                    onCancel: { Task { await worktreeSetup.cancelSetup(viewModel: viewModel) } },
                    onClose: { worktreeSetup.isSheetPresented = false }
                )
                .environment(\.goatPalette, palette)
            }
        }
        .sheet(isPresented: $isSessionStatusSheetPresented) {
            ThreadSessionStatusSheetView(viewModel: viewModel, chrome: chrome)
                .environment(\.goatPalette, palette)
        }
        .modifier(
            ThreadSlashAndStopLifecycleModifier(
                viewModel: viewModel,
                chrome: chrome,
                hasBoard: composerBoardOpener != nil,
                canOpenUsage: navigator?.canOpen(.settingsUsage) == true,
                navigator: navigator,
                isSessionStatusSheetPresented: $isSessionStatusSheetPresented
            )
        )
        .modifier(ThreadHistoryJumpModifier(viewModel: viewModel, chrome: chrome, scrolledMessageID: $scrolledMessageID, findBarHeight: findBarHeight))
        .modifier(ThreadQuoteRevealModifier(viewModel: viewModel, scrolledMessageID: $scrolledMessageID))
        .sheet(isPresented: historySearchPresented) {
            if let history = historySearchViewModel {
                HistorySearchSheetView(
                    viewModel: history,
                    onClose: { historySearchViewModel = nil },
                    onOpenHit: { hit, query in
                        historySearchViewModel = nil
                        openHistoryHit(hit, query: query)
                    }
                )
                .environment(\.goatPalette, palette)
            }
        }
        .onChange(of: viewModel.loadTaskKey, initial: true) { _, _ in
            worktreeSetup.sync(with: currentLoadedDetail, threadID: viewModel.threadID)
        }
        .onChange(of: viewModel.loadState) { _, _ in
            worktreeSetup.sync(with: currentLoadedDetail, threadID: viewModel.threadID)
        }
        .onChange(of: viewModel.branchVisibleMessages) { _, messages in
            chrome.updateFindEntries(messages)
        }
        .onChange(of: viewModel.loadState, initial: true) { _, state in
            chrome.sync(loadState: state)
        }
        .task(id: viewModel.loadTaskKey) {
            // Uncovering this screen (Back from Files, a file, a sheet's push) runs the task again. A loaded thread is not
            // loaded again: RN keeps the thread screen mounted under the pushed page and loads it once. The focus effects
            // refresh it in place on the return, so the feed keeps its rows and scroll position. Saved messages that no page
            // confirmed yet ask for that page again.
            if viewModel.isDetailLoaded, !viewModel.needsFirstPage { return }
            // Only the first messages jump to the end: the newest page may arrive while the reader is already scrolling.
            await viewModel.load {
                scrolledMessageID = viewModel.branchVisibleMessages.last?.id
                viewModel.markJumpedToBottom()
            }
        }
        .modifier(ThreadOpenEffects(viewModel: viewModel))
        // Shell hook (S1): visit, Pen active scope and return landing while the screen is focused (P14B-01, P14B-08).
        .threadScreenFocusEffects(viewModel: viewModel, isDraft: chrome.snapshot.isDraft)
        .modifier(ThreadChromeLoader(chrome: chrome, viewModel: viewModel, thread: gitActionThread))
        // Restarts once the loaded thread names its machine (RN reads agents for the resolved environment).
        .task(id: floatingTaskKey) {
            await floating.run(
                environmentID: viewModel.machineID ?? loadedMachineID,
                threadID: viewModel.threadID,
                client: viewModel.client,
                live: liveSurfaces
            )
        }
    }

    private var currentLoadedDetail: ThreadDetailSnapshot? {
        if case .loaded(let detail) = viewModel.loadState { return detail }
        return nil
    }

    private var loadedMachineID: String {
        currentLoadedDetail?.summary.machineID ?? ""
    }

    /// The thread the Git bridge records header actions under (`ThreadChromeDestinations.routed(thread:)`).
    private var gitActionThread: GoatThreadRef {
        destinations.gitFeedbackThread(resolvedMachineID: viewModel.machineID, threadID: viewModel.threadID)
    }

    private var floatingTaskKey: String {
        "\(viewModel.machineID ?? loadedMachineID)|\(viewModel.threadID)"
    }

    private var floatingState: FloatingControlState {
        var input = ThreadFloatingControlInput(floating: floating, entries: resolvedDestinations.floating, isDraft: chrome.snapshot.isDraft)
        // RN `contentPresentationKind === "ready"` means the thread detail loaded, with or without messages
        // (threadContentPresentation.ts:22-25); the background status uses the same rule.
        input.isReady = ThreadFloatingControlLogic.isBackgroundReady(viewModel.loadState)
        input.followsEnd = viewModel.scrollState.isPinnedToBottom
        // The tabs and devices are on the status line above the composer, so the band keeps only scroll-to-end.
        return ThreadFloatingControlLogic.bandState(input)
    }

    /// RN dismisses the keyboard before each segment opens its screen (`ThreadDetailScreen.tsx:330-361,1652-1664`).
    private var floatingActions: FloatingControlActions {
        let entries = resolvedDestinations.floating
        func open(_ action: (() -> Void)?) -> () -> Void {
            { viewModel.requestKeyboardDismissal(); action?() }
        }
        let machine = floatingThread.environmentId
        func onMachine(_ action: ((String) -> Void)?) -> (() -> Void)? { action.map { open in { open(machine) } } }
        return FloatingControlActions(
            openDevicePreview: open(onMachine(entries.openDevicePreview)),
            openBrowserPreview: open(onMachine(entries.openBrowserPreview)),
            openAgents: open(onMachine(entries.openAgents)),
            // Stop sits on the status line.
            stop: {},
            scrollToEnd: {
                // RN `handleScrollToEnd` plays a selection haptic (ThreadDetailScreen.tsx:1382-1383).
                GoatHaptics.shared.trigger(.selectionTick)
                scrolledMessageID = viewModel.branchVisibleMessages.last?.id
                viewModel.markJumpedToBottom()
            }
        )
    }

    private var providerSubagentBar: some View {
        let summary = currentLoadedDetail?.summary, entries = resolvedDestinations
        let parentID = summary?.parentThreadID ?? summary?.lineageParentThreadID
        return ProviderSubagentBar(
            modelLabel: viewModel.composerConfig.modelLabel, run: currentLoadedDetail?.feed?.latestRun, onOpenWork: floatingActions.openAgents,
            onOpenParent: parentID.flatMap { id in entries.openThread.map { open in { open(id, floatingThread.environmentId) } } }
        )
    }

    /// The band's room above a pending card (P16N-02), from the same state the band draws.
    private var bandReserve: CGFloat {
        ThreadFloatingControlLogic.pendingTopReserve(
            floatingState, hasStatus: false, findBarHeight: chrome.findViewModel == nil ? 0 : findBarHeight,
            capsuleHeight: floatingCapsuleHeight
        )
    }

    /// The thread the background work was read from: its machine and id.
    private var floatingThread: GoatThreadRef {
        GoatThreadRef(environmentId: viewModel.machineID ?? loadedMachineID, threadId: viewModel.threadID)
    }

    /// Normalized thread ref for sent attachment reads (`create_asset_url` + Pen HTTP `/api/assets/...`).
    /// Unwraps `goat2-remote:<nodeId>:<innerThreadId>` so `LiveGoatCoreClient.resolveSentMediaTarget`
    /// resolves the owning machine (direct paired or fleet-relayed with `machine: { nodeId, name }`),
    /// and aligns `environmentId` with the thread's host scope when scoped (`env::thr`).
    private var sentAttachmentThreadRef: GoatThreadRef {
        Self.resolvedSentAttachmentThreadRef(
            threadID: viewModel.threadID,
            machineID: viewModel.machineID,
            loadedMachineID: loadedMachineID
        )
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

    private var historySearchPresented: Binding<Bool> {
        Binding(
            get: { historySearchViewModel != nil },
            set: { presented in if !presented { historySearchViewModel = nil } }
        )
    }

    private func openBuiltInHistorySearch(initialQuery: String, searchClient: any ThreadHistorySearchClient) {
        let environmentID = floatingThread.environmentId
        let threadID = viewModel.threadID
        historySearchViewModel = HistorySearchViewModel(
            threadId: threadID,
            thisLabel: "This thread",
            initialQuery: initialQuery
        ) { query, scope in
            try await searchClient.searchThreadHistory(
                environmentID: environmentID.isEmpty ? nil : environmentID,
                threadID: threadID,
                query: query,
                scope: scope
            )
        }
    }

    private func openHistoryHit(_ hit: HistorySearchHit, query: String) {
        let currentRaw = HostScopedThreadID.rawThreadID(from: viewModel.threadID)
        let hitRaw = HostScopedThreadID.rawThreadID(from: hit.threadId)
        // `ThreadHistoryJumpModifier` on the hit's screen loads older history until the message is there.
        let jump = { (threadID: String) in
            if let messageID = hit.messageId { ThreadHistoryJump.shared.request(threadID: threadID, messageID: messageID, query: query) }
        }
        if hit.threadId == viewModel.threadID || (!currentRaw.isEmpty && hitRaw == currentRaw) {
            chrome.openFind(messages: viewModel.branchVisibleMessages)
            chrome.findViewModel?.open(initialQuery: query, startEntryID: hit.messageId)
            jump(viewModel.threadID)
            return
        }
        if let resolve = viewModel.resolveLinkedThread {
            switch resolve(hit.threadId, floatingThread.environmentId, viewModel.threadID) {
            case .resolved(let ref):
                jump(ref.threadId)
                resolvedDestinations.openThread?(ref.threadId, ref.environmentId)
            case .ambiguous:
                chrome.alert = ThreadChromeAlert(
                    title: GoatL10n.sourceText("Thread unavailable"),
                    message: GoatL10n.sourceText("More than one machine has a thread with this id.")
                )
            }
        } else {
            jump(hit.threadId)
            resolvedDestinations.openThread?(hit.threadId, floatingThread.environmentId)
        }
    }

    /// The shell's destinations for this thread's project (View PR needs it, RN `useOpenPullRequest`),
    /// enriched with live side-chat parent ID, error alerts, merge-back target, and built-in history search.
    private var resolvedDestinations: ThreadChromeDestinations {
        var resolved = destinations.resolved(
            projectId: forgeProjectID,
            openExternalURL: openChangeRequestOutsideApp
        )
        if let threadRef = destinations.gitActionsThread, let navigator {
            let sideChatEnv = threadRef.environmentId.isEmpty ? floatingThread.environmentId : threadRef.environmentId
            let sideChatRef = GoatThreadRef(environmentId: sideChatEnv, threadId: threadRef.threadId)
            let side = ThreadChromeDestinations.routedSideChatActions(
                through: navigator, thread: sideChatRef, client: viewModel.client,
                sideChatParentThreadID: chrome.sideChatParentThreadID,
                onAlert: { chrome.alert = $0 }
            )
            resolved.openSideChat = floating.sideChats.threads.isEmpty && !floating.sideChats.archivedThreads.isEmpty
                ? { showsSideChatsSheetFromMenu = true }
                : side.openSideChat
            resolved.newSideChat = chrome.snapshot.sideChat == .mainThread(canOpen: true) ? side.newSideChat : nil
            resolved.backToMainThread = side.backToMainThread
            resolved.archiveSideChat = side.archiveSideChat
            resolved.deleteSideChat = side.deleteSideChat
            if resolved.mergeBack == nil, let target = chrome.snapshot.mergeBackTarget {
                resolved.mergeBack = ThreadChromeDestinations.routedMergeBack(
                    through: navigator, thread: threadRef, client: viewModel.client, target: target
                )
            }
        }
        if resolved.openHistorySearch == nil, !chrome.snapshot.isRemoteMachineThread,
           let searchClient = ThreadHistorySearchClientResolver.resolve(viewModel.client) {
            resolved.openHistorySearch = { query in openBuiltInHistorySearch(initialQuery: query, searchClient: searchClient) }
        }
        return resolved
    }

    private var forgeProjectID: String? {
        ThreadHeaderLogic.pullRequestProjectID(snapshot: chrome.snapshot, threadProjectID: currentLoadedDetail?.summary.projectID ?? "")
    }

    /// View PR outside the app (RN `tryOpenWebLink`, `useOpenPullRequest.ts:31-36`); a URL the system refuses shows
    /// RN's alert (`ThreadGitControls.tsx:248-252`).
    private func openChangeRequestOutsideApp(_ url: URL) {
        let terms = chrome.snapshot.gitStatus?.terminology ?? .pullRequest
        openURL(url) { accepted in
            if !accepted { chrome.alert = .unableToOpenChangeRequest(terms) }
        }
    }

    /// RN `onOpenBoard: board?.open` (`ThreadComposer.tsx:373`): /board exists only while the thread has a board.
    private var composerBoardOpener: (() -> Void)? {
        guard ThreadHeaderLogic.composerOpensBoard(
            snapshot: chrome.snapshot,
            available: chrome.available(with: resolvedDestinations)
        ) else { return nil }
        return { chrome.perform(.openBoard, destinations: resolvedDestinations, messages: viewModel.messages) }
    }

    private var deliveryContext: ThreadDeliveryContext {
        ThreadDeliveryContext(
            resolveThread: viewModel.resolveNamedDeliveryThread,
            boardID: chrome.snapshot.board?.boardID,
            openBoard: composerBoardOpener
        )
    }

    /// RN opens the side chat a /side or /btw started (`useSideChatCommand.ts`, `useOpenLinkedThread.ts:21-34`).
    private var sideChatOpener: ((ThreadSummary) -> Void)? {
        let machine = floatingThread.environmentId
        let currentThreadID = viewModel.threadID
        let resolve = viewModel.resolveLinkedThread
        return destinations.openThread.map { open in
            { child in
                let targetMachine = child.machineID.isEmpty ? machine : child.machineID
                if let resolve {
                    if case .resolved(let ref) = resolve(child.id, targetMachine, currentThreadID) {
                        open(ref.threadId, ref.environmentId)
                    }
                } else {
                    open(child.id, targetMachine)
                }
            }
        }
    }

    private var navigationTitle: String {
        ThreadOpenPresentation.title(
            chrome: chrome.snapshot, detail: currentLoadedDetail, seed: viewModel.titleSeed, threadID: viewModel.threadID,
            firstPrompt: ThreadHeaderLogic.firstPrompt(in: viewModel.branchVisibleMessages),
            locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        )
    }

    private var navigationSubtitle: String? {
        var snapshot = chrome.snapshot
        snapshot.syncLabel = viewModel.syncLabel(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        let summary = currentLoadedDetail?.summary, seed = summary == nil ? viewModel.titleSeed : nil
        return ThreadHeaderLogic.subtitle(
            snapshot: snapshot,
            projectLabel: summary?.projectLabel ?? seed?.projectName,
            machineName: summary?.machineName ?? seed?.machineName ?? "",
            title: navigationTitle
        )
    }

    private var headerLayout: ThreadHeaderLayout {
        if let headerLayoutOverride { return headerLayoutOverride }
        #if os(iOS)
        return ThreadHeaderLayout.deriveWithFallback(isPad: UIDevice.current.userInterfaceIdiom == .pad, horizontalRegular: horizontalSizeClass == .regular, window: windowMetrics, usesColumns: navigator?.usesColumns ?? false)
        #else
        return .phone
        #endif
    }

    private var usesCompactHeader: Bool {
        #if os(iOS)
        if #available(iOS 26.0, *) { return !headerLayout.usesSplitView }
        #endif
        return false
    }

    private var isSideChatScreen: Bool {
        if case .sideChat = chrome.snapshot.sideChat { return true }
        return false
    }

    @ToolbarContentBuilder
    private var headerToolbar: some ToolbarContent {
        let available = headerActions
        let snapshot = chrome.snapshot
        let layout = headerLayout
        let items = ThreadHeaderLogic.items(snapshot: snapshot, layout: layout, available: available)
        let usableWidth = windowMetrics?.usableWidth ?? ThreadWindowMetrics.launchUsableWidth
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        #if os(iOS)
        if isSideChatScreen && !layout.usesSplitView {
            ToolbarItem(placement: .topBarLeading) {
                ThreadSideChatCollapseButton(
                    tint: palette.foreground.color,
                    label: ThreadSideChatCopy(locale: effectiveLocale).backToMain
                ) {
                    viewModel.flushDraft()
                    if let back = resolvedDestinations.backToMainThread {
                        back()
                    } else {
                        navigator?.goBack()
                    }
                }
            }
        }
        if #available(iOS 26.0, *), usesCompactHeader {
            let compactWidth = isSideChatScreen
                ? ThreadSideChatHeaderBudget.titleWidth(
                    usableWidth: usableWidth,
                    hasFinish: items.contains(.sideChatFinish),
                    hasOverflowMenu: items.contains(.threadActions),
                    isAccessibilitySize: dynamicTypeSize.isAccessibilitySize
                )
                : ThreadHeaderLayout.titleWidth(usableWidth: usableWidth, actions: items.count)
            ToolbarItem(placement: .topBarLeading) {
                ThreadCompactTitle(title: navigationTitle, subtitle: navigationSubtitle,
                    width: compactWidth,
                    autoReviewActive: snapshot.autoReviewActive)
            }
            .sharedBackgroundVisibility(.hidden)
        } else if snapshot.autoReviewActive {
            ToolbarItem(placement: .principal) {
                HStack(spacing: 6) {
                    Text(navigationTitle).font(.headline.bold()).lineLimit(1)
                    ThreadAutoReviewBadgeView(active: true)
                }
            }
        }
        #endif
        ThreadHeaderToolbar(
            items: items,
            gitEntries: ThreadGitMenuLogic.menuEntries(snapshot: snapshot, available: available),
            terminalEntries: ThreadHeaderLogic.terminalMenuEntries(snapshot: snapshot, available: available),
            threadActionEntries: ThreadHeaderLogic.threadActionEntries(
                snapshot: snapshot,
                layout: layout,
                available: available,
                locale: effectiveLocale
            ),
            tint: palette.foreground.color,
            showsNewTask: ThreadHeaderLogic.showsNewTask(snapshot: snapshot, layout: layout, available: available),
            usesSplitView: layout.usesSplitView,
            usableWidth: usableWidth,
            onAction: { action in
                if action == .deleteSideChat {
                    confirmsDeleteSideChat = true
                    return
                }
                chrome.perform(
                    action,
                    destinations: resolvedDestinations,
                    messages: viewModel.branchVisibleMessages,
                    threadTitle: navigationTitle
                )
            }
        )
    }

    private var headerActions: Set<ThreadChromeActionKind> {
        ThreadHeaderLogic.phoneAllowed(chrome.available(with: resolvedDestinations))
            .subtracting(liveSurfaces.browser == nil ? [.openBrowser] : [])
    }

    /// RN mounts the find bar over the top of the conversation (`ThreadDetailScreen.tsx:1543-1557`).
    @ViewBuilder
    private var findBar: some View {
        if let find = chrome.findViewModel {
            let resolved = resolvedDestinations
            let available = chrome.available(with: resolved)
            let searchHistoryAction: ((String) -> Void)? = if ThreadHeaderLogic.showsSearchHistory(snapshot: chrome.snapshot, available: available) {
                resolved.openHistorySearch
            } else {
                nil
            }
            ConversationFindBarView(
                viewModel: find,
                placeholder: FindL10n.findInThread(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)),
                olderHistory: ConversationFindOlderHistory(hasMore: viewModel.hasMoreHistory, isLoading: viewModel.isLoadingOlderHistory),
                // RN stops following the end for a find jump (ThreadFeed.tsx:430-433); the feed tells it apart by this count.
                onReveal: { match in scrolledMessageID = match.entryId; viewModel.markFindReveal(match) },
                onLoadOlder: { Task { _ = await viewModel.loadOlderHistory(limit: 500) } },
                onSearchHistory: searchHistoryAction,
                onClose: { chrome.closeFind() }
            )
            .threadFeedTapExcluded()
            .padding(.horizontal, 12)
            .padding(.top, 8)
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { findBarHeight = $0 }
        }
    }

    @ViewBuilder
    private var feedBody: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        switch viewModel.openPresentation(locale: effectiveLocale).body {
        case .skeleton(let caption):
            ThreadFeedNonScrollingContent {
                ThreadOpenSkeletonView(
                    caption: caption, label: ThreadOpenCopy(machine: nil, locale: effectiveLocale).announceLoading,
                    isImmediate: viewModel.opening.hasFailed
                )
            }
        case .failure(let failure):
            ThreadFeedNonScrollingContent {
                ThreadOpenFailureView(failure: failure, copy: ThreadOpenCopy(machine: viewModel.openMachineName, locale: effectiveLocale)) {
                    Task { await viewModel.refreshFromPull() }
                }
            }
        case .messages:
            if let loaded = currentLoadedDetail {
                // Queued outbox messages end the thread inside the feed (RN renderMessageEntry.tsx:550-585).
                let detail = viewModel.branchVisibleDetail(viewModel.feedDetail ?? loaded)
                if let placeholder = ThreadFeedPlaceholderView.loadedContent(for: detail) ?? ThreadFeedPlaceholderView.hiddenContent(
                    for: detail, rows: viewModel.feedState.rows(for: viewModel.feedState.resolved(for: detail, steerOrder: viewModel.turnControl.steerOrder))
                ) {
                    ThreadFeedNonScrollingContent { ThreadFeedPlaceholderView(title: placeholder.title, detail: placeholder.detail) }
                } else {
                    // Feed hook (lane s7 owns ThreadFeedScrollView).
                    ThreadFeedScrollView(viewModel: viewModel, detail: detail, scrolledRowID: $scrolledMessageID)
                        .findBar(height: chrome.findViewModel == nil ? 0 : findBarHeight)
                }
            }
        }
    }
}
