import SwiftUI

/// What the long press, the swipe and VoiceOver offer for one bot of the list. The core decides who can be pinned.
struct BotRowActions: Equatable {
    enum Pin: Equatable { case pin, unpin }

    /// Nil when nothing can change: the main bot, a hidden bot, or no room for one more pin.
    var pin: Pin?
    var canHide = false

    var isEmpty: Bool { pin == nil && !canHide }

    /// `pinned` says where the bot is shown now.
    static func resolve(_ entry: BotRosterEntry, pinned: Bool, canPinMore: Bool, canHide: Bool) -> BotRowActions {
        guard entry.kind == .member else { return BotRowActions() }
        return BotRowActions(pin: pinned ? .unpin : (canPinMore ? .pin : nil), canHide: canHide)
    }
}

extension BotRowActions.Pin {
    var systemImage: String { self == .pin ? "pin" : "pin.slash" }

    func label(_ locale: Locale) -> String {
        GoatL10n.string(self == .pin ? .threadsPin : .threadsUnpin, locale: locale)
    }

    /// The swipe has no room for a sentence, so a full strip shows its count: "Pin (6/6)".
    static func swipeLabel(fullAt: Int?, _ locale: Locale) -> String {
        let pin = BotRowActions.Pin.pin.label(locale)
        return fullAt.map { "\(pin) (\($0)/\($0))" } ?? pin
    }
}

/// The menu items of a bot, the same for the long press and for VoiceOver.
struct BotRowActionItems: View {
    @Environment(\.locale) private var locale
    let actions: BotRowActions
    let onPinChange: () -> Void
    let onHide: () -> Void

    var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        if let pin = actions.pin {
            Button(action: onPinChange) { Label(pin.label(locale), systemImage: pin.systemImage) }
        }
        if actions.canHide {
            Button(action: onHide) { Label(GoatBotHomeL10n.hideBotAction(locale: locale), systemImage: "eye.slash") }
        }
    }
}

/// The system context menu of a bot's row and the same actions for VoiceOver. A bot without actions gets no menu.
struct BotRowActionsModifier: ViewModifier {
    let actions: BotRowActions
    let onPinChange: () -> Void
    let onHide: () -> Void

    func body(content: Content) -> some View {
        if actions.isEmpty {
            content
        } else {
            let items = BotRowActionItems(actions: actions, onPinChange: onPinChange, onHide: onHide)
            content
                .contextMenu { items }
                .accessibilityActions { items }
        }
    }
}

/// A pinned face: a tap opens the bot, a long press opens its own menu. The faces share one row of the List, where iOS
/// joined every `contextMenu` into one for the whole row, the main bot included (seen on iOS 27.3). A Menu stays with its face.
struct BotFaceButton<Face: View>: View {
    /// Titles the menu, which opens over the face.
    let name: String
    let actions: BotRowActions
    let onOpen: () -> Void
    let onPinChange: () -> Void
    let onHide: () -> Void
    @ViewBuilder let face: Face

    var body: some View {
        if actions.isEmpty {
            Button(action: onOpen) { face }.buttonStyle(.plain)
        } else {
            let items = BotRowActionItems(actions: actions, onPinChange: onPinChange, onHide: onHide)
            #if os(iOS)
            Menu { Section(name) { items } } label: { face } primaryAction: { onOpen() }
                // Both styles, so that a tap in the row reaches only the face under it.
                .menuStyle(.button)
                .buttonStyle(.plain)
                .accessibilityActions { items }
            #else
            Button(action: onOpen) { face }.buttonStyle(.plain)
                .accessibilityActions { items }
            #endif
        }
    }
}

extension View {
    func botRowActions(_ actions: BotRowActions, onPinChange: @escaping () -> Void, onHide: @escaping () -> Void) -> some View {
        modifier(BotRowActionsModifier(actions: actions, onPinChange: onPinChange, onHide: onHide))
    }

    /// The Bots list draws its rows itself: no insets, lines or cell colour of the system.
    func botsListRow() -> some View {
        listRowInsets(EdgeInsets()).listRowSeparator(.hidden).listRowBackground(Color.clear)
    }
}
