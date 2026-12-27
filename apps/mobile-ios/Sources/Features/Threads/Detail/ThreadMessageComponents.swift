import SwiftUI
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

/// Single-pass SwiftUI `Layout` replicating RN `FeedUserCell` shrink-wrap + `82%` max-width cap
/// without `GeometryReader` (safe inside `LazyVStack` and `ImageRenderer`).
public struct UserBubbleShrinkWrapLayout: Layout {
    public let maxWidthFraction: CGFloat
    public let fallbackMaxWidth: CGFloat

    public init(
        maxWidthFraction: CGFloat = ThreadRNFeedStyle.userBubbleMaxWidthFraction,
        fallbackMaxWidth: CGFloat = ThreadRNFeedStyle.userBubbleFallbackMaxWidth
    ) {
        self.maxWidthFraction = maxWidthFraction
        self.fallbackMaxWidth = fallbackMaxWidth
    }

    public func sizeThatFits(
        proposal: ProposedViewSize,
        subviews: Subviews,
        cache: inout ()
    ) -> CGSize {
        guard let bubble = subviews.first else { return .zero }
        let finiteContainerWidth = proposal.width.flatMap { ($0.isFinite && $0 > 0) ? $0 : nil }
        let maxBubbleWidth = finiteContainerWidth.map { max(1, floor($0 * maxWidthFraction)) } ?? fallbackMaxWidth
        let measured = bubble.sizeThatFits(ProposedViewSize(width: maxBubbleWidth, height: nil))
        let clampedBubbleWidth = min(maxBubbleWidth, measured.width)
        return CGSize(width: finiteContainerWidth ?? clampedBubbleWidth, height: measured.height)
    }

    public func placeSubviews(
        in bounds: CGRect,
        proposal: ProposedViewSize,
        subviews: Subviews,
        cache: inout ()
    ) {
        guard let bubble = subviews.first else { return }
        let safeWidth = (bounds.width.isFinite && bounds.width > 0) ? bounds.width : fallbackMaxWidth
        let maxBubbleWidth = max(1, floor(safeWidth * maxWidthFraction))
        let measured = bubble.sizeThatFits(ProposedViewSize(width: maxBubbleWidth, height: nil))
        let bubbleWidth = min(maxBubbleWidth, measured.width)
        let originX = bounds.maxX - bubbleWidth
        bubble.place(
            at: CGPoint(x: originX, y: bounds.minY),
            anchor: .topLeading,
            proposal: ProposedViewSize(width: bubbleWidth, height: measured.height)
        )
    }
}

/// Dedicated lightweight leaf view isolating streaming token text updates from ancestor feed layout.
/// Consumes incrementally parsed blocks from `ThreadStreamingTailStore` so completed prefix blocks
/// are never reparsed on `@MainActor` (`RENDER-STABILITY-01`, Audit-N2 P0-2).
public struct StreamingMessageTailView: View {
    @Environment(\.goatPalette) private var palette
    public let messageID: String
    public let fallbackText: String
    public let streamingTail: ThreadStreamingTailStore
    public let isStreaming: Bool

    public init(
        messageID: String,
        fallbackText: String,
        streamingTail: ThreadStreamingTailStore,
        isStreaming: Bool
    ) {
        self.messageID = messageID
        self.fallbackText = fallbackText
        self.streamingTail = streamingTail
        self.isStreaming = isStreaming
    }

    public var body: some View {
        let usesLiveTail = streamingTail.messageID == messageID && !streamingTail.text.isEmpty
        // Keep the same view identity as the snapshot gives way to the incremental tail.
        // The first snapshot can already contain valid JSON inside an unfinished fence.
        if usesLiveTail || !fallbackText.isEmpty {
            let rawText = usesLiveTail ? streamingTail.text : fallbackText
            let sanitized = ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(rawText, streaming: isStreaming)
            let blocks: [MarkdownBlock] = (usesLiveTail && sanitized == rawText)
                ? streamingTail.renderedBlocks
                : MarkdownBlockParser.parseCached(sanitized)
            let open = (usesLiveTail && sanitized == rawText)
                ? streamingTail.isInsideOpenFence
                : ThreadRichFenceRoute.endsInsideOpenFence(sanitized)
            if !sanitized.isEmpty {
                let shown = isStreaming ? blocks.holdingBackMarks(in: sanitized) : blocks
                ThreadMarkdownRendererView(blocks: shown, trailingFenceOpen: isStreaming && open)
                    .environment(\.threadMarkdownIsTransient, isStreaming)
            }
        }
    }
}

