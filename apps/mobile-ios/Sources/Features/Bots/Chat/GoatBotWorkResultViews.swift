import SwiftUI

/// Results of a bot's work: one line each, several in a row as one line. A tap opens the report.
struct GoatBotWorkResultsView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let rows: [GoatBotChatRow]
    let viewModel: GoatBotFullViewModel
    var onWillToggleDisclosure: (() -> Void)? = nil

    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    static func disclosureKey(_ rowID: String) -> String { "work:" + rowID }
    static func groupKey(_ rowID: String) -> String { "works:" + rowID }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if rows.count > 1 {
                let isOpen = viewModel.isWorkGroupOpen(rows)
                line(
                    symbol: Self.groupSymbol(rows), tint: hasFailure ? palette.danger.color : palette.foregroundMuted.color,
                    title: Self.groupTitle(rows, copyLocale), detail: Self.groupDetail(rows, clock: viewModel.clock, copyLocale),
                    isOpen: isOpen, toggle: { viewModel.toggleWorkGroup(rows) }
                )
                if isOpen {
                    VStack(alignment: .leading, spacing: 0) { ForEach(rows) { result($0) } }
                        .padding(.leading, 20)
                }
            } else if let row = rows.first {
                result(row)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var hasFailure: Bool { rows.contains { $0.workResult?.outcome == .failed } }

    static func groupSymbol(_ rows: [GoatBotChatRow]) -> String {
        rows.contains { $0.workResult?.outcome == .failed } ? "exclamationmark.circle" : "checkmark"
    }

    static func groupTitle(_ rows: [GoatBotChatRow], _ locale: Locale) -> String {
        rows.allSatisfy { $0.workResult?.outcome == .completed }
            ? BotL10n.chatWorkDoneCount(rows.count, locale) : BotL10n.chatWorkEndedCount(rows.count, locale)
    }

    static func groupDetail(_ rows: [GoatBotChatRow], clock: GoatBotClock, _ locale: Locale) -> String {
        let failed = rows.filter { $0.workResult?.outcome == .failed }.count
        let time = rows.last.map { clock.time($0.createdAt) } ?? ""
        return failed == 0 ? time : BotL10n.chatWorkFailedCount(failed, locale) + " · " + time
    }

    static func symbol(_ outcome: GoatBotWorkResult.Outcome) -> String {
        switch outcome {
        case .completed: "checkmark"
        case .failed: "xmark"
        case .stopped, .ended: "minus"
        }
    }

    @ViewBuilder
    private func result(_ row: GoatBotChatRow) -> some View {
        if let work = row.workResult {
            let key = Self.disclosureKey(row.id), isOpen = viewModel.isActivityLineOpen(key)
            let actions = GoatBotMessageActionsResolver.actionsForBotMessage(
                text: work.plainText, isStreaming: false, canQuote: viewModel.canQuoteReply
            )
            VStack(alignment: .leading, spacing: 0) {
                line(
                    symbol: Self.symbol(work.outcome), tint: work.outcome == .failed ? palette.danger.color : palette.foregroundMuted.color,
                    title: work.title, detail: BotL10n.chatWorkOutcome(work.outcome, copyLocale) + " · " + viewModel.clock.time(row.createdAt),
                    isOpen: isOpen, toggle: { viewModel.toggleActivityLine(key) }
                )
                .goatBotMessageActions(work.plainText, actions: actions) { action in
                    if action == .quoteReply { viewModel.quoteReply(to: row) }
                }
                if isOpen { report(work, row: row) }
            }
        }
    }

    private func line(symbol: String, tint: Color, title: String, detail: String, isOpen: Bool, toggle: @escaping () -> Void) -> some View {
        Button {
            onWillToggleDisclosure?()
            // One pass without animation: a tall report that closes in an animated lazy stack leaves a blank screen.
            var transaction = Transaction()
            transaction.disablesAnimations = true
            withTransaction(transaction, toggle)
        } label: {
            HStack(spacing: 6) {
                Image(systemName: symbol)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(tint)
                    .frame(width: 14)
                    .accessibilityHidden(true)
                Text(title)
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .truncationMode(.tail)
                Text("· " + detail)
                    .font(.footnote)
                    .foregroundStyle(tint)
                    .lineLimit(1)
                    .fixedSize(horizontal: true, vertical: false)
                Image(systemName: isOpen ? "chevron.down" : "chevron.right")
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
            .frame(minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .padding(.horizontal, 8)
        .accessibilityLabel(title + ", " + detail)
        .accessibilityValue(isOpen ? BotL10n.expanded(copyLocale) : BotL10n.collapsed(copyLocale))
    }

    @ViewBuilder
    private func report(_ work: GoatBotWorkResult, row: GoatBotChatRow) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            if work.report.isEmpty {
                Text(BotL10n.chatWorkNoReport(copyLocale))
                    .font(.footnote)
                    .foregroundStyle(palette.foregroundMuted.color)
            } else {
                ThreadMarkdownRendererView(
                    parsedDocument: GoatBotReplyDocument.document(work.report, isStreaming: false), insideBorderedSurface: true,
                    onOpenThreadReference: { viewModel.navigation.openThread($0) }
                )
                .environment(\.messageSelectionQuote, !viewModel.canQuoteReply ? nil : MessageSelectionQuote(
                    title: GoatBotBubbleAction.quoteReply.title(locale: copyLocale), messageID: row.id, message: work.plainText,
                    chat: ObjectIdentifier(viewModel)
                ) { [weak viewModel] _, selected in viewModel?.quoteReply(toRow: row.id, selected: selected) })
            }
            if work.source == .routine {
                link(BotL10n.chatWorkOpenRoutines(copyLocale)) { viewModel.navigation.openScheduledTasks() }
            } else if let threadID = work.threadID {
                link(GoatL10n.string(.threadsOpen, locale: copyLocale)) {
                    viewModel.openActiveWork(GoatBotActiveWorkItem(id: threadID, title: work.title, threadID: threadID, machineID: work.machineID))
                }
            }
        }
        .padding(.leading, 28)
        .padding(.trailing, 8)
        .padding(.bottom, 8)
    }

    private func link(_ title: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(title)
                .font(.footnote.weight(.medium))
                .underline()
                .foregroundStyle(palette.foregroundMuted.color)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(.isLink)
    }
}

extension GoatBotFullViewModel {
    /// The list item that shows a row. Results that follow each other share one.
    func listItemID(for rowID: String) -> String {
        chatListIndexByRowID[rowID].flatMap { chatListItems.indices.contains($0) ? chatListItems[$0].id : nil } ?? rowID
    }

    /// Opens a folded result or a folded message of another bot, so the words Find found in it can be read.
    func openFoldedRow(rowID: String) {
        guard let place = chatListIndexByRowID[rowID], chatListItems.indices.contains(place) else { return }
        switch chatListItems[place] {
        case .workResults(let rows, _):
            if rows.count > 1, !isWorkGroupOpen(rows) { toggleWorkGroup(rows) }
            let key = GoatBotWorkResultsView.disclosureKey(rowID)
            if !isActivityLineOpen(key) { toggleActivityLine(key) }
        case .row(let row, _):
            if case .peer(let update) = row.kind, !isPeerUpdateOpen(update) { togglePeerUpdate(update) }
        case .dayStamp, .unreadDivider:
            break
        }
    }

    /// A group is open under any of its rows, because an older page can put a new row first. It is also open while a report in it
    /// is, so the next result does not close what the person reads.
    func isWorkGroupOpen(_ rows: [GoatBotChatRow]) -> Bool { !openWorkKeys(rows).isEmpty }

    func toggleWorkGroup(_ rows: [GoatBotChatRow]) {
        let open = openWorkKeys(rows)
        for key in open.isEmpty ? rows.prefix(1).map({ GoatBotWorkResultsView.groupKey($0.id) }) : open { toggleActivityLine(key) }
    }

    private func openWorkKeys(_ rows: [GoatBotChatRow]) -> [String] {
        rows.flatMap { [GoatBotWorkResultsView.groupKey($0.id), GoatBotWorkResultsView.disclosureKey($0.id)] }.filter(isActivityLineOpen)
    }
}

/// The raw words of an error, closed until the person asks.
struct GoatBotFailureDetailView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let rowID: String
    let detail: String
    let viewModel: GoatBotFullViewModel
    var onWillToggleDisclosure: (() -> Void)? = nil

    var body: some View {
        let copyLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let key = "failure:" + rowID, isOpen = viewModel.isActivityLineOpen(key)
        VStack(alignment: .leading, spacing: 0) {
            Button {
                onWillToggleDisclosure?()
                var transaction = Transaction()
                transaction.disablesAnimations = true
                withTransaction(transaction) { viewModel.toggleActivityLine(key) }
            } label: {
                HStack(spacing: 5) {
                    Text(BotL10n.chatDetails(copyLocale)).font(.footnote.weight(.medium))
                    Image(systemName: isOpen ? "chevron.down" : "chevron.right").font(.caption2.weight(.semibold)).accessibilityHidden(true)
                }
                .foregroundStyle(palette.foregroundMuted.color)
                .frame(minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityValue(isOpen ? BotL10n.expanded(copyLocale) : BotL10n.collapsed(copyLocale))
            if isOpen {
                Text(detail)
                    .font(GoatTokens.Typography.mono)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}
