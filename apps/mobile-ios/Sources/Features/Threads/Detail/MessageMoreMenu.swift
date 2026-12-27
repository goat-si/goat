import SwiftUI

/// What the actions of a message depend on. A menu with an equal key is not made again when a reply below it grows.
struct MessageMenuKey: Equatable {
    let chat: ObjectIdentifier?
    let id: String
    let text: String
    let actions: [String]
    let locale: Locale
}

/// The ellipsis in the footer of a message with everything that can be done with it. A long press on the words selects them, so the
/// actions of the message are here. The touch target is 44 pt and reaches past the footer, which keeps its height.
struct MessageMoreMenu<Items: View>: View, @MainActor Equatable {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    @Environment(\.threadFeedStaticRendering) private var staticRendering
    @Environment(\.goatBotHeadlessRender) private var headless
    var key: MessageMenuKey?
    @ViewBuilder let items: () -> Items

    static func == (one: Self, other: Self) -> Bool { one.key != nil && one.key == other.key }

    private static var target: CGFloat { GoatTokens.Layout.minTouchTarget }
    /// As wide as the other icons of the footer.
    private static var width: CGFloat { 28 }
    private var reach: CGFloat { Self.target - ThreadRNFeedStyle.messageFooterHeight }

    var body: some View {
        Group {
            // A picture without a screen cannot draw a menu.
            if staticRendering || headless {
                label
            } else {
                Menu(content: items) { label }
                    .menuOrder(.fixed)
                    .buttonStyle(.plain)
            }
        }
        .padding(.horizontal, (Self.width - Self.target) / 2)
        .padding(.vertical, -reach / 2)
    }

    private var label: some View {
        Image(systemName: "ellipsis")
            .font(.system(size: ThreadRNFeedStyle.messageFooterIconSize, weight: .regular))
            .foregroundStyle(ThreadRNFeedStyle.footerIconSubtle(for: palette).color)
            .frame(height: ThreadRNFeedStyle.messageFooterHeight)
            .frame(width: Self.target, height: Self.target)
            .contentShape(Rectangle())
            // On the picture, because a menu reads the name of its symbol before a label of its own.
            .accessibilityLabel(GoatL10n.sourceText("More options", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
    }
}
