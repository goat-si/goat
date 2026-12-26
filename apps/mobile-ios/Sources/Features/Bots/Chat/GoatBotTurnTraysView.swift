import SwiftUI

/// The person's messages the bot has not started on, above the composer: how many, and for each what can still be done
/// (web ComposerQueuedMessages.tsx). A row keeps one action; Edit and Delete wait in its More menu, and Delete asks first.
struct GoatBotQueuedTray: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: GoatBotFullViewModel
    @State private var isOpen: Bool
    @State private var pendingDelete: ThreadQueueDeletePrompt?

    init(viewModel: GoatBotFullViewModel, isOpen: Bool = false) {
        self.viewModel = viewModel
        _isOpen = State(initialValue: isOpen)
    }

    var body: some View {
        let queued = viewModel.queuedRows
        if !queued.isEmpty {
            let copy = GoatBotParityCopy(GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
            VStack(alignment: .leading, spacing: 0) {
                Button { isOpen.toggle() } label: {
                    HStack(spacing: 6) {
                        Image(systemName: "list.number")
                            .accessibilityHidden(true)
                        Text(copy.queuedCount(queued.count))
                        Spacer(minLength: 8)
                        Image(systemName: isOpen ? "chevron.down" : "chevron.up")
                            .accessibilityHidden(true)
                    }
                    .font(.footnote.weight(.medium))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityHint(isOpen ? copy.hideQueued : copy.showQueued)
                if isOpen {
                    ScrollView(.vertical) {
                        VStack(alignment: .leading, spacing: 0) {
                            ForEach(queued) { message($0, copy) }
                        }
                    }
                    .scrollBounceBehavior(.basedOnSize)
                    .frame(maxHeight: 176)
                    .fixedSize(horizontal: false, vertical: true)
                }
            }
            .padding(.horizontal, GoatBotFullMetrics.feedGutter)
            .alert(pendingDelete?.title ?? "", isPresented: Binding(
                get: { pendingDelete != nil }, set: { if !$0 { pendingDelete = nil } }
            ), presenting: pendingDelete) { prompt in
                Button(prompt.cancelTitle, role: .cancel) {}
                Button(prompt.confirmTitle, role: .destructive) { Task { await delete(prompt.target) } }
            } message: { prompt in
                Text(prompt.message)
            }
        }
    }

    /// Takes the row the alert named: the alert clears `pendingDelete` before this task runs.
    private func delete(_ target: ThreadQueueDeletePrompt.Target) async {
        guard case .botRow(let rowID) = target, let row = viewModel.queuedRows.first(where: { $0.id == rowID }) else { return }
        if row.delivery == .queued { await viewModel.cancelQueued(rowID: rowID) } else { viewModel.discardTriggerAware(rowID: rowID) }
    }

    private func message(_ row: GoatBotChatRow, _ copy: GoatBotParityCopy) -> some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let canSteer = viewModel.canSteerNow(rowID: row.id)
        let canEdit = viewModel.canEditMessageAction(rowID: row.id)
        let layout = ThreadQueueRowActionLayout.split((canSteer ? [.steerNow] : []) + (canEdit ? [.edit] : []))
        return HStack(spacing: 4) {
            VStack(alignment: .leading, spacing: 1) {
                if let quote = row.quotedText.quote { GoatQueuedQuoteView(quote: quote) }
                Text(row.showsText ? row.plainText : row.attachmentLabel(GoatL10n.activeLocale))
                    .font(.footnote)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                if row.delivery == .waitingForConnection {
                    Text(copy.waitsForComputer).font(.caption2).foregroundStyle(palette.foregroundMuted.color)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            ForEach(layout.inline, id: \.self) { kind in
                let item = control(kind, row: row, copy)
                action(item.symbol, item.label, run: item.run)
            }
            ThreadQueueMoreMenu(label: ThreadQueueRowCopy.moreActions(effectiveLocale), isDisabled: false) {
                ForEach(layout.menu.filter { $0 != .delete }, id: \.self) { kind in
                    let item = control(kind, row: row, copy)
                    Button(item.label, systemImage: item.symbol) { Task { await item.run() } }
                }
                Divider()
                Button(copy.cancelQueued, systemImage: "trash", role: .destructive) {
                    pendingDelete = ThreadQueueDeletePrompt(
                        target: .botRow(row.id), attachmentCount: row.attachments.count, locale: effectiveLocale
                    )
                }
            }
        }
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
    }

    private func control(
        _ kind: ThreadQueueRowAction, row: GoatBotChatRow, _ copy: GoatBotParityCopy
    ) -> (symbol: String, label: String, run: @MainActor () async -> Void) {
        if kind == .steerNow {
            return ("arrow.turn.left.up", copy.steerNow, { await viewModel.steerNow(rowID: row.id) })
        }
        return ("pencil", copy.edit, { await viewModel.editMessageAction(rowID: row.id) })
    }

    private func action(_ symbol: String, _ label: String, run: @escaping @MainActor () async -> Void) -> some View {
        Button { Task { await run() } } label: {
            Image(systemName: symbol)
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(palette.icon.color)
                .goatMinTouchTarget()
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }
}

/// A Stop from another device, or one the agent has not answered. A Stop from here shows on the Stop button alone.
struct GoatBotStopNotice: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: GoatBotFullViewModel

    var body: some View {
        let copy = GoatBotParityCopy(GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        let isUnanswered = viewModel.stopState == .notResponding
        if isUnanswered || (viewModel.stopState == .stopping && !viewModel.stopPending) {
            HStack(spacing: 8) {
                if isUnanswered {
                    Image(systemName: "exclamationmark.triangle")
                        .foregroundStyle(palette.warning.color)
                        .accessibilityHidden(true)
                }
                Text(isUnanswered ? copy.notResponding : copy.stopping)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if isUnanswered {
                    GoatBotActionChip(label: copy.stopAgain, isDisabled: !viewModel.chatCanSend) { Task { await viewModel.requestStop() } }
                }
            }
            .font(.footnote)
            .padding(.horizontal, GoatBotFullMetrics.feedGutter)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        }
    }
}
