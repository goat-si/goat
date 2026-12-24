import SwiftUI

/// The header's "+". It starts a chat at once, and becomes a menu when the bot has closed chats to bring back
/// (Web BotChatTabBar.tsx).
struct GoatBotNewChatButton: View {
    /// The menu stays short; older chats come up as newer ones are reopened.
    static let reopenLimit = 8

    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let viewModel: GoatBotFullViewModel
    let fill: Color
    /// ImageRenderer cannot draw a Menu, so headless renders keep the plain button.
    var staticLayout = false

    var body: some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let closed = viewModel.closedChats.prefix(Self.reopenLimit)
        Group {
            if closed.isEmpty || staticLayout {
                Button(action: startChat) { glyph }
            } else {
                Menu {
                    Button(action: startChat) {
                        Label(GoatBotChatCopy.newChat(effectiveLocale), systemImage: "plus")
                    }
                    Section(GoatBotChatCopy.closedChats(effectiveLocale)) {
                        ForEach(closed) { chat in
                            Button {
                                Task { await viewModel.reopenChat(chat.id) }
                            } label: {
                                Label(GoatBotChatCopy.reopenChat(chat.title, effectiveLocale), systemImage: "arrow.uturn.backward")
                            }
                        }
                    }
                } label: {
                    glyph
                }
                .menuStyle(.button)
                .disabled(viewModel.isReopeningChat)
            }
        }
        .buttonStyle(.plain)
        .accessibilityLabel(GoatBotChatCopy.newChat(effectiveLocale))
    }

    private func startChat() { Task { await viewModel.newChat() } }

    private var glyph: some View {
        Image(systemName: "plus")
            .font(.system(size: 15, weight: .medium))
            .foregroundStyle(palette.icon.color)
            .frame(width: 32, height: 32)
            .background(fill, in: Circle())
            .contentShape(Circle())
    }
}
