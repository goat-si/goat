import SwiftUI

/// A screen whose calls this build's GOAT client does not provide yet (P5A2-01, P5A2-02): a plain notice with no
/// Retry, because retrying cannot succeed, and never the raw bridge error. The route decides it up front from the
/// client (see `GoatBotRouteScreen.isAttached`, `DecisionInboxRouteScreen.isAttached`).
enum GoatUnattachedState: Sendable, Equatable {
    case goatBot
    case decisionInbox

    var title: String {
        title(locale: GoatL10n.activeLocale)
    }

    func title(locale: Locale) -> String {
        switch self {
        case .goatBot: GoatL10n.sourceText("GOAT Bot isn't available yet", locale: locale)
        case .decisionInbox: GoatL10n.sourceText("Decisions aren't available yet", locale: locale)
        }
    }

    var message: String {
        message(locale: GoatL10n.activeLocale)
    }

    func message(locale: Locale) -> String {
        switch self {
        case .goatBot: GoatL10n.sourceText("This version of the app can't reach GOAT Bot on your computer yet.", locale: locale)
        case .decisionInbox: GoatL10n.sourceText("This version of the app can't read decisions from your computer yet.", locale: locale)
        }
    }

    var symbolName: String {
        switch self {
        case .goatBot: "bubble.left.and.bubble.right"
        case .decisionInbox: "clock"
        }
    }
}

struct GoatUnattachedStateView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let state: GoatUnattachedState

    var body: some View {
        VStack(spacing: 12) {
            Image(systemName: state.symbolName)
                .font(.system(size: 28, weight: .regular))
                .foregroundStyle(palette.foregroundMuted.color)
                .accessibilityHidden(true)
            Text(state.title(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                .font(.headline)
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.center)
            Text(state.message(locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                .font(.subheadline)
                .foregroundStyle(palette.foregroundMuted.color)
                .multilineTextAlignment(.center)
        }
        .padding(.horizontal, 32)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(palette.screen.color.ignoresSafeArea())
        .accessibilityElement(children: .combine)
    }
}
