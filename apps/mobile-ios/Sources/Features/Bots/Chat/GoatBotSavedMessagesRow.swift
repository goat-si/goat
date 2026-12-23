import SwiftUI

/// Says that the messages are the phone's own copy, once the computer has taken longer than usual to answer.
struct GoatBotSavedMessagesRow: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    var delay: Duration = .seconds(2)
    @State private var isLate = false

    var body: some View {
        // The stack keeps the task alive while there is nothing to show: a modifier on an empty view never runs.
        VStack(spacing: 0) {
            if isLate {
                Text(BotL10n.savedMessages(GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                    .font(.caption)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, GoatBotFullMetrics.feedGutter)
                    .padding(.vertical, 4)
            }
        }
        .task {
            try? await Task.sleep(for: delay)
            if !Task.isCancelled { isLate = true }
        }
    }
}
