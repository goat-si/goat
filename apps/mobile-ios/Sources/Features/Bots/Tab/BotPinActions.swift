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
}

/// The system context menu of a bot and the same actions for VoiceOver. A bot without actions gets no menu.
struct BotRowActionsModifier: ViewModifier {
    @Environment(\.locale) private var locale
    let actions: BotRowActions
    let onPinChange: () -> Void
    let onHide: () -> Void

    func body(content: Content) -> some View {
        if actions.isEmpty {
            content
        } else {
            content
                .contextMenu { items }
                .accessibilityActions { items }
        }
    }

    @ViewBuilder
    private var items: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        if let pin = actions.pin {
            Button(action: onPinChange) { Label(pin.label(locale), systemImage: pin.systemImage) }
        }
        if actions.canHide {
            Button(action: onHide) { Label(GoatBotHomeL10n.hideBotAction(locale: locale), systemImage: "eye.slash") }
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
