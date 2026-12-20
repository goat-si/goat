import SwiftUI

/// A screen whose calls this build's GOAT client does not provide yet (P5A2-01, P5A2-02): a plain notice with no
/// Retry, because retrying cannot succeed, and never the raw bridge error. The route decides it up front from the
/// client (see `GoatBotRouteScreen.isAttached`, `DecisionInboxRouteScreen.isAttached`).
enum GoatUnattachedState: Sendable, Equatable {
    case goatBot
    case decisionInbox

    var title: String {
        switch self {
        case .goatBot: "GOAT Bot isn't available yet"
        case .decisionInbox: "Decisions aren't available yet"
        }
    }

    var message: String {
        switch self {
        case .goatBot: "This version of the app can't reach GOAT Bot on your computer yet."
        case .decisionInbox: "This version of the app can't read decisions from your computer yet."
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
    let state: GoatUnattachedState

    var body: some View {
        VStack(spacing: 12) {
            Image(systemName: state.symbolName)
                .font(.system(size: 28, weight: .regular))
                .foregroundStyle(palette.foregroundMuted.color)
                .accessibilityHidden(true)
            Text(state.title)
                .font(.headline)
                .foregroundStyle(palette.foreground.color)
                .multilineTextAlignment(.center)
            Text(state.message)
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
