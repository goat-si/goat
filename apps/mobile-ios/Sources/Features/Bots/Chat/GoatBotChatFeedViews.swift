import SwiftUI

/// Direct `ForEach` feed rows inside `GoatBotChatView.liveScrollFeed`'s `LazyVStack`.
/// Every row is emitted directly as an independent sibling inside `LazyVStack` (never grouped into
/// a monolithic nested `VStack`, which iOS 18/26 `LazyVStack` can cull as one giant blank block when
/// an inner disclosure collapses and shrinks height sharply).
struct GoatBotChatFeedRows: View {
    let viewModel: GoatBotFullViewModel
    let items: ArraySlice<GoatBotChatListItem>
    /// Nil where nothing scrolls.
    var places: ThreadFeedRowPlaces? = nil
    let width: CGFloat
    var scrollViewportSpace: String = "goat-bot-scroll-viewport"
    var onDividerFrameChange: ((CGRect?) -> Void)? = nil
    var onDisclosureToggle: (() -> Void)? = nil
    /// Show more (true) or Show less on a long reply.
    var onReplyToggle: ((Bool) -> Void)? = nil

    var body: some View {
        ForEach(items) { item in
            if let places {
                feedItemView(item).modifier(ThreadFeedRowMarker(rowID: item.id, places: places))
            } else {
                feedItemView(item)
            }
        }
        .environment(\.threadWorkspaceMediaLoader, viewModel.workspaceMediaLoader)
        .environment(\.goatOpenFeedFile, viewModel.feedFileOpener)
        .goatBotChatLinks(viewModel)
    }

    @ViewBuilder
    private func feedItemView(_ item: GoatBotChatListItem) -> some View {
        switch item {
        case .dayStamp(_, let at):
            GoatBotDayStampView(date: at, now: viewModel.currentDate, clock: viewModel.clock)
                .id(item.id)
        case .unreadDivider(_, let count):
            GoatBotUnreadDividerView(count: count)
                .id(item.id)
                .onGeometryChange(for: CGRect.self) { proxy in
                    proxy.frame(in: .named(scrollViewportSpace))
                } action: { frame in
                    onDividerFrameChange?(frame)
                }
                .onDisappear {
                    onDividerFrameChange?(nil)
                }
        case .workResults(let rows, let position):
            VStack(alignment: .leading, spacing: 4) {
                ForEach(rows) { stepsMark(before: $0.id) }
                GoatBotWorkResultsView(rows: rows, viewModel: viewModel, onWillToggleDisclosure: onDisclosureToggle)
            }
            .padding(.top, position.rowGap)
            .id(item.id)
        case .row(let row, let position):
            let gap = row.kind == .bot && (position == .middle || position == .last)
                ? max(position.rowGap, 8)
                : position.rowGap
            VStack(alignment: .leading, spacing: 4) {
                if row.kind == .bot { stepsMark(before: row.id) }
                rowView(row, position).modifier(GoatQuoteTintModifier(reveal: viewModel.quoteReveal, rowID: row.id))
            }
            .padding(.top, gap)
            .id(item.id)
        }
    }

    @ViewBuilder
    private func stepsMark(before rowID: String) -> some View {
        if let mark = viewModel.visibleActivityMarkBeforeRow(rowID) {
            let key = if case .steps(let line) = mark { line.key } else { "" }
            GoatBotStepsMarkView(
                mark: mark, isOpen: !key.isEmpty && viewModel.isActivityLineOpen(key),
                onToggle: { viewModel.toggleActivityLine($0) }, onWillToggleDisclosure: onDisclosureToggle
            )
        }
    }

