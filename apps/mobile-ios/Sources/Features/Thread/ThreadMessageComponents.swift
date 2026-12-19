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
        let containerWidth = proposal.width
        let maxBubbleWidth = containerWidth.map { max(1, floor($0 * maxWidthFraction)) } ?? fallbackMaxWidth
        let measured = bubble.sizeThatFits(ProposedViewSize(width: maxBubbleWidth, height: nil))
        let clampedBubbleWidth = min(maxBubbleWidth, measured.width)
        return CGSize(width: containerWidth ?? clampedBubbleWidth, height: measured.height)
    }

    public func placeSubviews(
        in bounds: CGRect,
        proposal: ProposedViewSize,
        subviews: Subviews,
        cache: inout ()
    ) {
        guard let bubble = subviews.first else { return }
        let maxBubbleWidth = max(1, floor(bounds.width * maxWidthFraction))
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

/// Quiet 1:1 RN `FeedMessageFooter` (`height: 30pt`): `13pt` icon-only actions (Copy) +
/// `12pt` medium `tabular-nums` timestamp in secondary ink, trailing for user and leading for assistant.
private struct ThreadMessageFooterView: View {
    @Environment(\.goatPalette) private var palette
    let alignment: HorizontalAlignment
    let copyText: String
    let timestampLabel: String
    @State private var didCopy: Bool = false

    private var hasCopyableText: Bool {
        !copyText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private var hasTimestamp: Bool {
        !timestampLabel.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var body: some View {
        if hasCopyableText || hasTimestamp {
            let iconColor = ThreadRNFeedStyle.footerIconSubtle(for: palette).color
            let metaColor = ThreadRNFeedStyle.footerSecondaryInk(for: palette).color

            HStack(spacing: 4) {
                if alignment == .trailing {
                    Spacer(minLength: 0)
                }

                if hasCopyableText {
                    Button {
                        copyToClipboard(copyText)
                        didCopy = true
                    } label: {
                        Image(systemName: didCopy ? "checkmark" : "doc.on.doc")
                            .font(.system(size: ThreadRNFeedStyle.messageFooterIconSize, weight: .regular))
                            .foregroundStyle(iconColor)
                            .frame(width: 28, height: ThreadRNFeedStyle.messageFooterHeight)
                            .contentShape(Rectangle().inset(by: -7))
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(didCopy ? "Copied message" : "Copy message")
                }

                if hasTimestamp {
                    Text(timestampLabel)
                        .font(ThreadRNFeedStyle.footerTimestampFont)
                        .foregroundStyle(metaColor)
                        .goatTabularDigits()
                        .lineLimit(1)
                }

                if alignment == .leading {
                    Spacer(minLength: 0)
                }
            }
            .frame(maxWidth: .infinity)
            .frame(height: ThreadRNFeedStyle.messageFooterHeight)
            .task(id: didCopy) {
                guard didCopy else { return }
                try? await Task.sleep(for: .seconds(1.2))
                if !Task.isCancelled {
                    didCopy = false
                }
            }
        }
    }

    private func copyToClipboard(_ value: String) {
        #if canImport(UIKit)
        UIPasteboard.general.string = value
        #elseif canImport(AppKit)
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(value, forType: .string)
        #endif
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
        VStack(alignment: .leading, spacing: 6) {
            if usesLiveTail {
                ThreadMarkdownRendererView(blocks: streamingTail.renderedBlocks)
            } else if !fallbackText.isEmpty {
                ThreadMarkdownRendererView(markdown: fallbackText)
            }
            if isStreaming {
                // Monochrome streaming indicator (PHIL-03 / §1.2: zero raw green dot) with pinned height
                HStack(spacing: 6) {
                    Circle()
                        .fill(palette.foregroundMuted.color)
                        .frame(width: 6, height: 6)
                    Text("Streaming response")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .frame(minHeight: 20, alignment: .leading)
                .accessibilityElement(children: .combine)
                .accessibilityLabel("Streaming response")
            }
        }
    }
}

/// Single-layer collapsible tool-call card displaying monochrome status, tabular duration,
/// arguments, and output (`PHIL-01`, `PHIL-02`, `PHIL-03`: danger reserved strictly for `.failed`).
public struct ThreadToolCallCardView: View {
    @Environment(\.goatPalette) private var palette
    public let toolCall: ThreadToolCallCard
    @State private var isExpanded: Bool = false

    public init(toolCall: ThreadToolCallCard) {
        self.toolCall = toolCall
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Button {
                isExpanded.toggle()
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: statusSymbol)
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(statusColor)
                    Text(toolCall.toolName)
                        .font(GoatTokens.Typography.mono)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                    Spacer()
                    Text(toolCall.durationLabel)
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .goatTabularDigits()
                    Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                }
                .padding(.horizontal, 12)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("\(toolCall.toolName), \(statusAccessibilityLabel), \(toolCall.durationLabel)")
            .accessibilityValue(isExpanded ? "Expanded" : "Collapsed")

            if isExpanded {
                Divider().overlay(ThreadRNFeedStyle.subtleBorder(for: palette).color)
                VStack(alignment: .leading, spacing: 6) {
                    if !toolCall.argumentsPreview.isEmpty {
                        Text("Args: \(toolCall.argumentsPreview)")
                            .font(ThreadRNFeedStyle.codeFont)
                            .lineSpacing(ThreadRNFeedStyle.codeLineSpacing)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .textSelection(.enabled)
                    }
                    if !toolCall.outputPreview.isEmpty {
                        ScrollView(.horizontal, showsIndicators: false) {
                            Text(toolCall.outputPreview)
                                .font(ThreadRNFeedStyle.codeFont)
                                .lineSpacing(ThreadRNFeedStyle.codeLineSpacing)
                                .foregroundStyle(palette.foreground.color)
                                .multilineTextAlignment(.leading)
                                .fixedSize(horizontal: true, vertical: true)
                                .textSelection(.enabled)
                                .padding(.vertical, 8)
                                .padding(.horizontal, 10)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(ThreadRNFeedStyle.mdCodeBg(for: palette).color)
                        .clipShape(RoundedRectangle(cornerRadius: ThreadRNFeedStyle.codeBlockCornerRadius, style: .continuous))
                    }
                }
                .padding(12)
            }
        }
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: ThreadRNFeedStyle.toolCardCornerRadius, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: ThreadRNFeedStyle.toolCardCornerRadius, style: .continuous)
                .strokeBorder(ThreadRNFeedStyle.subtleBorder(for: palette).color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private var statusSymbol: String {
        switch toolCall.status {
        case .running:
            return "clock"
        case .succeeded:
            return "checkmark.circle"
        case .failed:
            return "xmark.circle"
        }
    }

    private var statusColor: Color {
        switch toolCall.status {
        case .running:
            return palette.foreground.color
        case .succeeded:
            return palette.iconMuted.color
        case .failed:
            return palette.danger.color
        }
    }

    private var statusAccessibilityLabel: String {
        switch toolCall.status {
        case .running:
            return "running"
        case .succeeded:
            return "completed"
        case .failed:
            return "failed"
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
public struct ThreadMessageCardView: View {
    @Environment(\.goatPalette) private var palette
    public let message: ThreadMessageItem
    public let streamingTail: ThreadStreamingTailStore?
    @Binding public var askDraftText: String
    public let isDecisionInFlight: Bool
    public let onResolveApproval: (String, InboxDecisionAction) -> Void
    public let onAnswerAsk: (String, String) -> Void

    public init(
        message: ThreadMessageItem,
        streamingTail: ThreadStreamingTailStore?,
        askDraftText: Binding<String>,
        isDecisionInFlight: Bool = false,
        onResolveApproval: @escaping (String, InboxDecisionAction) -> Void,
        onAnswerAsk: @escaping (String, String) -> Void
    ) {
        self.message = message
        self.streamingTail = streamingTail
        self._askDraftText = askDraftText
        self.isDecisionInFlight = isDecisionInFlight
        self.onResolveApproval = onResolveApproval
        self.onAnswerAsk = onAnswerAsk
    }

    public var body: some View {
        switch ThreadMessageSurfaceTier.tier(for: message.role) {
        case .l2UserBubble:
            userBubbleBody
        case .l1FlatCanvas:
            flatCanvasBody
        }
    }

    private var userBubbleBody: some View {
        VStack(alignment: .trailing, spacing: 2) {
            UserBubbleShrinkWrapLayout(
                maxWidthFraction: ThreadRNFeedStyle.userBubbleMaxWidthFraction,
                fallbackMaxWidth: ThreadRNFeedStyle.userBubbleFallbackMaxWidth
            ) {
                messageBodyContent(isMutedProse: false, insideBorderedSurface: true)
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
                timestampLabel: message.timestampLabel
            )
        }
        .frame(maxWidth: .infinity, alignment: .trailing)
    }

    private var flatCanvasBody: some View {
        VStack(alignment: .leading, spacing: 10) {
            messageBodyContent(isMutedProse: message.role == .system, insideBorderedSurface: false)

            ForEach(message.toolCalls) { toolCall in
                ThreadToolCallCardView(toolCall: toolCall)
            }

            if let diff = message.diffPreview {
                ThreadDiffPreviewCard(diff: diff)
            }

            if let approval = message.inlineApproval {
                inlineApprovalCard(approval)
            }

            if let ask = message.askRequest {
                inlineAskCard(ask)
            }

            if !message.isStreaming {
                ThreadMessageFooterView(
                    alignment: .leading,
                    copyText: message.body,
                    timestampLabel: message.timestampLabel
                )
            }
        }
        .padding(.vertical, 2)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder
    private func messageBodyContent(isMutedProse: Bool, insideBorderedSurface: Bool) -> some View {
        if let streamingTail {
            StreamingMessageTailView(
                messageID: message.id,
                fallbackText: message.body,
                streamingTail: streamingTail,
                isStreaming: message.isStreaming
            )
        } else if !message.body.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            ThreadMarkdownRendererView(
                markdown: message.body,
                isMutedProse: isMutedProse,
                insideBorderedSurface: insideBorderedSurface
            )
        }
    }

    private func inlineApprovalCard(_ approval: ThreadInlineApprovalCard) -> some View {
        let isBusy = isDecisionInFlight
            || ThreadDecisionInFlightBridge.shared.isDecisionInFlight(approval.decisionID)
        let resolvedTone = approval.resolutionLabel.map {
            ThreadApprovalResolutionTone.classify(resolutionLabel: $0)
        }
        let headerIconColor: Color = {
            guard let tone = resolvedTone else {
                return palette.attention.color
            }
            switch tone {
            case .neutralResolved:
                return palette.iconMuted.color
            case .dangerDenied:
                return palette.danger.color
            }
        }()

        return VStack(alignment: .leading, spacing: 12) {
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 6) {
                    Image(systemName: "checkmark.shield")
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(headerIconColor)
                    Text(approval.resolutionLabel == nil ? "Approval needed" : "Approval")
                        .font(ThreadRNFeedStyle.footerTimestampFont)
                        .foregroundStyle(headerIconColor)
                    if approval.requiresBiometricApproval && approval.resolutionLabel == nil {
                        Image(systemName: "faceid")
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(palette.iconMuted.color)
                            .accessibilityLabel("Requires biometric authentication")
                    }
                }
                Text(approval.title)
                    .font(Font.system(size: 17, weight: .semibold, design: .default))
                    .foregroundStyle(palette.foreground.color)
            }

            Text(approval.summary)
                .font(Font.system(size: 14, weight: .regular, design: .default))
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: false, vertical: true)

            if let resolution = approval.resolutionLabel {
                let resolutionColor: Color = resolvedTone == .dangerDenied
                    ? palette.danger.color
                    : palette.foregroundMuted.color
                Text(resolution)
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(resolutionColor)
            } else {
                // Single-layer RN controls inside 20pt cardAlt: opaque monochrome primary + borderless tonal secondary
                // Preserves Wave 7D's opaque 5.9:1 / 5.4:1 accessible disabled tokens (zero .opacity(0.45)).
                let approveColors = Self.primaryActionColors(palette: palette, isDisabled: isBusy)
                let denyColors = Self.secondaryActionColors(palette: palette, isDisabled: isBusy)
                HStack(spacing: 8) {
                    Button {
                        onResolveApproval(approval.decisionID, .approve)
                    } label: {
                        Text("Approve")
                            .font(GoatTokens.Typography.pill)
                            .foregroundStyle(approveColors.foreground.color)
                            .padding(.horizontal, 14)
                            .frame(maxWidth: .infinity)
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                            .background(approveColors.background.color)
                            .clipShape(
                                RoundedRectangle(
                                    cornerRadius: ThreadRNFeedStyle.decisionControlCornerRadius,
                                    style: .continuous
                                )
                            )
                    }
                    .buttonStyle(.plain)
                    .disabled(isBusy)

                    Button {
                        onResolveApproval(approval.decisionID, .deny)
                    } label: {
                        Text("Deny")
                            .font(GoatTokens.Typography.pill)
                            .foregroundStyle(denyColors.foreground.color)
                            .padding(.horizontal, 14)
                            .frame(maxWidth: .infinity)
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                            .background(denyColors.background.color)
                            .clipShape(
                                RoundedRectangle(
                                    cornerRadius: ThreadRNFeedStyle.decisionControlCornerRadius,
                                    style: .continuous
                                )
                            )
                    }
                    .buttonStyle(.plain)
                    .disabled(isBusy)
                }
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(ThreadRNFeedStyle.cardAlt(for: palette).color)
        .clipShape(
            RoundedRectangle(
                cornerRadius: ThreadRNFeedStyle.decisionCardCornerRadius,
                style: .continuous
            )
        )
        .overlay(
            RoundedRectangle(
                cornerRadius: ThreadRNFeedStyle.decisionCardCornerRadius,
                style: .continuous
            )
            .strokeBorder(
                ThreadRNFeedStyle.subtleBorder(for: palette).color,
                lineWidth: GoatTokens.Layout.borderWidth
            )
        )
    }

    private func inlineAskCard(_ ask: ThreadAskRequestCard) -> some View {
        let isBusy = isDecisionInFlight
            || ThreadDecisionInFlightBridge.shared.isDecisionInFlight(ask.decisionID)
        let isAnswered = ask.answeredText != nil
        let isSendDisabled = isBusy
            || askDraftText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty

        return VStack(alignment: .leading, spacing: 12) {
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 6) {
                    Image(systemName: "questionmark.bubble")
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(isAnswered ? palette.iconMuted.color : palette.attention.color)
                    Text(isAnswered ? "Answered" : "User input needed")
                        .font(ThreadRNFeedStyle.footerTimestampFont)
                        .foregroundStyle(isAnswered ? palette.foregroundMuted.color : palette.attention.color)
                }
                Text(ask.question)
                    .font(Font.system(size: 17, weight: .semibold, design: .default))
                    .foregroundStyle(palette.foreground.color)
                    .fixedSize(horizontal: false, vertical: true)
            }

            if let answered = ask.answeredText {
                // Calm neutral ink, full multi-line wrapping (never bright green, never clipped)
                Text("Answered: \(answered)")
                    .font(Font.system(size: 14, weight: .regular, design: .default))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .fixedSize(horizontal: false, vertical: true)
            } else {
                if !ask.options.isEmpty {
                    // Single-layer 16pt borderless tonal option tiles (matches RN PendingUserInputBody rounded-2xl)
                    let optionColors = Self.secondaryActionColors(palette: palette, isDisabled: isBusy)
                    VStack(alignment: .leading, spacing: 8) {
                        ForEach(ask.options, id: \.self) { option in
                            Button {
                                onAnswerAsk(ask.decisionID, option)
                            } label: {
                                Text(option)
                                    .font(Font.system(size: 15, weight: .medium, design: .default))
                                    .foregroundStyle(optionColors.foreground.color)
                                    .multilineTextAlignment(.leading)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                    .padding(.horizontal, 14)
                                    .padding(.vertical, 10)
                                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                    .background(optionColors.background.color)
                                    .clipShape(
                                        RoundedRectangle(
                                            cornerRadius: ThreadRNFeedStyle.decisionControlCornerRadius,
                                            style: .continuous
                                        )
                                    )
                            }
                            .buttonStyle(.plain)
                            .disabled(isBusy)
                        }
                    }
                }
                if ask.allowCustomAnswer {
                    // Single-layer 16pt plain TextField (borderless recessed input) + 16pt opaque Send CTA
                    // Send button preserves Wave 7D's opaque 5.9:1 / 5.4:1 accessible disabled tokens.
                    let sendColors = Self.primaryActionColors(palette: palette, isDisabled: isSendDisabled)
                    HStack(spacing: 8) {
                        TextField("Or type a custom answer", text: $askDraftText)
                            .textFieldStyle(.plain)
                            .font(ThreadRNFeedStyle.bodyFont)
                            .foregroundStyle(palette.foreground.color)
                            .padding(.horizontal, 14)
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                            .background(ThreadRNFeedStyle.customAnswerInputBg(for: palette).color)
                            .clipShape(
                                RoundedRectangle(
                                    cornerRadius: ThreadRNFeedStyle.decisionControlCornerRadius,
                                    style: .continuous
                                )
                            )
                            .disabled(isBusy)

                        Button {
                            onAnswerAsk(ask.decisionID, askDraftText)
                        } label: {
                            Text("Send")
                                .font(GoatTokens.Typography.pill)
                                .foregroundStyle(sendColors.foreground.color)
                                .padding(.horizontal, 16)
                                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                                .background(sendColors.background.color)
                                .clipShape(
                                    RoundedRectangle(
                                        cornerRadius: ThreadRNFeedStyle.decisionControlCornerRadius,
                                        style: .continuous
                                    )
                                )
                        }
                        .buttonStyle(.plain)
                        .disabled(isSendDisabled)
                    }
                }
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(ThreadRNFeedStyle.cardAlt(for: palette).color)
        .clipShape(
            RoundedRectangle(
                cornerRadius: ThreadRNFeedStyle.decisionCardCornerRadius,
                style: .continuous
            )
        )
        .overlay(
            RoundedRectangle(
                cornerRadius: ThreadRNFeedStyle.decisionCardCornerRadius,
                style: .continuous
            )
            .strokeBorder(
                ThreadRNFeedStyle.subtleBorder(for: palette).color,
                lineWidth: GoatTokens.Layout.borderWidth
            )
        )
    }

    /// Opaque accessible monochrome colors for primary inline card actions (Approve / Send),
    /// eliminating `.opacity(0.45)` double-dimming when combined with SwiftUI `.disabled(true)`.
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

/// Floating pill shown when scrolled away from bottom, displaying unread count in tabular digits.
public struct JumpToBottomPill: View {
    @Environment(\.goatPalette) private var palette
    public let unreadCount: Int
    public let action: () -> Void

    public init(unreadCount: Int, action: @escaping () -> Void) {
        self.unreadCount = unreadCount
        self.action = action
    }

    public var body: some View {
        Button(action: action) {
            HStack(spacing: 6) {
                Image(systemName: "arrow.down")
                    .font(.system(size: 13, weight: .semibold))
                if unreadCount > 0 {
                    Text("\(unreadCount) new")
                        .font(GoatTokens.Typography.badge)
                        .goatTabularDigits()
                } else {
                    Text("Latest")
                        .font(GoatTokens.Typography.badge)
                }
            }
            .foregroundStyle(palette.primaryForeground.color)
            .padding(.horizontal, 14)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .background(palette.primary.color)
            .clipShape(Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(unreadCount > 0 ? "Jump to bottom, \(unreadCount) new messages" : "Jump to bottom")
    }
}
