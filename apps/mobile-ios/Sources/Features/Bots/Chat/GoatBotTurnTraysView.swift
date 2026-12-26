import SwiftUI

/// The person's messages the bot has not started on, above the composer: how many, and for each what can still be done
/// (web ComposerQueuedMessages.tsx).
struct GoatBotQueuedTray: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: GoatBotFullViewModel
    @State private var isOpen: Bool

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
        }
    }

    private func message(_ row: GoatBotChatRow, _ copy: GoatBotParityCopy) -> some View {
        HStack(spacing: 0) {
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
            if viewModel.canSteerNow(rowID: row.id) {
                action("arrow.turn.left.up", copy.steerNow) { await viewModel.steerNow(rowID: row.id) }
            }
            if viewModel.canEditMessageAction(rowID: row.id) {
                action("pencil", copy.edit) { await viewModel.editMessageAction(rowID: row.id) }
            }
            action("trash", copy.cancelQueued) {
                if row.delivery == .queued { await viewModel.cancelQueued(rowID: row.id) } else { viewModel.discardTriggerAware(rowID: row.id) }
            }
        }
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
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