    @ViewBuilder
    private func rowView(_ row: GoatBotChatRow, _ position: GoatBotGroupPosition) -> some View {
        switch row.kind {
        case .sessionCleared:
            SessionClearedDividerView(entryID: row.id)
        case .workResult:
            GoatBotWorkResultsView(rows: [row], viewModel: viewModel, onWillToggleDisclosure: onDisclosureToggle)
        case .peer(let update):
            GoatBotPeerUpdateRowView(row: row, update: update, viewModel: viewModel)
        case .bot:
            GoatBotBotReplyView(
                row: row,
                position: position,
                maxWidth: width,
                viewModel: viewModel,
                botName: viewModel.bot?.name ?? "",
                clock: viewModel.clock,
                onReplyToggle: onReplyToggle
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
        case .htmlRender(let page):
            VStack(alignment: .leading, spacing: 6) {
                GoatBotHtmlRenderRowView(viewModel: viewModel, rowID: row.id, page: page)
                if position.showsTime {
                    GoatBotTimeCaption(date: row.createdAt, clock: viewModel.clock)
                }
            }
        case .proposal(let proposal):
            VStack(alignment: .leading, spacing: 6) {
                GoatBotProposalCardView(
                    instructionsExpanded: viewModel.isDetailOpen(proposal.proposalID),
                    proposal: proposal,
                    effectiveStatus: viewModel.effectiveProposalStatus(proposal),
                    isExpired: viewModel.isProposalExpired(proposal),
                    isDeferred: viewModel.isProposalDeferred(proposal.proposalID),
                    isSaving: viewModel.proposalsInFlight.contains(proposal.proposalID),
                    canResolve: viewModel.canResolveProposal(proposal) || viewModel.proposalsInFlight.contains(proposal.proposalID),
                    errorText: viewModel.proposalErrors[proposal.proposalID],
                    onAccept: { Task { await viewModel.resolveProposal(proposal, accept: true) } },
                    onDismiss: { Task { await viewModel.resolveProposal(proposal, accept: false) } },
                    onDefer: { viewModel.deferProposal(proposal) },
                    onRestoreDeferred: { viewModel.restoreDeferredProposal(proposal.proposalID) },
                    onWillToggleDisclosure: onDisclosureToggle
                )
                if position.showsTime {
                    GoatBotTimeCaption(date: row.createdAt, clock: viewModel.clock)
                }
            }
        }
    }
}

/// The bot's words wrapped in a quiet rounded assistant bubble/card surface
/// (RN `GoatBotReplyCards.tsx` + `GoatBotCard`, `GoatBotMessageParts.tsx:96-125`), so consecutive
/// bot replies read as distinct messages in both Light and Dark modes instead of merging on the canvas.
struct GoatBotAssistantBubbleCard<Content: View>: View {
    @Environment(\.goatPalette) private var palette
    let position: GoatBotGroupPosition
    let isFailure: Bool
    let isWide: Bool
    let containerWidth: CGFloat
    @ViewBuilder let content: () -> Content

    var body: some View {
        let colors = GoatBotAssistantMessageColors(palette: palette, isFailure: isFailure)
        let shape = position.assistantBubbleShape()
        let maxCardWidth = isWide
            ? max(containerWidth, 120)
            : max(floor(containerWidth * GoatBotFullMetrics.botBubbleMaxFraction), 120)
        content()
            .padding(GoatBotFullMetrics.botBubblePadding)
            .frame(maxWidth: isWide ? .infinity : maxCardWidth, alignment: .leading)
            .background(colors.fill, in: shape)
            .overlay(shape.strokeBorder(colors.border, lineWidth: GoatTokens.Layout.hairlineWidth))
    }
}

struct GoatBotBotReplyView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let row: GoatBotChatRow
    let position: GoatBotGroupPosition
    let maxWidth: CGFloat
    let viewModel: GoatBotFullViewModel
    let botName: String
    let clock: GoatBotClock
    var onReplyToggle: ((Bool) -> Void)? = nil