/// Actions in the ellipsis menu under a thread message (W5-P1-6). A long press on the words selects them.
public enum ThreadMessageContextAction: String, Sendable, Equatable, Hashable, CaseIterable {
    case copy
    case selectText
    case share
    case quoteReply
    case readAloud
    case copyPromptLink
    case editMessage
    case fork
    case read
    case editQueued
    case promoteQueued
    case moveQueuedUp
    case moveQueuedDown
    case cancelQueued
    case report
}

/// Pure policy resolving which menu actions apply to a thread message.
public enum ThreadMessageContextMenuSpec {
    public static func actions(
        role: ThreadMessageRole,
        text: String,
        hasFork: Bool,
        canRead: Bool,
        canQuote: Bool = false,
        canReadAloud: Bool = false,
        hasEditMessage: Bool = false,
        hasEditQueued: Bool = false,
        hasPromoteQueued: Bool = false,
        hasMoveQueuedUp: Bool = false,
        hasMoveQueuedDown: Bool = false,
        hasCancelQueued: Bool = false
    ) -> [ThreadMessageContextAction] {
        var result: [ThreadMessageContextAction] = []
        let hasText = !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        if hasText {
            result.append(.copy)
            result.append(.selectText)
            result.append(.share)
            if canQuote { result.append(.quoteReply) }
            if canReadAloud, role == .assistant { result.append(.readAloud) }
        }
        if role == .user {
            if hasText, ThreadPromptLink.link(forMessage: text) != nil {
                result.append(.copyPromptLink)
            }
            if hasEditMessage { result.append(.editMessage) }
            if hasEditQueued { result.append(.editQueued) }
            if hasPromoteQueued { result.append(.promoteQueued) }
            if hasMoveQueuedUp { result.append(.moveQueuedUp) }
            if hasMoveQueuedDown { result.append(.moveQueuedDown) }
            if hasCancelQueued { result.append(.cancelQueued) }
        } else {
            if hasFork { result.append(.fork) }
            if canRead && hasText { result.append(.read) }
            if hasText, role == .assistant { result.append(.report) }
        }
        return result
    }
}

