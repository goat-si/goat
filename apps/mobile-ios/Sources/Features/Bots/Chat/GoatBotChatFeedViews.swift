import SwiftUI

/// Direct `ForEach` feed rows without an extra wrapping stack so `GoatBotChatView.liveScrollFeed`
/// can place `LazyVStack` directly inside `ScrollView` (eliminating nested `VStack` -> `LazyVStack`
/// viewport culling bugs on 15-page main-bot histories).
struct GoatBotChatFeedRows: View {
    let viewModel: GoatBotFullViewModel
    let width: CGFloat

    var body: some View {
        ForEach(viewModel.feedItems) { item in
            switch item {
            case .dayStamp(_, let at):
                GoatBotDayStampView(date: at, now: viewModel.currentDate, clock: viewModel.clock)
                    .id(item.id)
            case .row(let row, let position):
                rowView(row, position)
                    .padding(.top, position.rowGap)
                    .id(item.id)
            }
        }
    }

    @ViewBuilder
    private func rowView(_ row: GoatBotChatRow, _ position: GoatBotGroupPosition) -> some View {
        switch row.kind {
        case .bot:
            GoatBotBotReplyView(
                row: row,
                position: position,
                viewModel: viewModel,
                botName: viewModel.bot?.name ?? "",
                clock: viewModel.clock
            )
        case .user:
            GoatBotUserBubbleView(row: row, position: position, maxWidth: width * GoatBotFullMetrics.userBubbleMaxFraction, viewModel: viewModel)
        case .artifact(let artifact):
            VStack(alignment: .leading, spacing: 6) {
                GoatBotArtifactRowView(artifact: artifact) { viewModel.openArtifact(artifact) }
                if position.showsTime {
                    GoatBotTimeCaption(date: row.createdAt, clock: viewModel.clock)
                }
            }
        }
    }
}

/// Feed body wrapper used by eager `staticLayout` headless `ImageRenderer` snapshots.
struct GoatBotChatFeedContent: View {
    let viewModel: GoatBotFullViewModel
    let width: CGFloat
    var isLazy: Bool = true

    var body: some View {
        Group {
            if isLazy {
                LazyVStack(alignment: .leading, spacing: 0) {
                    GoatBotChatFeedRows(viewModel: viewModel, width: width)
                }
            } else {
                VStack(alignment: .leading, spacing: 0) {
                    GoatBotChatFeedRows(viewModel: viewModel, width: width)
                }
            }
        }
        .padding(.horizontal, GoatBotFullMetrics.feedGutter)
    }
}

/// RN GoatBotDayStamp: centered timestamp flanked by subtle horizontal hairlines.
struct GoatBotDayStampView: View {
    @Environment(\.goatPalette) private var palette
    let date: Date
    let now: Date
    let clock: GoatBotClock

    var body: some View {
        let lead = clock.dayLabel(date, now: now)
        HStack(spacing: 12) {
            Rectangle()
                .fill(palette.hairlineColor)
                .frame(height: GoatTokens.Layout.hairlineWidth)
            (Text(lead).fontWeight(.semibold) + Text(lead.isEmpty ? "" : " ") + Text(clock.time(date)))
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
                .fixedSize(horizontal: true, vertical: false)
            Rectangle()
                .fill(palette.hairlineColor)
                .frame(height: GoatTokens.Layout.hairlineWidth)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 16)
    }
}

/// Clock time under the last message of a bot group; spoken as "Sent at {time}" (GoatBotMessageParts.tsx:208-224).
struct GoatBotTimeCaption: View {
    @Environment(\.goatPalette) private var palette
    let date: Date
    let clock: GoatBotClock

    var body: some View {
        let formatted = clock.time(date)
        Text(formatted)
            .font(.caption)
            .foregroundStyle(palette.foregroundMuted.color)
            .accessibilityLabel("Sent at \(formatted)")
    }
}

