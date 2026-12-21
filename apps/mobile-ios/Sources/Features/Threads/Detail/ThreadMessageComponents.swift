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
            let sanitized = ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(rawText)
            let blocks: [MarkdownBlock] = (usesLiveTail && sanitized == rawText)
                ? streamingTail.renderedBlocks
                : MarkdownBlockParser.parseCached(sanitized)
            let open = (usesLiveTail && sanitized == rawText)
                ? streamingTail.isInsideOpenFence
                : ThreadRichFenceRoute.endsInsideOpenFence(sanitized)
            if !sanitized.isEmpty {
                ThreadMarkdownRendererView(blocks: blocks, trailingFenceOpen: isStreaming && open)
            }
        }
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
    @Environment(\.goatOpenFeedFile) private var openFeedFile
    @Environment(\.goatActiveThreadRef) private var activeThreadRef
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
        scheduledTaskTitle: String? = nil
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
        if (message.role == .system || message.role == .user),
           let remoteReports = ThreadRemoteReportsParser.parse(message.body) {
            ThreadRemoteReportsCardView(parsed: remoteReports)
        } else if message.role == .system,
                  let prWatch = ThreadPrWatchParser.parse(message.body) {
            ThreadPrWatchEventRowView(
                wake: prWatch,
                timestampLabel: ThreadMessageTimestamp.label(for: message)
            )
        } else if message.role == .system,
                  let boardWake = ThreadBoardWakeParser.parse(message.body) {
            ThreadBoardWakeEventRowView(
                wake: boardWake,
                timestampLabel: ThreadMessageTimestamp.label(for: message)
            )
        } else if let automation = ThreadAutomationMessageClassifier.classifyAutomation(
            message: message,
            taskTitle: resolvedScheduledTaskTitle
        ) {
            ThreadAutomationMessageRowView(
                presentation: automation,
                timestampLabel: ThreadMessageTimestamp.label(for: message),
                attachments: message.attachments,
                inlineAttachmentIDs: message.inlineAttachmentIDs,
                expanded: foldedRowExpandedBinding
            )
        } else if let delivery = ThreadInternalDeliveryClassifier.classify(message: message)
                    ?? ThreadAutomationMessageClassifier.classifyAgentDelivery(message: message) {
            ThreadInternalDeliveryCardView(
                presentation: delivery,
                timestampLabel: ThreadMessageTimestamp.label(for: message),
                attachments: message.attachments,
                inlineAttachmentIDs: message.inlineAttachmentIDs,
                threadRef: activeThreadRef,
                expanded: foldedRowExpandedBinding
            )
        } else {
            switch ThreadMessageSurfaceTier.tier(for: message.role) {
            case .l2UserBubble:
                userBubbleBody
            case .l1FlatCanvas:
                flatCanvasBody
            }
        }
    }

    private var userBubbleBody: some View {
        VStack(alignment: .trailing, spacing: 2) {
            UserBubbleShrinkWrapLayout(
                maxWidthFraction: ThreadRNFeedStyle.userBubbleMaxWidthFraction,
                fallbackMaxWidth: ThreadRNFeedStyle.userBubbleFallbackMaxWidth
            ) {
                messageBodyContent(isMutedProse: false, insideBorderedSurface: true)
                    .threadMessageAttachments(
                        message.attachments,
                        threadRef: activeThreadRef,
                        inlineAttachmentIDs: message.inlineAttachmentIDs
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
            }

            ThreadMessageFooterView(
                alignment: .trailing,
                copyText: message.body,
                timestampLabel: ThreadMessageTimestamp.label(for: message)
            )
            if case .queued(let entry) = message.localTime {
                QueuedMessageWaitReasonView(entry: entry, onRetry: onRetryQueued.map { retry in { retry(entry.id) } })
            }
        }
        .frame(maxWidth: .infinity, alignment: .trailing)
    }

    private var flatCanvasBody: some View {
        let copyableBody = (message.role == .assistant || message.role == .system)
            ? ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(message.body)
            : message.body
        return VStack(alignment: .leading, spacing: 10) {
            messageBodyContent(
                isMutedProse: message.role == .system,
                insideBorderedSurface: false
            )
            .threadMessageAttachments(
                message.attachments,
                threadRef: activeThreadRef,
                inlineAttachmentIDs: message.inlineAttachmentIDs
            )

            // Pending approvals and questions sit above the composer (ThreadPendingRequestsView), as in RN.
            // Tool calls and the diff preview render as work-log rows before the reply (ThreadFeedPresenter).
            if !message.isStreaming, showsAssistantMeta {
                ThreadMessageFooterView(
                    alignment: .leading,
                    copyText: copyableBody,
                    timestampLabel: ThreadMessageTimestamp.label(for: message),
                    readText: canReadResponse ? copyableBody : nil
                )
            }
        }
        .padding(.vertical, 2)
        .frame(maxWidth: .infinity, alignment: .leading)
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
    private func messageBodyContent(isMutedProse: Bool, insideBorderedSurface: Bool) -> some View {
        let displayBody = (message.role == .assistant || message.role == .system)
            ? ThreadRemoteReportsParser.sanitizeLeakedProtocolTags(message.body)
            : message.body
        Group {
            if let streamingTail {
                StreamingMessageTailView(
                    messageID: message.id,
                    fallbackText: displayBody,
                    streamingTail: streamingTail,
                    isStreaming: message.isStreaming
                )
            } else if message.isStreaming, message.role == .assistant {
                ThreadMarkdownRendererView(blocks: MarkdownBlockParser.parseCached(displayBody),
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
        // GenUI cards in replies only, never in user bubbles (RN UserMessageContent.tsx:167,198). A thread reply wires only
        // open_file (AssistantMarkdownBlocks.tsx:260), so send, submit and command buttons render disabled here.
        .environment(\.genUiHost, Self.genUiHost(role: message.role, openFile: openFeedFile))
    }

    /// The GenUI host for a message body: replies get cards that can open thread files; everything else keeps fences.
    static func genUiHost(role: ThreadMessageRole, openFile: (@MainActor @Sendable (String, Int?) -> Void)?) -> GenUiHostActions? {
        role == .assistant ? GenUiHostActions(openFile: openFile) : nil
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

