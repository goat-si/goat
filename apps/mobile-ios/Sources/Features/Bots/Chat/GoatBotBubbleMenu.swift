import SwiftUI
#if canImport(UIKit)
import UIKit
#endif

/// The replies with the ellipsis under them, which is the last bubble of each group. The other bubbles of a group stand close together,
/// and their actions open on a long press. Cards and results after a bubble do not count, because they have no such menu.
func goatBotLastBubbleIDs(_ items: [GoatBotChatListItem]) -> Set<String> {
    var last: Set<String> = [], open: String?
    func begin(_ position: GoatBotGroupPosition) {
        guard position == .first || position == .single else { return }
        if let open { last.insert(open) }
        open = nil
    }
    for item in items {
        switch item {
        case .dayStamp, .unreadDivider: break
        case .workResults(_, let position): begin(position)
        case .row(let row, let position):
            begin(position)
            if row.kind == .bot { open = row.id }
        }
    }
    if let open { last.insert(open) }
    return last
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