/// The bot's words, flat on the chat canvas as the native feed draws them (FeedCells.swift:290-318).
struct GoatBotBotReplyView: View {
    @Environment(\.goatPalette) private var palette
    let row: GoatBotChatRow
    let position: GoatBotGroupPosition
    let viewModel: GoatBotFullViewModel
    let botName: String
    let clock: GoatBotClock

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if row.isProactive && (position == .first || position == .single) {
                HStack(spacing: 8) {
                    BotFaceAvatarView(
                        face: viewModel.bot?.face,
                        botID: viewModel.bot?.id ?? "goat",
                        isMain: viewModel.bot?.isMain ?? true,
                        machineID: viewModel.bot?.machineID,
                        size: 20,
                        eyeColor: palette.screen.color,
                        loadAvatar: viewModel.loadAvatar
                    )
                    Text("\(botName) · Update · \(clock.time(row.createdAt))")
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
            content
                .padding(.vertical, GoatBotFullMetrics.assistantVerticalInset)
            if position.showsTime {
                GoatBotTimeCaption(date: row.createdAt, clock: clock)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder
    private var content: some View {
        let ink = row.isFailure ? palette.danger.color : palette.foreground.color
        if let parts = viewModel.cardReplies[row.id] {
            // Keep controls independently accessible. RN omits the message menu for visual replies.
            GoatBotCardReply(
                parts: parts,
                ink: ink,
                host: viewModel.genUiActions,
                isFailure: row.isFailure,
                onOpenThreadReference: { viewModel.navigation.openThread($0) }
            )
            .id(viewModel.generation)
        } else {
            prose(ink: ink)
                .goatBotMessageActions(row.text)
                .accessibilityLabel(row.isFailure ? "Failed: \(row.text)" : row.text)
        }
    }

    @ViewBuilder
    private func prose(ink: Color) -> some View {
        let blocks = viewModel.markdownByRowID[row.id] ?? MarkdownBlockParser.parseCached(row.text)
        if row.isFailure {
            if !blocks.isEmpty {
                GoatBotMarkdownBlocksView(blocks: blocks, ink: ink)
            } else {
                Text(ThreadInlineMarkdownRenderer.attributedString(
                    for: row.text,
                    palette: palette,
                    baseFont: .callout,
                    baseColor: ink
                ))
                .lineSpacing(7)
                .fixedSize(horizontal: false, vertical: true)
            }
        } else if !blocks.isEmpty {
            ThreadMarkdownRendererView(
                blocks: blocks,
                onOpenThreadReference: { viewModel.navigation.openThread($0) }
            )
        } else {
            Text(ThreadInlineMarkdownRenderer.attributedString(
                for: row.text,
                palette: palette,
                baseFont: .callout,
                baseColor: ink
            ))
            .lineSpacing(7)
            .fixedSize(horizontal: false, vertical: true)
        }
    }
}

/// Block markdown of a finished reply (heading, paragraph, code with Copy, bullets, quote), parsed once per row.
struct GoatBotMarkdownBlocksView: View {
    @Environment(\.goatPalette) private var palette
    let blocks: [MarkdownBlock]
    let ink: Color

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(blocks) { block in
                switch block {
                case .heading(_, let level, let text):
                    let headingFont: Font = level == 1 ? .title3.weight(.semibold) : .headline
                    Text(goatBotInlineMarkdown(text, palette: palette, baseFont: headingFont, baseColor: ink))
                        .font(headingFont)
                        .foregroundStyle(ink)
                case .paragraph(_, let text):
                    Text(goatBotInlineMarkdown(text, palette: palette, baseFont: .callout, baseColor: ink))
                        .font(.callout)
                        .lineSpacing(7)
                        .foregroundStyle(ink)
                        .fixedSize(horizontal: false, vertical: true)
                case .codeBlock(_, _, let code):
                    GoatBotCodeBlockView(code: code)
                case .bulletList(_, let items):
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                            HStack(alignment: .firstTextBaseline, spacing: 8) {
                                Text("•").foregroundStyle(palette.foregroundMuted.color)
                                Text(goatBotInlineMarkdown(item, palette: palette, baseFont: .callout, baseColor: ink))
                                    .foregroundStyle(ink)
                            }
                            .font(.callout)
                        }
                    }
                case .blockquote(_, let text):
                    Text(goatBotInlineMarkdown(
                        text,
                        palette: palette,
                        baseFont: .callout.italic(),
                        baseColor: palette.foregroundMuted.color
                    ))
                        .font(.callout)
                        .italic()
                        .foregroundStyle(palette.foregroundMuted.color)
                        .padding(.leading, 12)
                case .orderedList(_, let startIndex, let items):
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(Array(items.enumerated()), id: \.offset) { offset, item in
                            listRow(marker: "\(startIndex + offset).", text: item, indentLevel: 0)
                        }
                    }
                case .nestedBulletList(_, let items):
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                            listRow(marker: item.indentLevel % 2 == 0 ? "•" : "◦", text: item.text, indentLevel: item.indentLevel)
                        }
                    }
                case .nestedOrderedList(_, let items):
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                            listRow(marker: "\(item.number).", text: item.text, indentLevel: item.indentLevel)
                        }
                    }
                case .table, .details, .mathBlock, .horizontalRule:
                    // Same bounded table, details, math, and rule as the thread feed; the bot reply uses the one markdown parser.
                    ThreadMarkdownRendererView(blocks: [block])
                }
            }
        }
    }

    private func listRow(marker: String, text: String, indentLevel: Int) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Text(marker).foregroundStyle(palette.foregroundMuted.color)
            Text(goatBotInlineMarkdown(text, palette: palette, baseFont: .callout, baseColor: ink))
                .foregroundStyle(ink)
        }
        .font(.callout)
        .padding(.leading, CGFloat(min(indentLevel, 4)) * 14)
    }
}

