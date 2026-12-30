import SwiftUI

/// A part of the draft that shows as a chip above the editor.
public struct ComposerDraftContextChip: Identifiable, Sendable, Equatable, Hashable {
    public let id: String
    public let label: String
    public let iconKind: GoatContextChipIconKind
    public let rangeUTF16Start: Int
    public let rangeUTF16End: Int

    /// The draft without the chip, and without the space after it.
    func removed(from text: String) -> String {
        let source = text as NSString
        guard rangeUTF16Start >= 0, rangeUTF16End <= source.length, rangeUTF16Start < rangeUTF16End else { return text }
        let hasSpace = rangeUTF16End < source.length && source.character(at: rangeUTF16End) == 0x20
        return source.substring(to: rangeUTF16Start) + source.substring(from: rangeUTF16End + (hasSpace ? 1 : 0))
    }
}

struct ComposerContextChipsStripView: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let chips: [ComposerDraftContextChip]
    let onRemove: (ComposerDraftContextChip) -> Void

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ForEach(chips) { chip in
                    HStack(spacing: 5) {
                        GoatContextChipGlyph(kind: chip.iconKind, size: 13)
                        Text(chip.label)
                            .agentText(size: 12, weight: .medium, relativeTo: .caption)
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)
                            .truncationMode(.tail)
                            .frame(maxWidth: 160, alignment: .leading)
                        Button { onRemove(chip) } label: {
                            Image(systemName: "xmark")
                                .font(.system(size: 10, weight: .semibold))
                                .foregroundStyle(palette.iconMuted.color)
                                .frame(width: 22, height: 22)
                                .contentShape(Rectangle().inset(by: -4))
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(GoatL10n.sourceText("Remove \(chip.label) context", locale: GoatL10n.effectiveTypographyLocale(environmentLocale: locale)))
                    }
                    .padding(.leading, 8).padding(.trailing, 3).frame(height: 26)
                    .background(palette.recessedTray.color, in: Capsule())
                    .overlay(Capsule().strokeBorder(palette.border.color.opacity(0.75), lineWidth: GoatTokens.Layout.hairlineWidth))
                }
            }
            .padding(.horizontal, ComposerCapsuleStyle.expandedEditorHorizontalPadding)
            .padding(.top, 8).padding(.bottom, 2)
        }
    }
}
