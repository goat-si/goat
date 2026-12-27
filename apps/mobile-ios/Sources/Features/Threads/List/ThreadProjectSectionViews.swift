import SwiftUI

/// The name of a project over its threads. A tap closes or opens it.
struct ThreadProjectHeader: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.locale) private var locale
    let header: ThreadProjectHeaderModel
    let onToggle: () -> Void

    var body: some View {
        let locale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let news = LaunchedText.news(header.counts, locale)
        Button(action: onToggle) {
            HStack(spacing: 8) {
                Image(systemName: "chevron.right")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .rotationEffect(.degrees(header.isExpanded ? 90 : 0))
                    .frame(width: 16)
                VStack(alignment: .leading, spacing: 2) {
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Text(Self.title(header, locale))
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(palette.foreground.color)
                            .layoutPriority(1)
                        if let note = header.note {
                            Text(note).font(.caption).foregroundStyle(palette.iconMuted.color)
                        }
                    }
                    .lineLimit(1)
                    if !news.isEmpty {
                        Text(news).font(.footnote).foregroundStyle(palette.foregroundMuted.color).lineLimit(1)
                    }
                }
                Spacer(minLength: 0)
                if header.count > 0 {
                    Text("\(header.count)\(header.isAtLeast ? "+" : "")")
                        .font(.footnote.monospacedDigit())
                        .foregroundStyle(palette.foregroundMuted.color)
                }
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 8)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(Self.spoken(header, news: news, locale))
        .accessibilityValue(header.isExpanded ? GoatL10n.sourceText("Expanded", locale: locale) : GoatL10n.sourceText("Collapsed", locale: locale))
        .accessibilityHint(ThreadListShelf.settled.toggleHint(expanded: header.isExpanded, locale: locale))
        .accessibilityAddTraits([.isButton, .isHeader])
    }

    static func title(_ header: ThreadProjectHeaderModel, _ locale: Locale) -> String {
        header.label ?? GoatL10n.sourceText("No project", locale: locale)
    }

    static func spoken(_ header: ThreadProjectHeaderModel, news: String, _ locale: Locale) -> String {
        [title(header, locale), header.note, ThreadListShelf.settled.countLabel(header.count, isAtLeast: header.isAtLeast, locale: locale), news]
            .compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: ", ")
    }
}
