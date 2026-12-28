import SwiftUI
#if canImport(GoatClientCore)
import GoatClientCore
#endif

struct ThreadFeedTopEdgeEffectModifier: ViewModifier {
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
struct ThreadFeedOlderHistoryHeader: View {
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
                    Text(GoatL10n.sourceText("Loading earlier messages…"))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .padding(.vertical, 10)
            } else if errorMessage != nil {
                Button(action: onLoadEarlier) {
                    Text(GoatL10n.sourceText("Couldn't load earlier messages · Tap to retry"))
                        .font(.caption.weight(.medium))
                        .foregroundStyle(palette.danger.color)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 8)
                }
                .buttonStyle(.plain)
            } else {
                Button(action: onLoadEarlier) {
                    Text(GoatL10n.sourceText("Load earlier messages"))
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

/// One feed row (RN `renderFeedEntry`, `features/threads/thread-feed/renderFeedEntry.tsx:34-345`).
public struct ThreadFeedRowView: View {
    @Environment(\.goatOpenFeedFile) private var openFeedFile
    @Environment(\.locale) private var locale
    @Environment(\.goatActiveThreadRef) private var activeThreadRef
    @Environment(WorkspaceViewModel.self) private var workspace: WorkspaceViewModel?
    public let row: ThreadFeedRow
    @Bindable public var viewModel: ThreadDetailViewModel
    /// The reply whose fork menu is open.
    @State private var forkChoiceRunID: String?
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
        let _ = ThreadFeedRowProbe.note(row.id)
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
            ThreadLiveWorkReader(environmentID: viewModel.resolvedComposerEnvironmentID, threadID: viewModel.threadID) { work in
                let parts = ThreadWorkflowRowParts(model, work: work)
                ForEach(parts.runs, id: \.taskId) { ThreadWorkflowCardHost(run: $0, viewModel: viewModel) }
                if !parts.agents.subagents.isEmpty {
                    ThreadSubagentGroupView(
                        model: parts.agents,
                        isExpanded: feedState.isRowExpanded(model.id),
                        onToggle: { disclose { feedState.toggleWorkRow(model.id, standInGroupID: nil) } },
                        onOpenThread: onOpenThread,
                        transcript: { [viewModel] in viewModel.subagentTranscript($0) }
                    )
                }
            }
        case .thinking(_, let label):
            ThreadThinkingRowView(
                label: (label == "Thinking" ? viewModel.turnStatusLabel(locale: GoatL10n.activeLocale) : nil)
                    ?? ThreadWorkLogL10n.liveRow(ThreadToolVisibilityPreference.liveLabel(label, streaming: viewModel.streamingTail.text))
            )
        case .item(let item):
            ThreadFeedMcpItemRowView(item: item, viewModel: viewModel)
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
                            ThreadLiveReasoningText(liveItemID: row.activity.liveReasoningItemID, text: detail) { detail in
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

    @ViewBuilder
    private func activityRow(_ row: ThreadWorkActivityRow) -> some View {
        if row.activity.kind == .systemNotice && SessionClearedDividerLogic.isSessionClearedEntryID(row.activity.id) {
            SessionClearedDividerView(entryID: row.activity.id)
        } else if let failure = row.activity.extras?.preparation {
            ThreadWorkspacePreparationRowView(activity: row.activity, failure: failure, viewModel: viewModel)
        } else {
            if let checkpoint = row.activity.extras?.checkpoint {
                VStack(alignment: .leading, spacing: 6) {
                    workActivityRow(row)
                    ThreadTurnDiffStatView(checkpoint: checkpoint, onOpen: onOpenTurnDiff)
                }
            } else {
                workActivityRow(row)
            }
        }
    }

    @ViewBuilder
    private func workActivityRow(_ row: ThreadWorkActivityRow) -> some View {
        // Values the row reads. A builder needs them in a scope of their own.
        Group {
            let isExpanded = feedState.isRowExpanded(row.id)
            let needsLazyInlineDiff = isExpanded
                && row.activity.kind == .fileChange
                && row.activity.lifecycle != .failed
                && (row.activity.inlineDiff?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true)
            let vm = viewModel
            let client = vm.client
            let scopedThreadID = vm.inlineDiffScopedThreadID
            let currentEnvID = HostScopedThreadID.environmentID(from: vm.threadID)
                ?? vm.machineID
                ?? vm.feedDetail?.summary.machineID
            let currentMachineName = vm.feedDetail?.summary.machineName
            let currentMachineNodeID = currentEnvID.flatMap {
                (client as? any GoatCoreTurnItemDetailClient)?.localMachineNodeID(forEnvironmentID: $0)
            }
            let detailLoader: (@Sendable (_ itemID: String, _ runID: String?) async throws -> String) = { itemID, runID in
                if let detailClient = client as? any GoatCoreTurnItemDetailClient {
                    return try await detailClient.loadTurnItemRawJSON(
                        threadID: scopedThreadID,
                        itemID: itemID,
                        runID: runID
                    )
                }
                return try await client.loadKeptItemOutput(threadID: scopedThreadID, itemID: itemID)
            }
            ThreadWorkActivityRowView(
                row: row,
                isExpanded: isExpanded,
                isCopied: feedState.copiedRowID == row.id,
                onToggle: { disclose { feedState.toggleWorkRow(row.id, standInGroupID: row.standInGroupID) } },
                onCopied: { feedState.markCopied(row.id) },
                onOpenThread: onOpenThread,
                inlineDiffState: needsLazyInlineDiff ? feedState.inlineFileDiffState(for: row.activity.id) : nil,
                onLoadInlineDiff: row.activity.kind == .fileChange ? { forceRetry in
                    Task { @MainActor in
                        await vm.ensureInlineFileDiffLoaded(for: row, forceRetry: forceRetry)
                    }
                } : nil,
                onOpenTurnDiff: onOpenTurnDiff,
                turnItemDetailLoader: detailLoader,
                currentThreadID: scopedThreadID,
                currentEnvironmentID: currentEnvID,
                currentMachineNodeID: currentMachineNodeID,
                currentMachineName: currentMachineName
            )
        }
    }

    private static func isForkControlEligible(_ model: ThreadFeedMessageRow) -> Bool {
        let message = model.message.item
        guard model.showsAssistantMeta,
              message.role == .assistant,
              !message.isStreaming,
              let runID = model.message.runID,
              !runID.isEmpty else { return false }
        return true
    }

    static func resolveAskDraftBinding(
        for message: ThreadMessageItem,
        viewModel: ThreadDetailViewModel
    ) -> Binding<String> {
        guard let askDecisionID = message.askRequest?.decisionID else {
            return .constant("")
        }
        return Binding(
            get: { viewModel.inlineAskDrafts[askDecisionID] ?? "" },
            set: { viewModel.inlineAskDrafts[askDecisionID] = $0 }
        )
    }

    static func resolveForkState(
        for model: ThreadFeedMessageRow,
        viewModel: ThreadDetailViewModel,
        chooseWorkspace: (@MainActor @Sendable (String) -> Void)? = nil
    ) -> (action: (@MainActor @Sendable () -> Void)?, isBusy: Bool) {
        guard isForkControlEligible(model), let runID = model.message.runID else {
            return (nil, false)
        }
        let isBusy = (viewModel.forkingRunID == runID)
        guard viewModel.canForkThread else {
            return (nil, isBusy)
        }
        if let chooseWorkspace, viewModel.canForkIntoWorktree {
            return ({ chooseWorkspace(runID) }, isBusy)
        }
        let vm = viewModel
        return ({
            Task { @MainActor in
                await vm.forkThread(runID: runID)
            }
        }, isBusy)
    }

    static func resolveEditQueuedAction(
        for message: ThreadMessageItem,
        viewModel: ThreadDetailViewModel
    ) -> (@MainActor @Sendable () -> Void)? {
        guard case .queued(let entry) = message.localTime,
              entry.status != .sending,
              !viewModel.inFlightOutboxIDs.contains(entry.id) else { return nil }
        let vm = viewModel
        if !entry.id.hasPrefix("outbox-") && vm.hostQueuedInputs.contains(where: { $0.inputID == entry.id }) {
            guard !vm.isQueueMutating, !vm.isMachineOffline else { return nil }
        }
        if entry.id.hasPrefix("outbox-"), !entry.attachments.isEmpty || {
            if case .failed = entry.status { return true }
            return false
        }() {
            guard vm.editingQueuedEntry == nil else { return nil }
            let entryID = entry.id
            return {
                Task { @MainActor in
                    _ = await vm.editPendingOutboxEntry(id: entryID)
                }
            }
        }
        return {
            vm.beginEditingQueuedMessage(entry)
        }
    }

    static func resolveCancelQueuedAction(
        for message: ThreadMessageItem,
        viewModel: ThreadDetailViewModel
    ) -> (@MainActor @Sendable () -> Void)? {
        guard case .queued(let entry) = message.localTime,
              !viewModel.inFlightOutboxIDs.contains(entry.id) else { return nil }
        let vm = viewModel
        let entryID = entry.id
        if !entryID.hasPrefix("outbox-") && vm.hostQueuedInputs.contains(where: { $0.inputID == entryID }) {
            guard !vm.isQueueMutating, !vm.isMachineOffline else { return nil }
            return {
                Task { @MainActor in
                    _ = await vm.cancelHostQueuedInput(id: entryID)
                }
            }
        }
        return {
            Task { @MainActor in
                await vm.cancelOutboxEntry(id: entryID)
            }
        }
    }

    private func cancelQueuedAction(for message: ThreadMessageItem) -> (@MainActor @Sendable () -> Void)? {
        Self.resolveCancelQueuedAction(for: message, viewModel: viewModel)
    }

    private func promoteQueuedAction(for message: ThreadMessageItem) -> (@MainActor @Sendable () -> Void)? {
        guard case .queued(let entry) = message.localTime,
              !entry.id.hasPrefix("outbox-"),
              viewModel.canUseThreadOpsControl,
              !viewModel.isMachineOffline,
              !viewModel.isQueueMutating,
              viewModel.hostQueuedInputs.contains(where: { $0.inputID == entry.id && viewModel.canSteerQueued($0) }) else { return nil }
        let vm = viewModel
        let entryID = entry.id
        return {
            Task { @MainActor in
                _ = await vm.promoteQueuedMessageToSteer(id: entryID)
            }
        }
    }

    private func moveQueuedUpAction(for message: ThreadMessageItem) -> (@MainActor @Sendable () -> Void)? {
        guard case .queued(let entry) = message.localTime,
              !entry.id.hasPrefix("outbox-"),
              viewModel.canUseThreadOpsControl,
              !viewModel.isMachineOffline,
              let idx = viewModel.hostQueuedInputs.firstIndex(where: { $0.inputID == entry.id }),
              idx > 0 else { return nil }
        let vm = viewModel
        let entryID = entry.id
        return {
            Task { @MainActor in
                _ = await vm.moveQueuedMessageUp(id: entryID)
            }
        }
    }

    private func moveQueuedDownAction(for message: ThreadMessageItem) -> (@MainActor @Sendable () -> Void)? {
        guard case .queued(let entry) = message.localTime,
              !entry.id.hasPrefix("outbox-"),
              viewModel.canUseThreadOpsControl,
              !viewModel.isMachineOffline,
              let idx = viewModel.hostQueuedInputs.firstIndex(where: { $0.inputID == entry.id }),
              idx < viewModel.hostQueuedInputs.count - 1 else { return nil }
        let vm = viewModel
        let entryID = entry.id
        return {
            Task { @MainActor in
                _ = await vm.moveQueuedMessageDown(id: entryID)
            }
        }
    }

    private func retryQueuedAction(for message: ThreadMessageItem) -> ((String) -> Void)? {
        guard case .queued = message.localTime else { return nil }
        let vm = viewModel
        return { outboxID in
            Task { await vm.retryOutboxEntry(id: outboxID) }
        }
    }

    /// Returns a `.systemNotice` fallback presentation for remaining `.system` messages that do not match
    /// dedicated `<remote_reports>`, `pr_watch`, `board_wake`, `automation`, or `.agent` classifiers, so
    /// the live thread feed ALWAYS folds them into `ThreadInternalDeliveryCardView` (RN `classifyMobileInternalTurn`).
    static func plainSystemFallbackPresentation(
        for message: ThreadMessageItem,
        locale: Locale = GoatL10n.activeLocale
    ) -> ThreadInternalDeliveryPresentation? {
        guard message.role == .system,
              message.proposedPlan == nil,
              message.inputAttribution != .agent,
              ThreadRemoteReportsParser.parse(message.body) == nil,
              ThreadPrWatchParser.parse(message.body) == nil,
              !ThreadBoardWakeParser.isBoardWakeText(message.body),
              ThreadAutomationMessageClassifier.classifyAutomation(message: message) == nil,
              let delivery = ThreadInternalDeliveryClassifier.classify(message: message, locale: locale),
              delivery.kind == .systemNotice else {
            return nil
        }
        return delivery
    }

    @ViewBuilder
    private func messageRow(_ model: ThreadFeedMessageRow) -> some View {
        let message = model.message.item
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        if SessionClearedDividerLogic.isSessionClearedEntryID(message.id) {
            SessionClearedDividerView(entryID: message.id)
        } else if let wake = message.wake {
            ThreadWakeDividerView(trigger: wake)
        } else {
        let standingSplit: (block: StandingInstructionsBlock?, text: String) = (message.role == .user || message.role == .system)
            ? StandingInstructionsParser.split(message.body)
            : (nil, message.body)
        let displayMessage = standingSplit.block != nil ? message.replacing(body: standingSplit.text) : message
        let forkState = Self.resolveForkState(for: model, viewModel: viewModel) { forkChoiceRunID = $0 }
        let foldedRowKey = ThreadAutomationMessageClassifier.foldedRowKey(for: displayMessage)
        let isAutomationRow = foldedRowKey?.hasPrefix("automation:") == true
        let isFoldedExpanded = foldedRowKey.map { feedState.isRowExpanded($0) } ?? false
        let onToggleFolded: (() -> Void)? = foldedRowKey.map { key in
            { disclose { feedState.toggleWorkRow(key, standInGroupID: nil) } }
        }
        let plainSystemNotice = Self.plainSystemFallbackPresentation(for: displayMessage, locale: effectiveLocale)
        let standingRowKey = "standing-instructions:\(message.id)"
        let standingExpanded = Binding<Bool>(
            get: { feedState.isRowExpanded(standingRowKey) },
            set: { _ in disclose { feedState.toggleWorkRow(standingRowKey, standInGroupID: nil) } }
        )
        let showsCardBody = standingSplit.block == nil
            || !standingSplit.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            || !displayMessage.attachments.isEmpty
            || displayMessage.proposedPlan != nil
        VStack(alignment: .leading, spacing: 0) {
            if let standingBlock = standingSplit.block {
                StandingInstructionsRowView(block: standingBlock, expanded: standingExpanded)
                    .padding(.bottom, showsCardBody ? 6 : 0)
            }
            if let proposedPlan = displayMessage.proposedPlan {
                let isActionable = viewModel.actionableProposedPlan?.planID == proposedPlan.planID
                let canSave = viewModel.feedDetail?.workspaceRoot?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false
                    && !viewModel.isMachineOffline
                    && (viewModel.client is any GoatGitAndWorkspaceOpsClientProtocol)
                ThreadProposedPlanCardView(
                    plan: proposedPlan,
                    isActionable: isActionable,
                    canSaveToWorkspace: canSave,
                    isBusy: viewModel.isDecisionBusy(proposedPlan.planID) || viewModel.isDecisionBusy("save-plan-\(proposedPlan.planID)"),
                    onApprove: {
                        Task { _ = await viewModel.approveProposedPlan(proposedPlan) }
                    },
                    onRevise: { feedback in
                        await viewModel.rejectOrReviseProposedPlan(proposedPlan, feedback: feedback)
                    },
                    onSaveToWorkspace: { path in
                        Task { _ = await viewModel.saveProposedPlanToWorkspace(proposedPlan, relativePath: path) }
                    }
                )
                .id("\(displayMessage.id)::proposed-plan")
            } else if showsCardBody, let plainSystemNotice {
                let expandedBinding: Binding<Bool>? = onToggleFolded.map { toggle in
                    Binding(get: { isFoldedExpanded }, set: { _ in toggle() })
                }
                ThreadInternalDeliveryCardView(
                    presentation: plainSystemNotice,
                    timestampLabel: ThreadMessageTimestamp.label(for: displayMessage),
                    attachments: displayMessage.attachments,
                    inlineAttachmentIDs: displayMessage.inlineAttachmentIDs,
                    threadRef: activeThreadRef,
                    expanded: expandedBinding
                )
                .id("\(displayMessage.id)::system-notice")
            } else if showsCardBody {
                ThreadMessageCardView(
                    message: displayMessage,
                    streamingTail: displayMessage.isStreaming ? viewModel.streamingTail : nil,
                    askDraftText: Self.resolveAskDraftBinding(for: displayMessage, viewModel: viewModel),
                    showsAssistantMeta: model.showsAssistantMeta,
                    canReadResponse: model.canReadResponse,
                    onResolveApproval: { decisionID, action in
                        Task { await viewModel.resolveInlineApproval(decisionID: decisionID, action: action) }
                    },
                    onAnswerAsk: { decisionID, answer in
                        Task { await viewModel.answerInlineAsk(decisionID: decisionID, answer: answer) }
                    },
                    onRetryQueued: retryQueuedAction(for: displayMessage),
                    isFoldedRowExpanded: isFoldedExpanded,
                    onToggleFoldedRow: onToggleFolded,
                    senderBot: senderBot(of: displayMessage)
                )
                .equatable()
                .environment(\.threadMessageForkAction, forkState.action)
                .environment(\.threadMessageForkBusy, forkState.isBusy)
                .modifier(ThreadPresentsOnDemand(isPresented: forkChoiceRunID != nil) {
                    Color.clear.confirmationDialog(
                        ThreadLiveFeedL10n.forkFromHere,
                        isPresented: Binding(get: { forkChoiceRunID != nil }, set: { if !$0 { forkChoiceRunID = nil } }),
                        titleVisibility: .visible, presenting: forkChoiceRunID
                    ) { runID in
                        Button(ThreadLiveFeedL10n.forkInPlace) { Task { await viewModel.forkThread(runID: runID) } }
                        Button(ThreadLiveFeedL10n.forkInWorktree) {
                            Task { await viewModel.forkThread(runID: runID, worktree: ThreadForkWorktreeOptions()) }
                        }
                        Button(ThreadLiveFeedL10n.cancel, role: .cancel) {}
                    }
                })
                .environment(\.threadMessageEditQueuedAction, Self.resolveEditQueuedAction(for: displayMessage, viewModel: viewModel))
                .environment(\.threadMessageCancelQueuedAction, cancelQueuedAction(for: displayMessage))
                .environment(\.threadMessageCheckDeliveryAction, viewModel.checkDeliveryAction(for: displayMessage))
                .environment(\.threadMessagePromoteQueuedAction, promoteQueuedAction(for: displayMessage))
                .environment(\.threadMessageMoveQueuedUpAction, moveQueuedUpAction(for: displayMessage))
                .environment(\.threadMessageMoveQueuedDownAction, moveQueuedDownAction(for: displayMessage))
                .environment(\.threadFeedHighlightInlineTokens, displayMessage.role == .user)
                .modifier(GoatQuoteTintModifier(reveal: viewModel.quoteReveal, rowID: displayMessage.id))
                // Role-qualified identity prevents LazyVStack from reusing trailing user-bubble layout state
                // for a leading assistant/system message (or vice versa) during scroll recycling.
                .id("\(displayMessage.id)::\(displayMessage.role.rawValue)")
            }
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
            if model.showsAssistantMeta { turnThreadCards(model) }
        }
        .padding(.top, (displayMessage.role == .user && !isAutomationRow) ? 8 : 0)
        .padding(.bottom, displayMessage.role == .user || model.showsAssistantMeta ? 20 : 4)
        }
    }

    /// The threads this reply's turn started or messaged, one card each (RN `TurnThreadCards.tsx`), under their listed titles.
    @ViewBuilder
    private func turnThreadCards(_ model: ThreadFeedMessageRow) -> some View {
        let targets = model.message.runID.flatMap { runID in
            viewModel.feedDetail?.feed.map { TurnThreadCardsProjector.targets(in: $0.entries, forRunID: runID) }
        } ?? []
        let liveThreads = workspace?.untrackedThreads ?? []
        let held = TurnThreadCardsExtractor.cards(model.turnThreadCards, covering: targets)
        if !held.isEmpty {
            let client = viewModel.client
            let runID = model.message.runID
            let scopedThreadID = viewModel.inlineDiffScopedThreadID
            let environmentID = HostScopedThreadID.environmentID(from: viewModel.threadID)
                ?? viewModel.machineID ?? viewModel.feedDetail?.summary.machineID
            let context = TurnThreadCardsContext(
                threadID: viewModel.threadID,
                environmentID: environmentID,
                machineNodeID: environmentID.flatMap {
                    (client as? any GoatCoreTurnItemDetailClient)?.localMachineNodeID(forEnvironmentID: $0)
                },
                machineName: viewModel.feedDetail?.summary.machineName
            )
            let reported = held.contains(where: \.saysNothing)
                ? TurnThreadCardsExtractor.threadsReported(after: model.message.id, in: viewModel.feedDetail?.feed?.entries ?? []) : []
            let cards = TurnThreadCardsExtractor.withoutRepeats(held, in: context, reported: reported).map { card in
                card.title?.isEmpty == false
                    ? card : card.titled(viewModel.title(of: card, listed: liveThreads))
            }
            if !cards.isEmpty {
                // A roster that arrives after the feed draws the card again.
                let rosterArrived = cards.contains { $0.via == .send } && workspace?.bots.isEmpty == false
                TurnThreadCardsStackView(
                    cards: cards,
                    onOpenThread: onOpenThread,
                    context: context,
                    resolveLiveThread: liveThreads.isEmpty ? nil : { card in
                        TurnThreadCardsExtractor.matchLiveThread(for: card, in: liveThreads)
                    },
                    resolveKeptOutput: { itemID in
                        guard let details = client as? any GoatCoreTurnItemDetailClient else {
                            return try? await client.loadKeptItemOutput(threadID: scopedThreadID, itemID: itemID)
                        }
                        // Item ids can repeat across runs, so the run goes with it.
                        let item = try? await details.loadTurnItemRawJSON(threadID: scopedThreadID, itemID: itemID, runID: runID)
                        return item.flatMap(TurnThreadCardsExtractor.keptOutput(ofTurnItem:))
                    },
                    bots: TurnThreadCardBots(
                        resolve: rosterArrived ? { card in
                            card.machineHints(in: context).lazy.compactMap { viewModel.resolveDeliveryThread?(card.threadID, $0)?.bot }.first
                        } : nil,
                        open: workspace.map { workspace in { workspace.openBotChat($0, threadID: $1) } },
                        loadAvatar: workspace?.botAvatarLoader
                    )
                )
            }
        }
    }

    /// The bot whose chat the host recorded as the sender of an agent's message.
    private func senderBot(of message: ThreadMessageItem) -> CrossThreadBot? {
        guard message.inputAttribution == .agent, let sender = message.senderThreadID, workspace?.bots.isEmpty == false else { return nil }
        return viewModel.resolveDeliveryThread?(sender, nil)?.bot
    }
}

/// Scopes `threadMcpAppFeed` and `threadMcpAppFeedGeneration` strictly to `.mcpApp` retained items
/// so background `feedUpdateGeneration` ticks never invalidate prose, `.sentMessage`, or `.htmlRender` rows.
private struct ThreadFeedMcpItemRowView: View {
    let item: ThreadFeedRetainedItem
    let viewModel: ThreadDetailViewModel

    var body: some View {
        if case .mcpApp = item.content {
            let feed: ThreadFeedSource? = {
                if case .loaded(let detail) = viewModel.loadState {
                    return detail.feed
                }
                return nil
            }()
            ThreadFeedRetainedItemView(item: item)
                .environment(\.threadMcpAppFeed, feed)
                .environment(\.threadMcpAppFeedGeneration, viewModel.feedUpdateGeneration)
        } else {
            ThreadFeedRetainedItemView(item: item)
        }
    }
}
