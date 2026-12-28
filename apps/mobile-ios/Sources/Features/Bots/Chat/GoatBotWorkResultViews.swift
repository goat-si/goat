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
    static func closedQuestionKey(_ rowID: String) -> String { "work-closed:" + rowID }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            let works = Self.works(rows)
            if works.count > 1 {
                let newest = works.compactMap(\.last)
                let isOpen = viewModel.isWorkGroupOpen(rows)
                line(
                    symbol: Self.groupSymbol(newest), tint: hasFailure(newest) ? palette.danger.color : palette.foregroundMuted.color,
                    title: Self.groupTitle(newest, copyLocale), detail: Self.groupDetail(newest, clock: viewModel.clock, copyLocale),
                    isOpen: isOpen, toggle: { viewModel.toggleWorkGroup(rows) }
                )
                if isOpen {
                    VStack(alignment: .leading, spacing: 0) { ForEach(newest) { row in result(works.first { $0.last?.id == row.id } ?? [row]) } }
                        .padding(.leading, 20)
                }
            } else {
                result(rows)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func hasFailure(_ rows: [GoatBotChatRow]) -> Bool { rows.contains { $0.workResult?.outcome == .failed } }

    /// The results of each piece of work, oldest first, in the order the work first shows. One worker can report more than once.
    static func works(_ rows: [GoatBotChatRow]) -> [[GoatBotChatRow]] {
        var out: [[GoatBotChatRow]] = [], places: [String: Int] = [:]
        for row in rows {
            guard let work = row.workResult else { continue }
            let key = work.source == .worker ? work.threadID.map { "thread:" + $0 } ?? "title:" + work.title : "routine:" + work.title
            if let place = places[key] {
                out[place].append(row)
            } else {
                places[key] = out.count
                out.append([row])
            }
        }
        return out
    }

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
    private func result(_ rows: [GoatBotChatRow]) -> some View {
        if let row = rows.last, let work = row.workResult {
            let isOpen = viewModel.isWorkOpen(rows)
            let actions = GoatBotMessageActionsResolver.actionsForBotMessage(
                text: work.plainText, isStreaming: false, canQuote: viewModel.canQuoteReply
            )
            VStack(alignment: .leading, spacing: 0) {
                line(
                    symbol: Self.symbol(work.outcome), tint: work.outcome == .failed ? palette.danger.color : palette.foregroundMuted.color,
                    title: work.title, detail: BotL10n.chatWorkOutcome(work.outcome, copyLocale) + " · " + viewModel.clock.time(row.createdAt),
                    isOpen: isOpen, toggle: { viewModel.toggleWork(rows) }
                )
                .goatBotMessageActions(work.plainText, actions: actions) { action in
                    if action == .quoteReply { viewModel.quoteReply(to: row) }
                }
                if isOpen {
                    report(work, row: row)
                    ForEach(rows.dropLast().reversed()) { earlier in
                        if let before = earlier.workResult {
                            Text(BotL10n.chatWorkEarlier(copyLocale) + " · " + BotL10n.chatWorkOutcome(before.outcome, copyLocale)
                                + " · " + viewModel.clock.time(earlier.createdAt))
                                .font(.footnote)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .padding(.leading, 28)
                                .padding(.vertical, 4)
                            report(before, row: earlier, opensWork: false)
                        }
                    }
                }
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
    private func report(_ work: GoatBotWorkResult, row: GoatBotChatRow, opensWork: Bool = true) -> some View {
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
            if !opensWork {
                EmptyView()
            } else if work.source == .routine {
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
            if let question = openQuestion(rows) {
                if isActivityLineOpen(question) { toggleActivityLine(question) }
                return
            }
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

    /// A piece of work is open under any of its results, so its next one keeps the report open.
    func isWorkOpen(_ rows: [GoatBotChatRow]) -> Bool {
        if let question = openQuestion(rows) { return !isActivityLineOpen(question) }
        return rows.contains { isActivityLineOpen(GoatBotWorkResultsView.disclosureKey($0.id)) }
    }

    /// Work that asks the person something is open until they close it: the key that says they did.
    private func openQuestion(_ rows: [GoatBotChatRow]) -> String? {
        rows.last.flatMap { $0.workResult?.needsAnswer == true ? GoatBotWorkResultsView.closedQuestionKey($0.id) : nil }
    }

    func toggleWork(_ rows: [GoatBotChatRow]) {
        if let question = openQuestion(rows) { return toggleActivityLine(question) }
        let keys = rows.map { GoatBotWorkResultsView.disclosureKey($0.id) }, open = keys.filter(isActivityLineOpen)
        for key in open.isEmpty ? Array(keys.suffix(1)) : open { toggleActivityLine(key) }
    }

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