/// A fenced code block with the feed's Copy action (FeedCells.swift:299-302).
struct GoatBotCodeBlockView: View {
    @Environment(\.goatPalette) private var palette
    let code: String

    var body: some View {
        VStack(alignment: .trailing, spacing: 0) {
            Button("Copy") { GoatBotPasteboard.copy(code) }
                .font(.caption.weight(.medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .buttonStyle(.plain)
                .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: 32)
            Text(code)
                .font(GoatTokens.Typography.mono)
                .foregroundStyle(palette.foreground.color)
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 12)
                .padding(.bottom, 10)
        }
        .background(palette.recessedTray.color)
        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
    }
}

/// Inline markdown runs routed through the O(1) bounded `ThreadInlineMarkdownRenderer` LRU cache
/// so 120Hz bot-chat scrolling never re-parses `AttributedString(markdown:)` on `@MainActor`.
func goatBotInlineMarkdown(
    _ text: String,
    palette: GoatColorPalette = .light,
    baseFont: Font = .callout,
    baseColor: Color? = nil
) -> AttributedString {
    ThreadInlineMarkdownRenderer.attributedString(
        for: text,
        palette: palette,
        baseFont: baseFont,
        baseColor: baseColor
    )
}

/// The person's words: the native feed's 18pt bubble on the right (FeedCells.swift:244-284), then RN's caption.
struct GoatBotUserBubbleView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let row: GoatBotChatRow
    let position: GoatBotGroupPosition
    let maxWidth: CGFloat
    let viewModel: GoatBotFullViewModel

    static func localizedReadReceiptText(at date: Date, clock: GoatBotClock, locale: Locale = GoatL10n.activeLocale) -> String {
        MobileFeatureL10n.formatString(.botReceiptRead, locale: locale, clock.time(date))
    }

    var body: some View {
        let colors = GoatBotPersonMessageColors(palette: palette)
        VStack(alignment: .trailing, spacing: 4) {
            Text(row.text)
                .font(.callout)
                .lineSpacing(5)
                .foregroundStyle(colors.ink)
                .padding(GoatBotFullMetrics.userBubblePadding)
                .background(colors.fill, in: RoundedRectangle(cornerRadius: GoatBotFullMetrics.userBubbleRadius, style: .continuous))
                .opacity(row.delivery.isPending ? GoatBotFullMetrics.pendingOpacity : 1)
                .frame(maxWidth: max(maxWidth, 80), alignment: .trailing)
                .goatBotMessageActions(row.text)
                .accessibilityLabel("You, \(viewModel.clock.time(row.createdAt)): \(row.text)")
            caption
        }
        .frame(maxWidth: .infinity, alignment: .trailing)
    }

    @ViewBuilder
    private var caption: some View {
        switch row.delivery {
        case .failed(let rejection, let reason):
            failedCaption(waiting: false, rejection: rejection, reason: reason)
        case .waitingForConnection:
            // Held while offline is not an error; once the chat can send again it reads as not delivered (H-36).
            failedCaption(waiting: !viewModel.chatCanSend, rejection: nil, reason: nil)
        case .read(let at) where position.showsTime:
            let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
            captionText(Self.localizedReadReceiptText(at: at, clock: viewModel.clock, locale: effectiveLocale))
        default:
            if row.delivery.isPending, let receipt = goatBotReceiptText(row.delivery, clock: viewModel.clock) {
                captionText(receipt)
            } else if position.showsTime {
                captionText(viewModel.clock.time(row.createdAt))
            }
        }
    }

    private func captionText(_ text: String) -> some View {
        Text(text)
            .font(.caption)
            .foregroundStyle(palette.foregroundMuted.color)
    }

    /// RN GoatBotPersonCaption failed branch (GoatBotMessageParts.tsx:262-336).
    private func failedCaption(waiting: Bool, rejection: GoatBotRejection?, reason: GoatBotFailureReason?) -> some View {
        VStack(alignment: .trailing, spacing: 2) {
            HStack(spacing: 4) {
                if waiting {
                    captionText(GoatBotChatCopy.sendsWhenBackOnline)
                } else {
                    Text(rejection?.text(botName: viewModel.bot?.name ?? "GOAT Bot") ?? GoatBotChatCopy.notDelivered)
                        .font(.caption)
                        .foregroundStyle(palette.danger.color)
                }
                if rejection == nil && !waiting {
                    captionButton("Retry", disabled: !viewModel.chatCanSend) { viewModel.retry(rowID: row.id) }
                }
                if viewModel.canEdit(rowID: row.id) {
                    captionButton("Edit") { viewModel.edit(rowID: row.id) }
                }
                captionButton("Discard") { viewModel.discard(rowID: row.id) }
            }
            if rejection == nil && !waiting, let reason {
                Text(reason.text)
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
                    .accessibilityLabel("Reason: \(reason.text)")
            }
        }
    }

    private func captionButton(_ title: String, disabled: Bool = false, action: @escaping () -> Void) -> some View {
        Button(title, action: action)
            .font(.subheadline)
            .foregroundStyle(palette.foreground.color)
            .buttonStyle(.plain)
            .disabled(disabled)
            .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
    }
}