/// Thread message view implementing 1:1 RN `FeedUserCell` / `FeedAssistantCell` parity (`RN-Parity-Spec-2` §1.2–§1.5):
/// - Zero author header rows (`"You"` / `"Assistant"` / `"Claude"`) and zero top-right timestamps.
/// - `.user` renders as a trailing-aligned shrink-wrapped borderless bubble (`maxWidth: 82%`, `userBubble`
///   `#EFF1F5` Light / `#24262C` Dark, `18pt` continuous radius, `10pt × 14pt` padding, `16pt / 23pt` body)
///   with a `30pt` trailing footer below (quiet `13pt` icon-only Copy + `12pt` medium tabular timestamp).
/// - `.assistant` / `.system` / `.tool` render directly on the open transparent `L1-Flat` canvas
///   (zero outer card box/border), with `16pt / 23pt` prose, single-layer embedded cards, and a `30pt`
///   leading footer below when not streaming.
public struct ThreadMessageCardView: View, Equatable {
    @Environment(\.goatPalette) private var palette
    @Environment(\.goatHaptics) private var haptics
    @Environment(\.locale) private var locale
    @Environment(\.goatOpenFeedFile) private var openFeedFile
    @Environment(\.goatActiveThreadRef) private var activeThreadRef
    @Environment(\.threadMessageForkAction) private var forkAction
    @Environment(\.threadMessageForkBusy) private var isForkBusy
    @Environment(\.threadMessageEditQueuedAction) private var editQueuedAction
    @Environment(\.threadMessageCancelQueuedAction) private var cancelQueuedAction
    @Environment(\.threadMessagePromoteQueuedAction) private var promoteQueuedAction
    @Environment(\.threadMessageMoveQueuedUpAction) private var moveQueuedUpAction
    @Environment(\.threadMessageMoveQueuedDownAction) private var moveQueuedDownAction
    @Environment(\.threadMessageBranchHost) private var branchHost
    @State private var selectedTextForSheet: String?
    @State private var sharedTextForSheet: String?
    @State private var isReadingFromMenu = false
    @Environment(\.problemReporter) private var problemReporter
    public let message: ThreadMessageItem
    public let streamingTail: ThreadStreamingTailStore?
    @Binding public var askDraftText: String
    public let isDecisionInFlight: Bool
    /// Copy and time sit only under a settled turn's last reply (RN `renderMessageEntry.tsx:85-93`, `:650-683`).
    public let showsAssistantMeta: Bool
    /// A long settled reply also offers Read (RN `canReadResponse`, `thread-feed/assistantReader.ts:6-19`).
    public let canReadResponse: Bool
    public let onResolveApproval: (String, InboxDecisionAction) -> Void
    public let onAnswerAsk: (String, String) -> Void
    /// Retries a queued message by its outbox id (RN offers Retry under a failed upload); nil hides Retry.
    public let onRetryQueued: ((String) -> Void)?
    /// Lifted expansion state for folded automation / internal delivery rows (survives `LazyVStack` recycling).
    public let isFoldedRowExpanded: Bool
    public let onToggleFoldedRow: (() -> Void)?
    /// Optional scheduled task title override; nil falls back to `RustSettingsSuiteStore` cache and 1st prompt line.
    public let scheduledTaskTitle: String?
    /// The bot that wrote an agent's message, when the host recorded it.
    let senderBot: CrossThreadBot?
    private let hasRetryQueued: Bool
    private let hasToggleFoldedRow: Bool

    public nonisolated static func == (lhs: ThreadMessageCardView, rhs: ThreadMessageCardView) -> Bool {
        guard lhs.message.askRequest == nil && rhs.message.askRequest == nil else {
            return false
        }
        return lhs.message == rhs.message
            && (lhs.streamingTail === rhs.streamingTail)
            && lhs.isDecisionInFlight == rhs.isDecisionInFlight
            && lhs.showsAssistantMeta == rhs.showsAssistantMeta
            && lhs.canReadResponse == rhs.canReadResponse
            && lhs.hasRetryQueued == rhs.hasRetryQueued
            && lhs.isFoldedRowExpanded == rhs.isFoldedRowExpanded
            && lhs.hasToggleFoldedRow == rhs.hasToggleFoldedRow
            && lhs.scheduledTaskTitle == rhs.scheduledTaskTitle
            && lhs.senderBot == rhs.senderBot
    }

    public init(
        message: ThreadMessageItem,
        streamingTail: ThreadStreamingTailStore?,
        askDraftText: Binding<String>,
        isDecisionInFlight: Bool = false,
        showsAssistantMeta: Bool = true,
        canReadResponse: Bool = false,
        onResolveApproval: @escaping (String, InboxDecisionAction) -> Void,
        onAnswerAsk: @escaping (String, String) -> Void,
        onRetryQueued: ((String) -> Void)? = nil,
        isFoldedRowExpanded: Bool = false,
        onToggleFoldedRow: (() -> Void)? = nil,
        scheduledTaskTitle: String? = nil,
        senderBot: CrossThreadBot? = nil
    ) {
        self.message = message
        self.streamingTail = streamingTail
        self._askDraftText = askDraftText
        self.isDecisionInFlight = isDecisionInFlight
        self.showsAssistantMeta = showsAssistantMeta
        self.canReadResponse = canReadResponse
        self.onResolveApproval = onResolveApproval
        self.onAnswerAsk = onAnswerAsk
        self.onRetryQueued = onRetryQueued
        self.isFoldedRowExpanded = isFoldedRowExpanded
        self.onToggleFoldedRow = onToggleFoldedRow
        self.scheduledTaskTitle = scheduledTaskTitle
        self.senderBot = senderBot
        self.hasRetryQueued = (onRetryQueued != nil)
        self.hasToggleFoldedRow = (onToggleFoldedRow != nil)
    }

