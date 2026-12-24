import SwiftUI

/// What another bot wrote into this chat: one row, however many messages it sent in a row.
struct GoatBotPeerUpdateRowView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let row: GoatBotChatRow
    let update: GoatBotPeerUpdate
    let viewModel: GoatBotFullViewModel

    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    /// The listed bot, on the same computer as this chat.
    private var listed: GoatBotFullBot? {
        viewModel.bots.first {
            HostScopedThreadID.rawThreadID(from: $0.id) == update.bot.botID && ($0.machineID == nil || $0.machineID == update.bot.machineID)
        }
    }

    var body: some View {
        let last = update.messages.last
        CrossThreadBotRowView(
            bot: update.bot,
            preview: CrossThreadText.preview(last?.text ?? row.text),
            note: update.messages.count > 1
                ? CrossThreadCopy.updates(update.messages.count, copyLocale) : last.map { viewModel.clock.time($0.createdAt) },
            isExpanded: viewModel.isPeerUpdateOpen(update),
            onToggle: { withAnimation(.snappy(duration: 0.18)) { viewModel.togglePeerUpdate(update) } },
            onOpen: listed.map { bot in
                {
                    // The person's own choice, so a link from before does not choose the tab again.
                    viewModel.releaseRequestedChat()
                    viewModel.open(bot: bot)
                }
            },
            loadAvatar: viewModel.loadAvatar
        ) {
            VStack(alignment: .leading, spacing: 12) {
                ForEach(update.messages) { message in
                    VStack(alignment: .leading, spacing: 4) {
                        if row.showsText { ThreadMarkdownRendererView(markdown: message.text) }
                        if update.messages.count > 1 {
                            Text(viewModel.clock.time(message.createdAt))
                                .font(.caption2)
                                .monospacedDigit()
                                .foregroundStyle(palette.foregroundMuted.color)
                        }
                    }
                }
                if !row.attachments.isEmpty {
                    GoatBotSentAttachmentsView(viewModel: viewModel, attachments: row.attachments, isOnPhone: false)
                }
            }
        }
    }
}
