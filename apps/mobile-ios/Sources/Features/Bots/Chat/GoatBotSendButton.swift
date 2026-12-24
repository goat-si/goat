import SwiftUI

/// Send, and while a turn runs how the message joins it: a tap follows the setting, a long press offers both
/// (BotChat.tsx:530, SendActionButton.tsx).
struct GoatBotSendButton: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let enabled: Bool
    let followUp: ComposerFollowUpBehavior?
    let action: () -> Void
    let choose: (ComposerFollowUpBehavior) -> Void

    var body: some View {
        let copy = GoatBotParityCopy(GoatL10n.effectiveTypographyLocale(environmentLocale: locale))
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(palette.primaryForeground.color)
                .frame(width: 34, height: 34)
                .background(palette.primary.color, in: Circle())
                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
        }
        .buttonStyle(.plain)
        .disabled(!enabled)
        .opacity(enabled ? 1 : 0.35)
        .accessibilityLabel(followUp.map { $0 == .steer ? copy.steer : copy.queue } ?? copy.sendMessage)
        .accessibilityHint(followUp == nil ? "" : copy.chooseHowToSend)
        .contextMenu {
            if let followUp, enabled {
                ForEach([ComposerFollowUpBehavior.steer, .queue], id: \.self) { behavior in
                    Button { choose(behavior) } label: {
                        if behavior == followUp {
                            Label(behavior == .steer ? copy.steer : copy.queue, systemImage: "checkmark")
                        } else {
                            Text(behavior == .steer ? copy.steer : copy.queue)
                        }
                        Text(behavior == .steer ? copy.steerDetail : copy.queueDetail)
                    }
                }
            }
        }
    }

    private var symbol: String {
        switch followUp {
        case .steer: ComposerSendIcon.arrowTurnLeftUp.rawValue
        case .queue: ComposerSendIcon.listNumber.rawValue
        case nil: ComposerSendIcon.arrowUp.rawValue
        }
    }
}
