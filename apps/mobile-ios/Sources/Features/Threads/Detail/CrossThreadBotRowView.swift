import SwiftUI

/// One quiet row for what a bot wrote: its still face and name, one line of the message, and the message below when opened. It
/// never sits on the right like the person's own bubble. A face stands for a bot only, so a bot and a working thread never look
/// alike (web `CrossThreadRow.tsx`).
struct CrossThreadBotRowView<Message: View>: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    let bot: CrossThreadBot
    /// The other computer the bot runs on. Nil for this one.
    var machineName: String?
    let preview: String
    /// Quiet text at the end of the first line: the time, or how many messages the row holds.
    var note: String?
    let isExpanded: Bool
    let onToggle: () -> Void
    var onOpen: (() -> Void)?
    var loadAvatar: BotAvatarImageLoader?
    @ViewBuilder let message: () -> Message

    private var copyLocale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: locale) }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 18, style: .continuous)
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 0) {
                Button(action: onToggle) { summary }
                    .buttonStyle(.plain)
                    .accessibilityElement(children: .ignore)
                    .accessibilityAddTraits(.isButton)
                    .accessibilityLabel([bot.name, machineName, note, preview].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: ", "))
                    .accessibilityHint(isExpanded ? CrossThreadCopy.hideMessage(copyLocale) : CrossThreadCopy.showMessage(copyLocale))
                if let onOpen {
                    Button(action: onOpen) {
                        Image(systemName: "arrow.up.right")
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(palette.iconMuted.color)
                            .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(CrossThreadCopy.open(bot.name, copyLocale))
                }
            }
            if isExpanded {
                message()
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 14)
                    .padding(.top, 2)
                    .padding(.bottom, 12)
            }
        }
        .background(palette.card.color, in: shape)
        .overlay(shape.strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var summary: some View {
        HStack(spacing: 10) {
            BotFaceAvatarView(
                face: bot.face, botID: bot.botID, isMain: bot.isMain, machineID: bot.machineID, size: 20,
                eyeColor: palette.screen.color, loadAvatar: loadAvatar
            )
            VStack(alignment: .leading, spacing: 1) {
                HStack(spacing: 6) {
                    Text(bot.name)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(1)
                        .layoutPriority(1)
                    if let machineName, !machineName.isEmpty {
                        Text(machineName)
                            .font(.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                    }
                    Spacer(minLength: 4)
                    if let note, !note.isEmpty {
                        Text(note)
                            .font(ThreadRNFeedStyle.footerTimestampFont)
                            .monospacedDigit()
                            .foregroundStyle(palette.foregroundMuted.color)
                            .lineLimit(1)
                    }
                }
                if !isExpanded, !preview.isEmpty {
                    Text(preview)
                        .font(.subheadline)
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(dynamicTypeSize.isAccessibilitySize ? 3 : 1)
                        .multilineTextAlignment(.leading)
                }
            }
            Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(palette.iconMuted.color)
        }
        .padding(.leading, 14)
        .padding(.trailing, onOpen == nil ? 14 : 0)
        .padding(.vertical, 8)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .contentShape(Rectangle())
    }
}

extension WorkspaceViewModel {
    /// Opens a bot's chat above the thread that named it. A chat the person came from is returned to.
    func openBotChat(_ bot: CrossThreadBot, threadID: String?) {
        let conversation = BotConversation(
            botID: bot.botID, machineID: bot.machineID ?? "", threadID: threadID.map { ComposerRemoteThreadIDParser.parse($0).rawThreadID } ?? ""
        )
        guard navigator.showBotChat(conversation.route, .linked, isShown: { self.shows($0, botOf: conversation) }), !conversation.threadID.isEmpty
        else { return }
        BotChatTabSelectionStore.shared.request(conversation)
    }

    var botAvatarLoader: BotAvatarImageLoader {
        { [client] environmentID, path in try await client.loadSettingsBotAvatar(environmentID: environmentID, path: path) }
    }
}
