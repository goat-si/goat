import SwiftUI

/// The button that opens the model picker, in every composer and at every height of it: the provider's mark with the account's colour,
/// and a chevron. VoiceOver reads the account, model and effort (`ComposerRailPhrase.accessibilityLabel`).
struct ComposerRailPhraseView: View {
    @Environment(\.goatPalette) private var palette
    let phrase: ComposerRailPhrase?

    var body: some View {
        HStack(spacing: 4) {
            ComposerProviderMark(account: phrase?.account, size: 16, surface: palette.card.color)
            Image(systemName: "chevron.down")
                .font(.system(size: 9, weight: .semibold))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
        }
        .padding(.horizontal, 6)
        .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
        .contentShape(Rectangle())
    }
}
