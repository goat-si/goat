import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// Where the footers of a chat stand: the time and the ellipsis menu of a reply.
struct GoatBotReplyFooters: Equatable {
    /// The replies with the footer right under their bubble.
    var bubbles: Set<String> = []
    /// The replies whose artifact cards follow them. The footer is under the last card, by the id of that card.
    var cards: [String: GoatBotChatRow] = [:]
}

/// The last bubble of each group has a footer. The other bubbles of a group stand close together, and their actions open on a long press.
/// The artifact cards right after a bubble belong to it, so its footer goes under them. Other cards and results do not count.
func goatBotReplyFooters(_ items: [GoatBotChatListItem]) -> GoatBotReplyFooters {
    var footers = GoatBotReplyFooters(), open: (reply: GoatBotChatRow, card: String?, isClosed: Bool)?
    func end() {
        guard let reply = open else { return }
        if let card = reply.card { footers.cards[card] = reply.reply } else { footers.bubbles.insert(reply.reply.id) }
        open = nil
    }
    func begin(_ position: GoatBotGroupPosition) {
        if position.startsGroup { end() }
    }
    for item in items {
        switch item {
        case .dayStamp, .unreadDivider: break
        case .workResults(_, let position):
            begin(position)
            open?.isClosed = true
        case .row(let row, let position):
            begin(position)
            if row.kind == .bot {
                open = (row, nil, false)
            } else if case .artifact = row.kind {
                if open?.isClosed == false { open?.card = row.id }
            } else {
                open?.isClosed = true
            }
        }
    }
    end()
    return footers
}

/// The actions of a message without an ellipsis. They open from the menu of its selected words and from the rest of its bubble.
struct MessageBubbleMenu: Equatable {
    let key: MessageMenuKey
    let actions: [GoatBotBubbleAction]
    let perform: @MainActor (GoatBotBubbleAction) -> Void

    static func == (one: Self, other: Self) -> Bool { one.key == other.key }

    var title: String {
        BotL10n.text(key.locale, en: "Message actions", de: "Nachrichtenaktionen", es: "Acciones del mensaje", fr: "Actions du message",
                     ja: "メッセージの操作", ko: "메시지 작업", ptBR: "Ações da mensagem", ru: "Действия с сообщением", zh: "消息操作")
    }

    #if canImport(UIKit)
    /// The entry of the system's edit menu.
    @MainActor var submenu: UIMenu {
        UIMenu(title: title, image: UIImage(systemName: "ellipsis"), children: actions.map { action in
            UIAction(
                title: action.title(locale: key.locale), image: UIImage(systemName: action.systemImage),
                attributes: action.isDestructive ? .destructive : []
            ) { _ in perform(action) }
        })
    }

    /// VoiceOver finds these on the words themselves. It does not see actions that SwiftUI puts around a text view.
    @MainActor var accessibilityActions: [UIAccessibilityCustomAction] {
        actions.map { action in
            UIAccessibilityCustomAction(name: action.title(locale: key.locale)) { _ in
                perform(action)
                return true
            }
        }
    }
    #endif
}

private struct MessageBubbleMenuKey: EnvironmentKey {
    static var defaultValue: MessageBubbleMenu? { nil }
}

extension EnvironmentValues {
    var messageBubbleMenu: MessageBubbleMenu? {
        get { self[MessageBubbleMenuKey.self] }
        set { self[MessageBubbleMenuKey.self] = newValue }
    }
}

/// Takes a long press or a secondary click on a bubble beside its words. It lies behind them, so the words still take their own.
struct GoatBotBubbleMenuArea: View {
    @Environment(\.messageBubbleMenu) private var menu
    @Environment(\.goatPalette) private var palette

    var body: some View {
        if let menu {
            Color.clear
                .contentShape(Rectangle())
                .contextMenu {
                    ForEach(menu.actions, id: \.rawValue) { action in
                        Button(action.title(locale: menu.key.locale), systemImage: action.systemImage, role: action.isDestructive ? .destructive : nil) {
                            menu.perform(action)
                        }
                    }
                } preview: {
                    // Shows which message the menu is for.
                    Text(Self.preview(menu.key.text))
                        .font(.callout)
                        .foregroundStyle(palette.foreground.color)
                        .lineLimit(6)
                        .padding(GoatBotFullMetrics.botBubblePadding)
                        .background(palette.card.color)
                }
                .accessibilityHidden(true)
        }
    }

    /// The words without Markdown signs. An image stands as its description.
    static func preview(_ text: String) -> AttributedString {
        let words = InlineMarkScanner.strip(String(text.prefix(300)))
        let options = AttributedString.MarkdownParsingOptions(interpretedSyntax: .inlineOnlyPreservingWhitespace)
        return (try? AttributedString(markdown: words, options: options)) ?? AttributedString(words)
    }
}
