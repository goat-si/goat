import SwiftUI

/// The quoted message above a person's words, in the composer, in a sent message and in a queued one: a quote mark, who wrote it and
/// up to three lines of its plain words. It is flat because it sits inside a composer or a bubble (DESIGN.md PHIL-01, INV-02,
/// INV-03). Plain values and closures only, so any screen can draw a quote with it.
struct GoatQuoteBlockView: View {
    enum Style: Equatable {
        case composer
        /// Inside a bubble whose text has this ink on this fill.
        case sent(ink: GoatHexColor, fill: GoatHexColor)
    }

    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var environmentLocale
    let authorLabel: String
    let excerpt: String
    let style: Style
    var lines = 3
    var onTap: (() -> Void)?
    var onClose: (() -> Void)?

    private var locale: Locale { GoatL10n.effectiveTypographyLocale(environmentLocale: environmentLocale) }

    var body: some View {
        HStack(alignment: .top, spacing: 0) {
            if let onTap {
                Button(action: onTap) { quote.contentShape(Rectangle().inset(by: -6)) }
                    .buttonStyle(.plain)
                    .accessibilityLabel(spoken)
                    .accessibilityHint(GoatQuoteL10n.showOriginal(locale))
            } else {
                quote
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel(spoken)
            }
            if let onClose {
                Button(action: onClose) {
                    Image(systemName: "xmark")
                        .font(.footnote.weight(.medium))
                        .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(GoatQuoteL10n.removeQuote(locale))
                // The mark lines up with the author. The target keeps its size and reaches over the edge.
                .padding(.vertical, -Self.closeOverhang)
            }
        }
        .foregroundStyle(Self.quietInk(style, palette: palette).color)
    }

    private static let closeOverhang: CGFloat = 12

    private var quote: some View {
        HStack(alignment: .firstTextBaseline, spacing: 6) {
            Image(systemName: "quote.opening")
                .font(.caption2.weight(.semibold))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 1) {
                Text(authorLabel)
                    .font(.footnote.weight(.semibold))
                    .lineLimit(1)
                    .truncationMode(.tail)
                Text(excerpt)
                    .font(.footnote)
                    .lineLimit(lines)
                    .truncationMode(.tail)
                    .multilineTextAlignment(.leading)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: style == .composer ? .infinity : nil, alignment: .leading)
        }
    }

    private var spoken: String { GoatQuoteL10n.spoken(author: authorLabel, excerpt: excerpt, locale) }

    /// Quieter than the person's own words and still at least 4.5:1 on what is behind it.
    static func quietInk(_ style: Style, palette: GoatColorPalette) -> GoatHexColor {
        switch style {
        case .composer: palette.foregroundMuted
        case .sent(let ink, let fill): ink.mixed(over: fill, share: quietShare)
        }
    }

    /// The share of the ink that the web's block has too.
    static let quietShare = 0.72
}

extension GoatHexColor {
    /// This colour at `share` of its strength over `base`, as one opaque colour.
    func mixed(over base: GoatHexColor, share: Double) -> GoatHexColor {
        func part(_ top: UInt8, _ bottom: UInt8) -> UInt8 { UInt8((Double(top) * share + Double(bottom) * (1 - share)).rounded()) }
        return GoatHexColor(red: part(red, base.red), green: part(green, base.green), blue: part(blue, base.blue))
    }
}

extension GoatQuotedMessage {
    /// Who the block names. A message from before quotes had authors names nobody.
    func shownAuthor(_ locale: Locale) -> String {
        if let authorLabel, !authorLabel.isEmpty { return authorLabel }
        return switch authorKind {
        case nil: GoatQuoteL10n.quotedMessage(locale)
        case AuthorKind.person.rawValue: GoatQuoteL10n.you(locale)
        default: "GOAT"
        }
    }
}
