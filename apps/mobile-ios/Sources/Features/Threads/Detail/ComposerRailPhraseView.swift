import SwiftUI

/// Ordered slots rendered inside `ComposerRailPhraseView` so view order is verified directly by tests.
enum ComposerRailSlot: Equatable, Sendable {
    case speedBolts(Int)
    case provider
    case account(String)
    case modelLabel(String)
    case infinitySymbol
    case effortLabel(String)
    case chevron
}

/// The closed composer rail phrase: provider icon, name, speed bolts, and the effort word or infinity symbol.
/// RN ComposerModelControl.tsx:48-89, 146-185.
struct ComposerRailPhraseView: View {
    @Environment(\.goatPalette) private var palette
    let phrase: ComposerRailPhrase
    var iconOnly: Bool = false

    nonisolated static func slots(for phrase: ComposerRailPhrase, iconOnly: Bool) -> [ComposerRailSlot] {
        var result: [ComposerRailSlot] = []
        if phrase.providerLabel != nil || iconOnly {
            result.append(.provider)
        }
        if !iconOnly {
            if let name = phrase.accountName { result.append(.account(name)) }
            result.append(.modelLabel(phrase.modelLabel))
            if phrase.boltCount > 0 {
                result.append(.speedBolts(phrase.boltCount))
            }
            if phrase.isPersistent {
                result.append(.infinitySymbol)
            } else if let effort = phrase.effortLabel {
                result.append(.effortLabel(effort))
            }
        }
        result.append(.chevron)
        return result
    }

    var body: some View {
        let rendered = Self.slots(for: phrase, iconOnly: iconOnly)
        HStack(spacing: iconOnly ? 4 : 5) {
            ForEach(Array(rendered.enumerated()), id: \.offset) { _, slot in
                slotView(slot)
            }
        }
        .padding(.horizontal, iconOnly ? 6 : 8)
        .frame(minHeight: GoatTokens.Layout.minTouchTarget)
        .contentShape(Rectangle())
    }

    @ViewBuilder
    private func slotView(_ slot: ComposerRailSlot) -> some View {
        switch slot {
        case .speedBolts(let count):
            ComposerSpeedGlyph(
                level: count >= 2 ? .ultrafast : .fast,
                size: 11,
                tint: palette.iconMuted.color
            )
        case .provider:
            ComposerProviderMark(account: phrase.account, size: iconOnly ? 16 : 14, surface: palette.card.color)
        case .account(let name):
            Text(name)
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
                .truncationMode(.tail)
                .frame(maxWidth: 88, alignment: .leading)
                .fixedSize(horizontal: true, vertical: false)
        case .modelLabel(let text):
            Text(text)
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
                .truncationMode(.middle)
        case .infinitySymbol:
            Image(systemName: "infinity")
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(palette.iconMuted.color)
                .accessibilityHidden(true)
        case .effortLabel(let effort):
            Text(ComposerPickerL10n.hostLabel(effort))
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(palette.foregroundMuted.color)
                .lineLimit(1)
        case .chevron:
            Image(systemName: "chevron.down")
                .font(.system(size: 9, weight: .semibold))
                .foregroundStyle(palette.iconMuted.color)
        }
    }
}
