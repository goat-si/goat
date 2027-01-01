import SwiftUI

/// The one trailing control of the bot chat (MOB-CRAFT-07): New chat, Find, and the closed chats that can come back.
struct GoatBotChatMenu: View {
    /// The menu stays short; older chats come up as newer ones are reopened.
    static let reopenLimit = 8

    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: GoatBotFullViewModel
    /// Nil while Find is open. Its own bar closes it.
    let onFind: (() -> Void)?
    /// ImageRenderer cannot draw a Menu, so headless renders keep the plain glyph.
    var staticLayout = false

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        if viewModel.canOpenNewChat || onFind != nil {
            Group {
                if staticLayout {
                    glyph
                } else {
                    Menu { rows(effectiveLocale) } label: { glyph }
                }
            }
            .tint(palette.icon.color)
            .accessibilityLabel(GoatL10n.sourceText("More actions", ko: "더 보기", locale: effectiveLocale))
        }
    }

    @ViewBuilder
    private func rows(_ effectiveLocale: Locale) -> some View {
        if viewModel.canOpenNewChat {
            Button { Task { await viewModel.newChat() } } label: {
                Label(GoatBotChatCopy.newChat(effectiveLocale), systemImage: "plus")
            }
        }
        if let onFind {
            Button(action: onFind) { Label(BotL10n.findInConversation(effectiveLocale), systemImage: "magnifyingglass") }
        }
        let closed = viewModel.canOpenNewChat ? viewModel.closedChats.prefix(Self.reopenLimit) : []
        if !closed.isEmpty {
            Section(GoatBotChatCopy.closedChats(effectiveLocale)) {
                ForEach(closed) { chat in
                    Button { Task { await viewModel.reopenChat(chat.id) } } label: {
                        Label(GoatBotChatCopy.reopenChat(chat.title, effectiveLocale), systemImage: "arrow.uturn.backward")
                    }
                }
            }
            .disabled(viewModel.isReopeningChat)
        }
    }

    private var glyph: some View {
        Image(systemName: "ellipsis")
            .font(.system(size: 16, weight: .medium))
            .foregroundStyle(palette.icon.color)
            // The bar makes the round button. A wider glyph turns it into an oval.
            .frame(width: staticLayout ? GoatTokens.Layout.minTouchTarget : nil, height: staticLayout ? GoatTokens.Layout.minTouchTarget : nil)
    }
}
