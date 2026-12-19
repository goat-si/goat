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
    @Bindable public var viewModel: ThreadDetailViewModel
    public let detail: ThreadDetailSnapshot
    @Binding public var scrolledRowID: String?
    public let onOpenThread: (@MainActor @Sendable (String) -> Void)?
    public let onOpenTurnDiff: ((ThreadFeedCheckpoint) -> Void)?
    public let onOpenArtifact: ((GoatTurnArtifactItem) -> Void)?
    @State private var disclosureSettling = false
    @State private var settleTask: Task<Void, Never>?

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

    /// A tapped thread link or child agent opens that thread (RN `useOpenLinkedThread`, U3-19).
    private var openThread: (@MainActor @Sendable (String) -> Void)? {
        ThreadFeedNavigation.openThread(caller: onOpenThread, navigator: navigator, environmentID: environmentID)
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
        let resolved = ThreadFeedSourceResolver.resolve(
            feed: detail.feed,
            messages: detail.messages,
            isStreamingActive: detail.isStreamingActive
        )
        let rows = feedState.rows(for: resolved)
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 0) {
                ForEach(rows) { row in
                    ThreadFeedRowView(
                        row: row,
                        viewModel: viewModel,
                        disclose: disclose,
                        onOpenThread: rowOpenThread,
                        onOpenTurnDiff: openTurnDiff,
                        onOpenArtifact: openArtifact
                    )
                    .id(row.id)
                }
            }
            .scrollTargetLayout()
            .padding(GoatTokens.Layout.screenHorizontalPadding)
        }
        .defaultScrollAnchor(.bottom, for: .initialOffset)
        .defaultScrollAnchor(.bottom, for: .alignment)
        // Opening or closing a row keeps the toggled row in place (`useThreadFeedDisclosureMotion.ts:96-141`);
        // otherwise a growing reply stays pinned to the bottom.
        .defaultScrollAnchor(disclosureSettling ? .top : .bottom, for: .sizeChanges)
        .scrollPosition(id: $scrolledRowID, anchor: .bottom)
        // RN's feed never dismisses the keyboard on scroll (`keyboardDismissMode="none"`, `ThreadFeed.tsx:844-845`, U3-32).
        .scrollDismissesKeyboard(.never)
        .onScrollGeometryChange(for: Bool.self) { geometry in
            let bottomOffset = geometry.contentOffset.y + geometry.containerSize.height
            return bottomOffset >= max(0, geometry.contentSize.height - 48)
        } action: { _, isNearBottom in
            viewModel.updateScrollPinnedToBottom(isNearBottom)
        }
        .onScrollPhaseChange { _, phase in
            viewModel.updateScrollDragging(phase == .interacting)
        }
        .onChange(of: detail.messages.last?.id) { _, lastID in
            if viewModel.scrollState.isPinnedToBottom, let lastID { scrolledRowID = lastID }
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
        // Use template puts RN's prompt in the draft (ThreadDetailScreen.tsx:1372-1381); focusing the composer needs a
        // composer-lane hook.
        .environment(\.threadUseArtifactTemplate, { [viewModel] template in
            viewModel.draftText = template.appending(to: viewModel.draftText)
        })
    }

    /// Holds the toggled row in place while the opened or closed rows lay out (RN pauses end-following for
    /// the disclosure, `thread-feed/useThreadFeedDisclosureMotion.ts:96-141`).
    private func disclose(_ change: () -> Void) {
        disclosureSettling = true
        change()
        settleTask?.cancel()
        settleTask = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(360))
            guard !Task.isCancelled else { return }
            disclosureSettling = false
        }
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
    /// A child agent's row opens its thread (RN `thread-work-log.tsx:1297-1309`, `thread-subagent-group.tsx:94-235`).
    @MainActor
    static func openThread(
        caller: (@MainActor @Sendable (String) -> Void)?, navigator: GoatNavigator?, environmentID: String
    ) -> (@MainActor @Sendable (String) -> Void)? {
        if let caller { return caller }
        guard let navigator, navigator.canOpen(.thread) else { return nil }
        return { threadID in
            _ = navigator.navigate(.thread(.existing(GoatThreadRef(environmentId: environmentID, threadId: threadID))))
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
    public let row: ThreadFeedRow
    @Bindable public var viewModel: ThreadDetailViewModel
    public let disclose: (() -> Void) -> Void
    public let onOpenThread: ((String) -> Void)?
    public let onOpenTurnDiff: ((ThreadFeedCheckpoint) -> Void)?
    public let onOpenArtifact: ((GoatTurnArtifactItem) -> Void)?

    public init(
        row: ThreadFeedRow,
        viewModel: ThreadDetailViewModel,
        disclose: @escaping (() -> Void) -> Void,
        onOpenThread: ((String) -> Void)?,
        onOpenTurnDiff: ((ThreadFeedCheckpoint) -> Void)?,
        onOpenArtifact: ((GoatTurnArtifactItem) -> Void)? = nil
    ) {
        self.row = row
        self.viewModel = viewModel
        self.disclose = disclose
        self.onOpenThread = onOpenThread
        self.onOpenTurnDiff = onOpenTurnDiff
        self.onOpenArtifact = onOpenArtifact
    }

    private var feedState: ThreadFeedState { viewModel.feedState }

    public var body: some View {
        switch row {
        case .message(let model):
            messageRow(model)
        case .runFold(let model):
            ThreadRunFoldRowView(
                model: model,
                onToggle: { disclose { feedState.toggleRunFold(model.runID) } },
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
        if model.isGroupDetail {
            ThreadWorkGroupDetailList(
                groupID: model.id,
                savedOffset: Binding(
                    get: { feedState.groupScrollOffsets[model.id] ?? 0 },
                    set: { feedState.groupScrollOffsets[model.id] = $0 }
                )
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

    @ViewBuilder
    private func messageRow(_ model: ThreadFeedMessageRow) -> some View {
        let message = model.message.item
        let askDecisionID = message.askRequest?.decisionID ?? message.id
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
                }
            )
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