    private var foldedRowExpandedBinding: Binding<Bool>? {
        guard let onToggleFoldedRow else { return nil }
        return Binding(
            get: { isFoldedRowExpanded },
            set: { _ in onToggleFoldedRow() }
        )
    }

    private var resolvedScheduledTaskTitle: String? {
        if let scheduledTaskTitle, !scheduledTaskTitle.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return scheduledTaskTitle
        }
        let taskID = message.scheduledTaskId ?? ThreadAutomationMessageClassifier.legacyScheduledTaskId(from: message.id)
        return ThreadAutomationMessageClassifier.cachedScheduledTaskTitle(
            taskID: taskID,
            environmentID: activeThreadRef?.environmentId
        )
    }

    public var body: some View {
        // RN `renderMessageEntry.tsx:178-280`: `<remote_reports>` and internal/cross-thread/bot
        // delivery notices render as neutral collapsible recessed cards, NEVER raw tags or bare text.
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let own = message.withoutLegacyQuote
        switch ThreadMessageClassificationCache.shared.classify(
            message: own,
            locale: effectiveLocale,
            taskTitle: resolvedScheduledTaskTitle,
            senderBot: senderBot
        ) {
        case .remoteReports(let remoteReports):
            ThreadRemoteReportsCardView(parsed: remoteReports)
        case .prWatch(let prWatch):
            ThreadPrWatchEventRowView(
                wake: prWatch,
                timestampLabel: ThreadMessageTimestamp.label(for: message)
            )
        case .boardWake(let boardWake):
            ThreadBoardWakeEventRowView(
                wake: boardWake,
                timestampLabel: ThreadMessageTimestamp.label(for: message)
            )
        case .automation(let automation):
            ThreadAutomationMessageRowView(
                presentation: automation,
                timestampLabel: ThreadMessageTimestamp.label(for: message),
                attachments: message.attachments,
                inlineAttachmentIDs: message.inlineAttachmentIDs,
                expanded: foldedRowExpandedBinding
            )
        case .internalDelivery(let delivery):
            ThreadInternalDeliveryCardView(
                presentation: delivery,
                timestampLabel: ThreadMessageTimestamp.label(for: message),
                attachments: message.attachments,
                inlineAttachmentIDs: message.inlineAttachmentIDs,
                threadRef: activeThreadRef,
                expanded: foldedRowExpandedBinding
            )
        case .standard(let sanitizedBody):
            switch ThreadMessageSurfaceTier.tier(for: message.role) {
            case .l2UserBubble:
                userBubbleBody(displayBody: ThreadUserMessageText.display(sanitizedBody), messageText: ThreadUserMessageText.plain(own.body))
            case .l1FlatCanvas:
                flatCanvasBody(sanitizedBody: sanitizedBody)
            }
        }
    }

    private func userBubbleBody(displayBody: String, messageText: String) -> some View {
        VStack(alignment: .trailing, spacing: 2) {
            UserBubbleShrinkWrapLayout(
                maxWidthFraction: ThreadRNFeedStyle.userBubbleMaxWidthFraction,
                fallbackMaxWidth: ThreadRNFeedStyle.userBubbleFallbackMaxWidth
            ) {
                VStack(alignment: .leading, spacing: 0) {
                    if let quote = message.quotedText.quote {
                        GoatSentQuoteView(
                            quote: quote, ink: palette.foreground, fill: ThreadRNFeedStyle.userBubble(for: palette),
                            onTap: branchHost.map { host in { host.openQuote(quote) } }
                        )
                        .padding(.bottom, displayBody.isEmpty && message.attachments.isEmpty ? 0 : 8)
                    }
                    messageBodyContent(displayBody: displayBody, isMutedProse: false, insideBorderedSurface: true)
                        .environment(\.messageSelectionQuote, selectionQuote(of: messageText))
                    SentSecretChipsView(message: message)
                }
                    .threadMessageAttachments(
                        message.attachments,
                        threadRef: activeThreadRef,
                        inlineAttachmentIDs: message.inlineAttachmentIDs,
                        isOnPhone: message.localTime?.isOnPhone == true
                    )
                    .padding(.horizontal, ThreadRNFeedStyle.userBubbleHorizontalPadding)
                    .padding(.vertical, ThreadRNFeedStyle.userBubbleVerticalPadding)
                    .background(ThreadRNFeedStyle.userBubble(for: palette).color)
                    .clipShape(
                        RoundedRectangle(
                            cornerRadius: ThreadRNFeedStyle.userBubbleCornerRadius,
                            style: .continuous
                        )
                    )
                    .accessibilityAction(named: Text(localized("Copy"))) {
                        copyMessageText(messageText)
                    }
                    .accessibilityAction(named: Text(localized("Select text"))) {
                        let trimmed = messageText.trimmingCharacters(in: .whitespacesAndNewlines)
                        if !trimmed.isEmpty { selectedTextForSheet = InlineMarkScanner.strip(messageText) }
                    }
            }
            .sheet(isPresented: Binding(get: { selectedTextForSheet != nil }, set: { if !$0 { selectedTextForSheet = nil } })) {
                GoatBotSelectTextSheet(text: selectedTextForSheet ?? "") { selectedTextForSheet = nil }
            }

            HStack(spacing: 0) {
                ThreadMessageFooterView(
                    alignment: .trailing,
                    copyText: messageText,
                    timestampLabel: ThreadMessageTimestamp.label(for: message),
                    steer: message.steer
                )
                ThreadMessageForkButton(message: message)
                ThreadMessageEditButton(messageID: message.id, text: message.body)
                moreMenu(role: .user, actionText: messageText)
            }
            ThreadMessageBranchSwitcher(messageID: message.id)
            if case .queued(let entry) = message.localTime {
                QueuedMessageWaitReasonView(entry: entry, onRetry: onRetryQueued.map { retry in { retry(entry.id) } })
            }
        }
        .frame(maxWidth: .infinity, alignment: .trailing)
    }

    private static var partSpacing: CGFloat { 10 }

    private func flatCanvasBody(sanitizedBody: String) -> some View {
        VStack(alignment: .leading, spacing: Self.partSpacing) {
            messageBodyContent(
                displayBody: sanitizedBody,
                isMutedProse: message.role == .system,
                insideBorderedSurface: false
            )
            .environment(\.messageSelectionQuote, message.isStreaming ? nil : selectionQuote(of: sanitizedBody))
            .environment(\.messageBubbleMenu, message.isStreaming || showsAssistantMeta ? nil : wordsMenu(actionText: sanitizedBody))
            .threadMessageAttachments(
                message.attachments,
                threadRef: activeThreadRef,
                inlineAttachmentIDs: message.inlineAttachmentIDs
            )
            .accessibilityAction(named: Text(localized("Copy"))) {
                if !message.isStreaming { copyMessageText(sanitizedBody) }
            }
            .accessibilityAction(named: Text(localized("Select text"))) {
                let trimmed = sanitizedBody.trimmingCharacters(in: .whitespacesAndNewlines)
                if !message.isStreaming, !trimmed.isEmpty { selectedTextForSheet = InlineMarkScanner.strip(sanitizedBody) }
            }
            .sheet(isPresented: Binding(get: { selectedTextForSheet != nil }, set: { if !$0 { selectedTextForSheet = nil } })) {
                GoatBotSelectTextSheet(text: selectedTextForSheet ?? "") { selectedTextForSheet = nil }
            }
            #if canImport(UIKit)
            .sheet(isPresented: Binding(get: { sharedTextForSheet != nil }, set: { if !$0 { sharedTextForSheet = nil } })) {
                GoatBotShareSheet(text: sharedTextForSheet ?? "")
            }
            #endif
            .threadResponseReader(isPresented: $isReadingFromMenu, text: sanitizedBody)

            ThreadReadAloudStatus(messageID: message.id)

            // Pending approvals and questions sit above the composer (ThreadPendingRequestsView), as in RN.
            // Tool calls and the diff preview render as work-log rows before the reply (ThreadFeedPresenter).
            if message.steer == .cutOff { ThreadSteerBadgeView(steer: .cutOff) }
            SecretReceiptRow(card: message.secretRequest, environmentID: activeThreadRef?.environmentId)
            // Only the settled last reply of a turn has a footer. A reply in the middle of a turn and a system message have none:
            // a long press selects their words, and their actions are in the edit menu and on the words for VoiceOver (`wordsMenu`).
            if !message.isStreaming, showsAssistantMeta {
                ThreadMessageFooterView(
                    alignment: .leading,
                    copyText: sanitizedBody,
                    timestampLabel: ThreadMessageTimestamp.label(for: message),
                    readText: canReadResponse ? sanitizedBody : nil,
                    more: menuActions(role: message.role, actionText: sanitizedBody).isEmpty
                        ? nil : AnyView(moreMenu(role: message.role, actionText: sanitizedBody))
                )
            }
        }
        .padding(.vertical, 2)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func localized(_ english: GoatL10nSourceText) -> String {
        GoatL10n.sourceText(english, locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }

    private var canQuote: Bool { branchHost?.canQuoteReply == true && editQueuedAction == nil && cancelQueuedAction == nil }

    private var quoteTitle: String {
        GoatBotBubbleAction.quoteReply.title(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
    }

    /// Quote reply in the edit menu of selected words, where the message's own menu has it too.
    private func selectionQuote(of text: String) -> MessageSelectionQuote? {
        guard canQuote, let branchHost, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        return MessageSelectionQuote(
            title: quoteTitle, messageID: message.quotableID ?? message.id, message: InlineMarkScanner.strip(text), chat: ObjectIdentifier(branchHost)
        ) { [weak branchHost, haptics, message] whole, selected in
            haptics?.selectionTick()
            branchHost?.quoteReply(to: message, text: whole, selected: selected)
        }
    }

    private func menuEditRunID(_ role: ThreadMessageRole) -> String? {
        role == .user && branchHost?.canUseBranchControls == true ? branchHost?.branchEditRunID(forMessageID: message.id) : nil
    }

    /// The actions of a message without a footer, such as a reply in the middle of a turn. It has no ellipsis, so they are in the
    /// edit menu of its selected words, and VoiceOver finds them on the words, as with a bot bubble without an ellipsis.
    private func wordsMenu(actionText source: String) -> MessageBubbleMenu? {
        let actions = menuActions(role: message.role, actionText: source).compactMap(Self.bubbleAction)
        guard !actions.isEmpty else { return nil }
        let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let key = MessageMenuKey(
            chat: branchHost.map { ObjectIdentifier($0) }, id: message.id, text: source, actions: actions.map(\.rawValue), locale: language
        )
        return MessageBubbleMenu(key: key, actions: actions) { action in
            let actionText = InlineMarkScanner.strip(source)
            switch action {
            case .copy: copyMessageText(actionText)
            case .selectText: selectedTextForSheet = actionText
            case .share: sharedTextForSheet = actionText
            case .quoteReply:
                haptics?.selectionTick()
                branchHost?.quoteReply(to: message, text: actionText)
            case .report:
                Task { await problemReporter?.start(.reply(actionText, provider: branchHost?.aiDataRecipient.provider), locale: language) }
            case .retry, .edit, .cancelQueued, .delete: break
            }
        }
    }

    /// The thread actions a bubble menu has too. Read aloud, Fork and Read stay in the footer of the last reply of the turn.
    static func bubbleAction(_ action: ThreadMessageContextAction) -> GoatBotBubbleAction? {
        switch action {
        case .copy: .copy
        case .selectText: .selectText
        case .share: .share
        case .quoteReply: .quoteReply
        case .report: .report
        case .readAloud, .copyPromptLink, .editMessage, .fork, .read, .editQueued, .promoteQueued, .moveQueuedUp, .moveQueuedDown,
             .cancelQueued: nil
        }
    }

    private func menuActions(role: ThreadMessageRole, actionText: String) -> [ThreadMessageContextAction] {
        ThreadMessageContextMenuSpec.actions(
            role: role,
            text: actionText,
            hasFork: forkAction != nil,
            canRead: canReadResponse,
            canQuote: canQuote,
            canReadAloud: true,
            hasEditMessage: menuEditRunID(role) != nil,
            hasEditQueued: editQueuedAction != nil,
            hasPromoteQueued: promoteQueuedAction != nil,
            hasMoveQueuedUp: moveQueuedUpAction != nil,
            hasMoveQueuedDown: moveQueuedDownAction != nil,
            hasCancelQueued: cancelQueuedAction != nil
        )
    }

    @ViewBuilder
    private func moreMenu(role: ThreadMessageRole, actionText: String) -> some View {
        let actions = menuActions(role: role, actionText: actionText)
        if !actions.isEmpty {
            MessageMoreMenu { menuItems(actions, role: role, actionText: actionText) }
        }
    }

    @ViewBuilder
    private func menuItems(_ actions: [ThreadMessageContextAction], role: ThreadMessageRole, actionText source: String) -> some View {
        let actionText = InlineMarkScanner.strip(source)
        let editRunID = menuEditRunID(role)
        ForEach(actions, id: \.self) { action in
            switch action {
            case .copy:
                Button(localized("Copy"), systemImage: "doc.on.doc") { copyMessageText(actionText) }
            case .selectText:
                Button(localized("Select text"), systemImage: "character.cursor.ibeam") { selectedTextForSheet = actionText }
            case .share:
                ShareLink(localized("Share"), item: actionText)
            case .quoteReply:
                Button(quoteTitle, systemImage: "quote.bubble") {
                    haptics?.selectionTick()
                    branchHost?.quoteReply(to: message, text: actionText)
                }
            case .readAloud:
                ThreadReadAloudMenuButton(messageID: message.id, threadID: branchHost?.threadID, text: actionText)
            case .copyPromptLink:
                if let link = ThreadPromptLink.link(forMessage: source) {
                    Button(localized("Copy prompt link"), systemImage: "link") { copyMessageText(link) }
                }
            case .editMessage:
                if let editRunID {
                    Button(ThreadBranchL10n.edit(GoatL10n.effectiveTypographyLocale(environmentLocale: locale)), systemImage: "pencil") {
                        haptics?.selectionTick()
                        branchHost?.beginRewindEdit(targetRunID: editRunID, message: message)
                    }
                }
            case .fork:
                if let forkAction {
                    Button(localized("Fork from this response"), systemImage: "arrow.triangle.branch") {
                        haptics?.selectionTick()
                        forkAction()
                    }
                    .disabled(isForkBusy)
                }
            case .read:
                Button(localized("Read"), systemImage: "book") { isReadingFromMenu = true }
            case .report:
                let language = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
                Button(AppStoreComplianceL10n.report(language), systemImage: "flag") {
                    Task { await problemReporter?.start(.reply(actionText, provider: branchHost?.aiDataRecipient.provider), locale: language) }
                }
            case .editQueued:
                if let editQueuedAction {
                    Button(localized("Edit pending message"), systemImage: "pencil") {
                        haptics?.selectionTick()
                        editQueuedAction()
                    }
                }
            case .promoteQueued:
                if let promoteQueuedAction {
                    Button(localized("Steer now"), systemImage: "arrow.turn.left.up") {
                        haptics?.selectionTick()
                        promoteQueuedAction()
                    }
                }
            case .moveQueuedUp:
                if let moveQueuedUpAction {
                    Button(localized("Move up"), systemImage: "chevron.up") {
                        haptics?.selectionTick()
                        moveQueuedUpAction()
                    }
                }
            case .moveQueuedDown:
                if let moveQueuedDownAction {
                    Button(localized("Move down"), systemImage: "chevron.down") {
                        haptics?.selectionTick()
                        moveQueuedDownAction()
                    }
                }
            case .cancelQueued:
                if let cancelQueuedAction {
                    Button(localized("Cancel queued message"), systemImage: "trash", role: .destructive) {
                        haptics?.selectionTick()
                        cancelQueuedAction()
                    }
                }
            }
        }
    }

    private func copyMessageText(_ value: String) {
        let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        ThreadMessageClipboard.copy(value)
        haptics?.selectionTick()
    }

    /// Returns attachments rendered on a message card across all roles (`.user`, `.assistant`, `.tool`, `.system`),
    /// excluding any IDs already rendered inline inside markdown prose (`P0-15`).
    public nonisolated static func visibleAttachments(for message: ThreadMessageItem) -> [ThreadMessageAttachment] {
        guard !message.attachments.isEmpty else { return [] }
        let inlineIDs = message.inlineAttachmentIDs
        guard !inlineIDs.isEmpty else { return message.attachments }
        return message.attachments.filter { !inlineIDs.contains($0.id) }
    }

    @ViewBuilder
    private func messageBodyContent(displayBody: String, isMutedProse: Bool, insideBorderedSurface: Bool) -> some View {
        Group {
            if let streamingTail {
                StreamingMessageTailView(
                    messageID: message.id,
                    fallbackText: displayBody,
                    streamingTail: streamingTail,
                    isStreaming: message.isStreaming
                )
            } else if message.isStreaming, message.role == .assistant {
                ThreadMarkdownRendererView(blocks: MarkdownBlockParser.parseCached(InlineMarkScanner.live(displayBody)),
                                           trailingFenceOpen: ThreadRichFenceRoute.endsInsideOpenFence(displayBody))
            } else if !displayBody.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                ThreadMarkdownRendererView(
                    markdown: displayBody,
                    isMutedProse: isMutedProse,
                    insideBorderedSurface: insideBorderedSurface
                )
            }
        }
        // RN pages every image of the message in the viewer (MessageImageGalleryScope.tsx:17-40).
        .environment(
            \.threadMessageImageGroup,
            (message.isStreaming || !displayBody.contains("![")) ? [] : ThreadMarkdownImage.all(in: displayBody)
        )
        // GenUI cards in replies only, never in user bubbles (RN UserMessageContent.tsx:167,198). Their buttons send, submit
        // and fill the composer, as on the web (GenUiCardHost.tsx:41-60).
        .environment(\.genUiHost, Self.genUiHost(role: message.role, openFile: openFeedFile, thread: branchHost))
    }

    /// The GenUI host for a message body: replies get cards that act on their thread, and everything else keeps fences.
    static func genUiHost(
        role: ThreadMessageRole, openFile: (@MainActor @Sendable (String, Int?) -> Void)?, thread: ThreadDetailViewModel? = nil
    ) -> GenUiHostActions? {
        guard role == .assistant else { return nil }
        return thread?.genUiActions(openFile: openFile) ?? GenUiHostActions(openFile: openFile)
    }

    public nonisolated static func primaryActionColors(
        palette: GoatColorPalette,
        isDisabled: Bool
    ) -> (foreground: GoatHexColor, background: GoatHexColor) {
        if isDisabled {
            return (foreground: palette.foregroundMuted, background: ThreadRNFeedStyle.cardTonalActionBg(for: palette))
        }
        return (foreground: palette.primaryForeground, background: palette.primary)
    }

    /// Opaque accessible monochrome colors for secondary inline card actions (Deny / quick options).
    public nonisolated static func secondaryActionColors(
        palette: GoatColorPalette,
        isDisabled: Bool
    ) -> (foreground: GoatHexColor, background: GoatHexColor) {
        let tonalBg = ThreadRNFeedStyle.cardTonalActionBg(for: palette)
        if isDisabled {
            return (foreground: palette.foregroundMuted, background: tonalBg)
        }
        return (foreground: palette.foreground, background: tonalBg)
    }
}

