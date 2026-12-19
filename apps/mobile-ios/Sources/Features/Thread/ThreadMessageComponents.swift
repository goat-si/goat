import SwiftUI

/// Dedicated lightweight leaf view isolating streaming token text updates from ancestor feed layout.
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
        let activeText = (streamingTail.messageID == messageID && !streamingTail.text.isEmpty)
            ? streamingTail.text
            : fallbackText
        VStack(alignment: .leading, spacing: 6) {
            ThreadMarkdownRendererView(markdown: activeText)
            if isStreaming {
                HStack(spacing: 6) {
                    Circle()
                        .fill(palette.statusOnline.color)
                        .frame(width: 7, height: 7)
                    Text("Streaming response")
                        .font(GoatTokens.Typography.badge)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
        }
    }
}

/// Collapsible tool-call card displaying status, tabular duration, arguments, and output.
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
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(palette.iconMuted.color)
                }
                .padding(.horizontal, 12)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            if isExpanded {
                Divider().overlay(palette.border.color)
                VStack(alignment: .leading, spacing: 6) {
                    if !toolCall.argumentsPreview.isEmpty {
                        Text("Args: \(toolCall.argumentsPreview)")
                            .font(GoatTokens.Typography.mono)
                            .foregroundStyle(palette.foregroundMuted.color)
                    }
                    if !toolCall.outputPreview.isEmpty {
                        Text(toolCall.outputPreview)
                            .font(GoatTokens.Typography.mono)
                            .foregroundStyle(palette.foreground.color)
                            .textSelection(.enabled)
                    }
                }
                .padding(12)
            }
        }
        .background(palette.groupedCard.color)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private var statusSymbol: String {
        switch toolCall.status {
        case .running:
            return "bolt.circle"
        case .succeeded:
            return "checkmark.circle"
        case .failed:
            return "xmark.circle"
        }
    }

    private var statusColor: Color {
        switch toolCall.status {
        case .running:
            return palette.attention.color
        case .succeeded:
            return palette.statusOnline.color
        case .failed:
            return palette.danger.color
        }
    }
}

/// Interactive thread message card hosting markdown/leaf stream, tool calls, diffs,
/// inline approvals, and `request.ask` prompts.
public struct ThreadMessageCardView: View {
    @Environment(\.goatPalette) private var palette
    public let message: ThreadMessageItem
    public let streamingTail: ThreadStreamingTailStore?
    @Binding public var askDraftText: String
    public let onResolveApproval: (String, InboxDecisionAction) -> Void
    public let onAnswerAsk: (String, String) -> Void

    public init(
        message: ThreadMessageItem,
        streamingTail: ThreadStreamingTailStore?,
        askDraftText: Binding<String>,
        onResolveApproval: @escaping (String, InboxDecisionAction) -> Void,
        onAnswerAsk: @escaping (String, String) -> Void
    ) {
        self.message = message
        self.streamingTail = streamingTail
        self._askDraftText = askDraftText
        self.onResolveApproval = onResolveApproval
        self.onAnswerAsk = onAnswerAsk
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(message.authorLabel)
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
                Spacer()
                Text(message.timestampLabel)
                    .font(GoatTokens.Typography.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
            }

            if let streamingTail {
                StreamingMessageTailView(
                    messageID: message.id,
                    fallbackText: message.body,
                    streamingTail: streamingTail,
                    isStreaming: message.isStreaming
                )
            } else {
                ThreadMarkdownRendererView(markdown: message.body)
            }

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
        }
        .padding(GoatTokens.Layout.cardPadding)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(message.role == .user ? palette.groupedCard.color : palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: GoatTokens.Radius.card, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private func inlineApprovalCard(_ approval: ThreadInlineApprovalCard) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Image(systemName: "checkmark.shield")
                    .foregroundStyle(palette.attention.color)
                Text(approval.title)
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
                if approval.requiresBiometricApproval {
                    Image(systemName: "faceid")
                        .font(.system(size: 12))
                        .foregroundStyle(palette.iconMuted.color)
                }
            }
            Text(approval.summary)
                .font(GoatTokens.Typography.caption)
                .foregroundStyle(palette.foregroundMuted.color)

            if let resolution = approval.resolutionLabel {
                Text(resolution)
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.statusOnline.color)
            } else {
                HStack(spacing: 8) {
                    GoatPrimaryButton("Approve", isFullWidth: true) {
                        onResolveApproval(approval.decisionID, .approve)
                    }
                    GoatSecondaryButton("Deny", isFullWidth: true) {
                        onResolveApproval(approval.decisionID, .deny)
                    }
                }
            }
        }
        .padding(12)
        .background(palette.screen.color)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }

    private func inlineAskCard(_ ask: ThreadAskRequestCard) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 6) {
                Image(systemName: "questionmark.bubble")
                    .foregroundStyle(palette.attention.color)
                Text(ask.question)
                    .font(GoatTokens.Typography.sectionTitle)
                    .foregroundStyle(palette.foreground.color)
            }

            if let answered = ask.answeredText {
                Text("Answered: \(answered)")
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.statusOnline.color)
            } else {
                if !ask.options.isEmpty {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(ask.options, id: \.self) { option in
                                GoatSecondaryButton(option) {
                                    onAnswerAsk(ask.decisionID, option)
                                }
                            }
                        }
                    }
                }
                if ask.allowCustomAnswer {
                    HStack(spacing: 8) {
                        TextField("Custom answer...", text: $askDraftText)
                            .font(GoatTokens.Typography.body)
                            .foregroundStyle(palette.foreground.color)
                            .padding(.horizontal, 12)
                            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                            .background(palette.groupedCard.color)
                            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 12, style: .continuous)
                                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                            )
                        GoatPrimaryButton(
                            "Send",
                            isDisabled: askDraftText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                        ) {
                            onAnswerAsk(ask.decisionID, askDraftText)
                        }
                    }
                }
            }
        }
        .padding(12)
        .background(palette.screen.color)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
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
