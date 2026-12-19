import SwiftUI

/// The closed composer rail phrase: speed bolts, provider icon, name, and the effort word.
/// Infinity replaces the effort word only while persistent (RN ComposerModelControl.tsx:48-59, 154-197).
struct ComposerRailPhraseView: View {
    @Environment(\.goatPalette) private var palette
    let phrase: ComposerRailPhrase
    var iconOnly: Bool = false

    var body: some View {
        HStack(spacing: iconOnly ? 4 : 5) {
            if phrase.boltCount > 0 {
                ComposerSpeedGlyph(level: phrase.boltCount >= 2 ? .ultrafast : .fast, size: 11)
            }
            if phrase.providerLabel != nil || iconOnly {
                GoatProviderGlyph(
                    provider: phrase.providerLabel,
                    size: iconOnly ? 16 : 14,
                    renderingMode: .monochrome,
                    decorative: true
                )
                .foregroundStyle(palette.icon.color)
            }
            if !iconOnly {
                Text(phrase.modelLabel)
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foreground.color)
                    .lineLimit(1)
                    .truncationMode(.middle)
                if let effort = phrase.effortLabel {
                    Text(effort)
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                }
            } else if phrase.isPersistent {
                Image(systemName: "infinity")
                    .font(.system(size: 12, weight: .medium))
                    .foregroundStyle(palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
            Image(systemName: "chevron.down")
                .font(.system(size: 9, weight: .semibold))
                .foregroundStyle(palette.iconMuted.color)
        }
        .padding(.horizontal, iconOnly ? 6 : 8)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .contentShape(Rectangle())
    }
}
