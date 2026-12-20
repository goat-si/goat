import SwiftUI

/// RN GoatBotSuggestTray (features/goat-bot/GoatBotSuggestTray.tsx:62-125): a plain rounded list right above the box,
/// one row per suggestion with its label and a muted description. It has no header and no close control on iOS (RN
/// dismisses it only with Android's Back button); it closes when nothing matches or after a pick.
struct GoatBotSuggestTray: View {
    @Environment(\.goatPalette) private var palette
    let items: [GoatBotSuggestion]
    let onSelect: (GoatBotSuggestion) -> Void
    /// The rows' own height, measured; the tray is never taller than its rows.
    @State private var rowsHeight: CGFloat = 0

    /// RN TRAY_MAX_HEIGHT.
    static let maxHeight: CGFloat = 220

    var body: some View {
        viewport
            .padding(.vertical, 4)
            .background(palette.card.color, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: 16, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            }
            .accessibilityElement(children: .contain)
            .accessibilityLabel("Suggestions")
    }

    /// The tray is as tall as its rows, at most `maxHeight`, and gives way when the screen leaves less (RN caps it to the
    /// space left above the composer). ImageRenderer does not paint ScrollView contents, so headless renders draw the
    /// stack, clipped to the same height; iOS keeps the scroller.
    @ViewBuilder
    private var viewport: some View {
        #if os(iOS)
        ScrollView { measuredRows }
            .scrollBounceBehavior(.basedOnSize)
            .frame(maxHeight: cap)
        #else
        measuredRows
            .frame(minHeight: 0, maxHeight: cap, alignment: .top)
            .clipped()
        #endif
    }

    private var cap: CGFloat { min(Self.maxHeight, rowsHeight > 0 ? rowsHeight : Self.maxHeight) }

    private var measuredRows: some View {
        rows.onGeometryChange(for: CGFloat.self) { $0.size.height } action: { rowsHeight = $0 }
    }

    private var rows: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(items) { item in
                Button { onSelect(item) } label: {
                    HStack(spacing: 10) {
                        Text(item.label)
                            .font(.footnote)
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(1)
                            .layoutPriority(1)
                        if !item.description.isEmpty {
                            Text(item.description)
                                .font(.caption)
                                .foregroundStyle(palette.foregroundMuted.color)
                                .lineLimit(1)
                        }
                        Spacer(minLength: 0)
                    }
                    .padding(.horizontal, 16)
                    .frame(maxWidth: .infinity, minHeight: GoatTokens.Layout.minTouchTarget, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Self.accessibilityLabel(item))
            }
        }
    }

    /// RN accessibilityLabelOf.
    static func accessibilityLabel(_ item: GoatBotSuggestion) -> String {
        if item.action != nil { return "\(item.label), \(item.description)" }
        switch item.kind {
        case .thread: return "Mention thread \(item.label)"
        case .machine: return "Mention machine \(item.label)"
        case .command: return "Insert \(item.label)"
        }
    }
}
