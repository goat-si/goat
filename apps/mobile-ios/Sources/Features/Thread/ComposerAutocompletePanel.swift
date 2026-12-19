import SwiftUI
import UniformTypeIdentifiers

/// Live `@mention` and `/slash` autocomplete sheet/panel docked above the composer.
public struct ComposerAutocompletePanel: View {
    @Environment(\.goatPalette) private var palette
    public let items: [ComposerAutocompleteItem]
    public let onSelect: (ComposerAutocompleteItem) -> Void

    public init(
        items: [ComposerAutocompleteItem],
        onSelect: @escaping (ComposerAutocompleteItem) -> Void
    ) {
        self.items = items
        self.onSelect = onSelect
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(items) { item in
                Button {
                    onSelect(item)
                } label: {
                    HStack(spacing: 10) {
                        Image(systemName: item.sfSymbol)
                            .font(.system(size: 14, weight: .medium))
                            .foregroundStyle(palette.icon.color)
                            .frame(width: 24)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(item.title)
                                .font(GoatTokens.Typography.pill)
                                .foregroundStyle(palette.foreground.color)
                            Text(item.subtitle)
                                .font(GoatTokens.Typography.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .lineLimit(1)
                        }
                        Spacer()
                    }
                    .padding(.horizontal, 12)
                    .frame(minHeight: GoatTokens.Layout.minTouchTarget)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)

                if item.id != items.last?.id {
                    Divider().overlay(palette.border.color)
                }
            }
        }
        .background(palette.card.color)
        .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
        )
    }
}
