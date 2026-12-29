import SwiftUI

/// What the model button shows, from left to right.
enum ComposerRailPart: Hashable, Sendable {
    case provider, model(String), speed(Int), infinity, effort(String), chevron
}

/// The button that opens the model picker, in every composer: the provider's mark with the account's colour, and a chevron. A composer
/// with several lines has the room to write the model and its effort between them. The provider and the account are never written,
/// because the mark and its dot stand for them. VoiceOver reads all of it (`ComposerRailPhrase.accessibilityLabel`).
struct ComposerRailPhraseView: View {
    @Environment(\.goatPalette) private var palette
    let phrase: ComposerRailPhrase?
    /// The composer has several lines.
    let isExpanded: Bool

    nonisolated static func parts(of phrase: ComposerRailPhrase?, isExpanded: Bool) -> [ComposerRailPart] {
        guard let phrase else { return [.provider, .chevron] }
        if !isExpanded {
            var compact: [ComposerRailPart] = [.provider]
            if phrase.boltCount > 0 { compact.append(.speed(phrase.boltCount)) }
            if phrase.isPersistent { compact.append(.infinity) }
            compact.append(.chevron)
            return compact
        }
        let model = phrase.modelLabel.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !model.isEmpty else { return [.provider, .chevron] }
        var parts: [ComposerRailPart] = [.provider, .model(model)]
        if phrase.boltCount > 0 { parts.append(.speed(phrase.boltCount)) }
        if phrase.isPersistent {
            parts.append(.infinity)
        } else if let effort = phrase.effortLabel {
            parts.append(.effort(effort))
        }
        return parts + [.chevron]
    }

    var body: some View {
        HStack(spacing: isExpanded ? 5 : 4) {
            ForEach(Self.parts(of: phrase, isExpanded: isExpanded), id: \.self, content: view)
        }
        .padding(.horizontal, 6)
        // Larger, the effort would take the room of the model in a row that cannot grow.
        .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
        .frame(minWidth: GoatTokens.Layout.minTouchTarget, minHeight: GoatTokens.Layout.minTouchTarget)
        .contentShape(Rectangle())
    }

    @ViewBuilder
    private func view(_ part: ComposerRailPart) -> some View {
        switch part {
        case .provider:
            ComposerProviderMark(account: phrase?.account, size: 16, surface: palette.card.color)
        case .model(let name):
            Text(name)
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
                .truncationMode(.middle)
        case .speed(let bolts):
            ComposerSpeedGlyph(level: bolts >= 2 ? .ultrafast : .fast, size: 11, tint: palette.iconMuted.color)
        case .infinity:
            Image(systemName: "infinity")
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
        case .effort(let word):
            // A long model name gives way first.
            Text(ComposerPickerL10n.hostLabel(word))
                .font(.caption.weight(.medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
                .layoutPriority(1)
        case .chevron:
            Image(systemName: "chevron.down")
                .font(.system(size: 9, weight: .semibold))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
        }
    }
}