/// RN TurnArtifactChip: the artifact's title in a hairline card; tap opens the viewer at that version.
struct GoatBotArtifactRowView: View {
    @Environment(\.goatPalette) private var palette
    let artifact: GoatBotArtifactRef
    let onOpen: () -> Void

    var body: some View {
        Button(action: onOpen) {
            Text(artifact.title)
                .font(.callout)
                .foregroundStyle(palette.foreground.color)
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                .background(palette.card.color)
                .clipShape(RoundedRectangle(cornerRadius: GoatBotFullMetrics.artifactRadius, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: GoatBotFullMetrics.artifactRadius, style: .continuous)
                        .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
                )
        }
        .buttonStyle(.plain)
        .accessibilityLabel(artifact.accessibilityLabel)
    }
}

/// RN MobileBotLiveStatusFooter: three quiet dots and the phase word, borderless.
struct GoatBotLiveStatusFooter: View {
    @Environment(\.goatPalette) private var palette
    let phase: GoatBotLivePhase

    var body: some View {
        HStack(spacing: 10) {
            HStack(spacing: 4) {
                ForEach(0..<3, id: \.self) { _ in
                    Circle()
                        .fill(palette.foregroundMuted.color)
                        .frame(width: GoatBotFullMetrics.liveDot, height: GoatBotFullMetrics.liveDot)
                }
            }
            Text(phase.label)
                .font(.footnote)
                .foregroundStyle(palette.foregroundMuted.color)
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 4)
        .accessibilityElement(children: .combine)
    }
}