    private var prefersFullWidth: Bool {
        if viewModel.cardReplies[row.id] != nil { return true }
        return GoatBotReplyDocument.document(row.text, isStreaming: row.isStreaming).blocks.contains { block in
            switch block {
            case .codeBlock, .table, .mathBlock: return true
            default: return false
            }
        } || row.text.contains("![")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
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
                    Text(BotL10n.botUpdate(botName, at: clock.time(row.createdAt), GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                        .font(.caption)
                        .foregroundStyle(palette.foregroundMuted.color)
                }
                .padding(.leading, 8)
            }
            content
            if position.showsTime {
                GoatBotTimeCaption(date: row.createdAt, clock: clock)
                    .padding(.leading, 8)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    static func visualReplyActionText(rowText: String) -> String {
        rowText.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    @ViewBuilder
    private var content: some View {
        let ink = row.isFailure ? palette.danger.color : palette.foreground.color
        if let parts = viewModel.cardReplies[row.id] {
            // Keep inner card controls independently tappable while long-press exposes Copy / Select text / Share.
            let actionText = Self.visualReplyActionText(rowText: row.text)
            let botActions = GoatBotMessageActionsResolver.actionsForBotMessage(
                text: actionText,
                isStreaming: row.isStreaming,
                canQuote: viewModel.canQuoteReply
            )
            GoatBotAssistantBubbleCard(position: position, isFailure: row.isFailure, isWide: true, containerWidth: maxWidth) {
                GoatBotCardReply(
                    parts: parts,
                    ink: ink,
                    host: viewModel.genUiActions,
                    isFailure: row.isFailure,
                    onOpenThreadReference: { viewModel.navigation.openThread($0) }
                )
                .id(viewModel.generation)
            }
            .goatBotMessageActions(actionText, actions: botActions) { action in
                if action == .quoteReply { viewModel.quoteReply(to: row) }
            }
        } else {
            let colors = GoatBotAssistantMessageColors(palette: palette, isFailure: row.isFailure)
            let botActions = GoatBotMessageActionsResolver.actionsForBotMessage(
                text: row.text,
                isStreaming: row.isStreaming,
                canQuote: viewModel.canQuoteReply
            )
            GoatBotAssistantBubbleCard(
                position: position,
                isFailure: row.isFailure,
                isWide: prefersFullWidth,
                containerWidth: maxWidth
            ) {
                VStack(alignment: .leading, spacing: 0) {
                    GoatBotCollapsibleBubbleContainer(
                        isExpanded: viewModel.isDetailOpen(row.id),
                        text: row.text,
                        isStreaming: row.isStreaming,
                        surfaceFill: colors.fill,
                        onWillToggleDisclosure: onReplyToggle
                    ) {
                        // The words carry the label, so the buttons under them keep their own.
                        prose(ink: ink)
                            .accessibilityElement(children: .contain)
                            .accessibilityLabel(
                                row.isFailure
                                    ? BotL10n.failedReply(InlineMarkScanner.strip(row.text), GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
                                    : InlineMarkScanner.strip(row.text)
                            )
                    }
                    if let detail = row.failureDetail {
                        GoatBotFailureDetailView(rowID: row.id, detail: detail, viewModel: viewModel, onWillToggleDisclosure: { onReplyToggle?(true) })
                    }
                    if !row.options.isEmpty {
                        GoatBotInlineQuestionOptionsView(
                            options: row.options,
                            canAnswer: viewModel.chatCanSend,
                            onPick: { viewModel.pickInlineQuestionOption($0) },
                            onSomethingElse: { viewModel.requestComposerFocusForCustomAnswer() }
                        )
                    }
                }
            }
            .goatBotMessageActions(row.text, actions: botActions) { action in
                if action == .quoteReply { viewModel.quoteReply(to: row) }
            }
        }
    }

    @ViewBuilder
    private func prose(ink: Color) -> some View {
        if row.isFailure {
            let text = GoatBotThreadLinks.native(row.text, namingMachine: true)
            let blocks = (text == row.text ? viewModel.markdownByRowID[row.id] : nil) ?? MarkdownBlockParser.parseCached(text)
            if !blocks.isEmpty {
                GoatBotMarkdownBlocksView(blocks: blocks, ink: ink)
            } else {
                Text(ThreadInlineMarkdownRenderer.attributedString(
                    for: text,
                    palette: palette,
                    baseFont: .callout,
                    baseColor: ink
                ))
                .lineSpacing(7)
                .fixedSize(horizontal: false, vertical: true)
            }
        } else if case let document = GoatBotReplyDocument.document(row.text, isStreaming: row.isStreaming), !document.blocks.isEmpty {
            ThreadMarkdownRendererView(
                parsedDocument: document,
                insideBorderedSurface: true,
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
    @Environment(\.locale) private var locale
    let code: String

    var body: some View {
        VStack(alignment: .trailing, spacing: 0) {
            Button(BotL10n.copy(GoatL10n.effectiveTypographyLocale(environmentLocale: locale))) { GoatBotPasteboard.copy(code) }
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

    private var effectiveLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    static func localizedReadReceiptText(at date: Date, clock: GoatBotClock, locale: Locale = GoatL10n.activeLocale) -> String {
        BotL10n.chatReadReceiptLine(clock.time(date), locale)
    }

    static func actions(for row: GoatBotChatRow, viewModel: GoatBotFullViewModel) -> [GoatBotBubbleAction] {
        GoatBotMessageActionsResolver.actionsForUserMessage(
            row: row,
            canRetry: viewModel.chatCanSend,
            canEdit: row.attachments.isEmpty && viewModel.canEditMessageAction(rowID: row.id),
            canQuote: viewModel.canQuoteReply,
            canCancelQueued: viewModel.chatCanSend || row.id.hasPrefix("local-"),
            canDelete: true
        )
    }

    var body: some View {
        let colors = GoatBotPersonMessageColors(palette: palette)
        let userActions = Self.actions(for: row, viewModel: viewModel)
        VStack(alignment: .trailing, spacing: 4) {
            if row.showsText {
                if !row.attachments.isEmpty { sentAttachments }
                withActions(bubble(colors), userActions)
            } else {
                if row.quotedText.quote != nil { bubble(colors) }
                withActions(sentAttachments, userActions)
            }
            caption
        }
        .frame(maxWidth: .infinity, alignment: .trailing)
    }

    private var sentAttachments: some View {
        GoatBotSentAttachmentsView(viewModel: viewModel, attachments: row.attachments, isOnPhone: row.id.hasPrefix("local-"))
            .frame(maxWidth: min(max(maxWidth, 80), GoatBotSentAttachmentsView.maxWidth), alignment: .trailing)
    }

    private func bubble(_ colors: GoatBotPersonMessageColors) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if let quote = row.quotedText.quote {
                GoatSentQuoteView(quote: quote, ink: colors.inkHex, fill: colors.fillHex) { viewModel.openQuote(quote) }
            }
            if row.showsText {
                Text(GoatBotUserText.attributed(row.displayText))
                    .font(.callout)
                    .lineSpacing(5)
                    .foregroundStyle(colors.ink)
                    .accessibilityLabel(BotL10n.youSaid(row.plainText, at: viewModel.clock.time(row.createdAt), effectiveLocale))
            }
        }
            .padding(GoatBotFullMetrics.userBubblePadding)
            .background(colors.fill, in: RoundedRectangle(cornerRadius: GoatBotFullMetrics.userBubbleRadius, style: .continuous))
            .opacity(row.delivery.isPending ? GoatBotFullMetrics.pendingOpacity : 1)
            .frame(maxWidth: max(maxWidth, 80), alignment: .trailing)
            .tint(colors.ink)
    }

    private func withActions(_ message: some View, _ userActions: [GoatBotBubbleAction]) -> some View {
        message.goatBotMessageActions(row.plainText, actions: userActions) { action in
            switch action {
            case .quoteReply: viewModel.quoteReply(to: row)
            case .retry: viewModel.retryTriggerAware(rowID: row.id)
            case .edit: Task { await viewModel.editMessageAction(rowID: row.id) }
            case .cancelQueued: Task { await viewModel.cancelQueued(rowID: row.id) }
            case .delete: viewModel.discardTriggerAware(rowID: row.id)
            case .copy, .selectText, .share: break
            }
        }
    }

    @ViewBuilder
    private var caption: some View {
        switch row.delivery {
        case .failed(let rejection, let reason):
            failedCaption(waiting: false, rejection: rejection, reason: reason)
        case .waitingForConnection:
            // Held while offline is not an error; once the chat can send again it reads as not delivered (H-36).
            failedCaption(waiting: !viewModel.isBotOnline, rejection: nil, reason: nil)
        case .read(let at) where position.showsTime:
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
                    captionButton(BotL10n.retry(effectiveLocale), disabled: !viewModel.chatCanCompose) { viewModel.retryTriggerAware(rowID: row.id) }
                }
                if viewModel.canEdit(rowID: row.id) {
                    captionButton(BotL10n.edit(effectiveLocale)) { viewModel.editTriggerAware(rowID: row.id) }
                }
                captionButton(BotL10n.discard(effectiveLocale)) { viewModel.discardTriggerAware(rowID: row.id) }
            }
            if rejection == nil && !waiting, let reason {
                Text(reason.text)
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .lineLimit(1)
                    .accessibilityLabel(BotL10n.reason(reason.text, effectiveLocale))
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

