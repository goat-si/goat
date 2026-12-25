import SwiftUI

/// All rows of a chat, for a picture of it.
struct GoatBotChatFeedRows: View {
    let viewModel: GoatBotFullViewModel
    let items: ArraySlice<GoatBotChatListItem>
    let width: CGFloat

    var body: some View {
        ForEach(items) { GoatBotChatFeedItem(viewModel: viewModel, item: $0, width: width) }
    }
}

/// One row of a chat.
struct GoatBotChatFeedItem: View {
    let viewModel: GoatBotFullViewModel
    let item: GoatBotChatListItem
    let width: CGFloat
    var onDividerFrameChange: ((CGRect?) -> Void)? = nil
    var onDisclosureToggle: (() -> Void)? = nil
    /// Show more (true) or Show less on a long reply.
    var onReplyToggle: ((Bool) -> Void)? = nil

    var body: some View {
        feedItemView(item)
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
                    proxy.frame(in: .named(GoatBotChatView.scrollViewportSpace))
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
                rowView(row, position)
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
        case .historyGap:
            GoatBotHistoryGapView()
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
        let _ = GoatBotFeedRowActions.noteBuild("text", of: row.id)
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
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder
    private var time: some View {
        if position.showsTime {
            GoatBotTimeCaption(date: row.createdAt, clock: clock)
                .padding(.leading, 8)
        }
    }

    private var ink: GoatHexColor? { row.isFailure ? palette.danger : nil }

    static func visualReplyActionText(rowText: String) -> String {
        rowText.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    @ViewBuilder
    private var content: some View {
        if let parts = viewModel.cardReplies[row.id] {
            let actionText = Self.visualReplyActionText(rowText: row.text)
            let botActions = GoatBotMessageActionsResolver.actionsForBotMessage(
                text: actionText,
                isStreaming: row.isStreaming,
                canQuote: viewModel.chatCanSend
            )
            GoatBotAssistantBubbleCard(position: position, isFailure: row.isFailure, isWide: true, containerWidth: maxWidth) {
                GoatBotCardReply(
                    parts: parts,
                    host: viewModel.genUiActions,
                    ink: ink,
                    onOpenThreadReference: { viewModel.navigation.openThread($0) }
                )
                .id(viewModel.generation)
            }
            .goatBotMessageActions(actionText, of: row.id, actions: botActions, alignment: .leading, in: viewModel) { time }
        } else {
            let colors = GoatBotAssistantMessageColors(palette: palette, isFailure: row.isFailure)
            let botActions = GoatBotMessageActionsResolver.actionsForBotMessage(
                text: row.text,
                isStreaming: row.isStreaming,
                canQuote: viewModel.chatCanSend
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
                        prose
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
            .goatBotMessageActions(row.text, of: row.id, actions: botActions, alignment: .leading, in: viewModel) { time }
        }
    }

    @ViewBuilder
    private var prose: some View {
        if case let document = GoatBotReplyDocument.document(row.text, isStreaming: row.isStreaming), !document.blocks.isEmpty {
            ThreadMarkdownRendererView(
                parsedDocument: document,
                insideBorderedSurface: true,
                onOpenThreadReference: { viewModel.navigation.openThread($0) }
            )
            .environment(\.threadProseInk, ink)
        } else {
            Text(ThreadInlineMarkdownRenderer.attributedString(
                for: row.text,
                palette: palette,
                baseFont: .callout,
                baseColor: (ink ?? palette.foreground).color
            ))
            .lineSpacing(7)
            .fixedSize(horizontal: false, vertical: true)
        }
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
            canEdit: row.attachments.isEmpty && viewModel.canEditMessageAction(row),
            canQuote: viewModel.chatCanSend,
            canCancelQueued: viewModel.chatCanSend || row.id.hasPrefix("local-"),
            canDelete: true
        )
    }

    var body: some View {
        let _ = GoatBotFeedRowActions.noteBuild("text", of: row.id)
        let colors = GoatBotPersonMessageColors(palette: palette)
        let userActions = Self.actions(for: row, viewModel: viewModel)
        VStack(alignment: .trailing, spacing: 4) {
            // The time and how the message was delivered stand in the footer beside the ellipsis menu.
            if row.showsText {
                if !row.attachments.isEmpty { sentAttachments }
                withActions(bubble(colors), userActions)
            } else {
                withActions(sentAttachments, userActions)
            }
        }
        .frame(maxWidth: .infinity, alignment: .trailing)
    }

    private var sentAttachments: some View {
        GoatBotSentAttachmentsView(viewModel: viewModel, attachments: row.attachments, isOnPhone: row.id.hasPrefix("local-"))
            .frame(maxWidth: min(max(maxWidth, 80), GoatBotSentAttachmentsView.maxWidth), alignment: .trailing)
    }

    private func bubble(_ colors: GoatBotPersonMessageColors) -> some View {
        GoatBotUserWordsView(
            text: row.displayText, ink: colors.inkHex,
            speaker: BotL10n.youSaid("", at: viewModel.clock.time(row.createdAt), effectiveLocale).trimmingCharacters(in: .whitespaces)
        )
            .padding(GoatBotFullMetrics.userBubblePadding)
            .background(colors.fill, in: RoundedRectangle(cornerRadius: GoatBotFullMetrics.userBubbleRadius, style: .continuous))
            .modifier(MobileOutboxDimming(facts: viewModel.outboxFacts(for: row), start: row.createdAt))
            .frame(maxWidth: max(maxWidth, 80), alignment: .trailing)
    }

    private func withActions(_ message: some View, _ userActions: [GoatBotBubbleAction]) -> some View {
        message.goatBotMessageActions(
            row.plainText, of: row.id, actions: userActions, alignment: .trailing, in: viewModel
        ) { action in
            switch action {
            case .retry: viewModel.retryTriggerAware(rowID: row.id)
            case .edit: Task { await viewModel.editMessageAction(rowID: row.id) }
            case .cancelQueued: Task { await viewModel.cancelQueued(rowID: row.id) }
            case .delete: viewModel.discardTriggerAware(rowID: row.id)
            case .copy, .selectText, .share, .quoteReply, .report: break
            }
        } caption: {
            caption
        }
    }

    @ViewBuilder
    private var caption: some View {
        if let facts = viewModel.outboxFacts(for: row) {
            MobileOutboxQuietWindow(since: row.createdAt) { isQuiet in
                outboxCaption(MobileOutboxStatusPresentation(facts, isQuiet: isQuiet, locale: effectiveLocale))
            }
        } else if position.showsTime {
            if case .read(let at) = row.delivery {
                captionText(Self.localizedReadReceiptText(at: at, clock: viewModel.clock, locale: effectiveLocale))
            } else {
                captionText(viewModel.clock.time(row.createdAt))
            }
        }
    }

    private func captionText(_ text: String) -> some View {
        Text(text)
            .font(.caption)
            .foregroundStyle(palette.foregroundMuted.color)
    }

    /// RN GoatBotPersonCaption (GoatBotMessageParts.tsx:262-336). A message that waits names what it waits for.
    @ViewBuilder
    private func outboxCaption(_ status: MobileOutboxStatusPresentation) -> some View {
        switch status.state {
        case .quiet:
            if position.showsTime { captionText(viewModel.clock.time(row.createdAt)) }
        case .sending, .queued:
            MobileOutboxCaptionLabel(status: status)
        case .waitingForMachine, .waitingForEarlier, .failed, .unconfirmed:
            heldCaption(status)
        }
    }

    private func heldCaption(_ status: MobileOutboxStatusPresentation) -> some View {
        let (rejection, reason): (GoatBotRejection?, GoatBotFailureReason?) =
            if case .failed(let rejection, let reason) = row.delivery { (rejection, reason) } else { (nil, nil) }
        let detail = status.state == .unconfirmed ? MobileOutboxCopy(locale: effectiveLocale).reviewBeforeResending
            : rejection == nil ? reason?.localizedText(locale: effectiveLocale) : nil
        return VStack(alignment: .trailing, spacing: 2) {
            HStack(spacing: 4) {
                MobileOutboxCaptionLabel(
                    status: status, text: rejection?.text(botName: viewModel.bot?.name ?? "GOAT Bot", locale: effectiveLocale)
                )
                if rejection == nil, status.state == .failed || status.state == .unconfirmed {
                    captionButton(
                        status.state == .failed ? BotL10n.retry(effectiveLocale) : ThreadDetailCopy.resend(effectiveLocale),
                        disabled: !viewModel.chatCanCompose
                    ) { viewModel.retryTriggerAware(rowID: row.id) }
                }
                if viewModel.canEdit(row) {
                    captionButton(BotL10n.edit(effectiveLocale)) { viewModel.editTriggerAware(rowID: row.id) }
                }
                captionButton(BotL10n.discard(effectiveLocale)) { viewModel.discardTriggerAware(rowID: row.id) }
            }
            if let detail {
                Text(detail)
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .multilineTextAlignment(.trailing)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityLabel(status.state == .unconfirmed ? detail : BotL10n.reason(detail, effectiveLocale))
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

