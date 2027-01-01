import SwiftUI

struct ThreadDeliverySummary: View {
    @Environment(\.goatPalette) private var palette
    @Environment(\.dynamicTypeSize) private var typeSize
    @Environment(\.goatOpenThreadReference) private var openThread
    @Environment(\.locale) private var locale
    enum Marker {
        case status(Color), symbol(String)
    }

    let title: String
    let note: String
    let marker: Marker
    let machine: String?
    let preview: String
    let target: ThreadDeliveryResolvedTarget?
    let isExpanded: Bool
    let toggleLabel: String
    let onToggle: () -> Void

    var body: some View {
        let touch = GoatTokens.Layout.minTouchTarget
        let canOpen = openThread != nil && target != nil
        let device = CrossThreadText.trimmed(machine).flatMap { $0 == title ? nil : $0 }
        let excerpt = isExpanded ? "" : preview
        let stacked = typeSize.isAccessibilitySize
        let copyLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
        let layout = stacked
            ? AnyLayout(VStackLayout(alignment: .leading, spacing: 2))
            : AnyLayout(HStackLayout(spacing: 6))
        let openOrToggle: () -> Void = {
            if let openThread, let target {
                openThread(target.openTargetID)
            } else {
                onToggle()
            }
        }

        HStack(spacing: 0) {
            Button(action: openOrToggle) {
                Group {
                    switch marker {
                    case .status(let statusColor):
                        Circle().fill(statusColor)
                            .frame(width: GoatTokens.Layout.attentionDotSize, height: GoatTokens.Layout.attentionDotSize)
                    case .symbol(let name):
                        Image(systemName: name)
                            .font(.footnote)
                            .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
                    }
                }
                .frame(width: touch, height: touch)
                .contentShape(Rectangle())
            }
            .accessibilityLabel(CrossThreadCopy.open(title, copyLocale))
            .accessibilityHidden(!canOpen)

            VStack(alignment: .leading, spacing: 2) {
                layout {
                    HStack(spacing: 4) {
                        Text(title)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(palette.foreground.color)
                            .lineLimit(isExpanded ? nil : (stacked ? 3 : 1))
                        if canOpen {
                            Image(systemName: "arrow.up.right")
                                .font(.caption)
                                .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(Rectangle())
                    .onTapGesture(perform: openOrToggle)
                    if !note.isEmpty {
                        Text(note)
                            .font(.caption.weight(.medium))
                            .monospacedDigit()
                            .lineLimit(stacked || isExpanded ? nil : 1)
                            .onTapGesture(perform: onToggle)
                    }
                }
                if device != nil || !excerpt.isEmpty {
                    layout {
                        if let device {
                            Text(device).font(.footnote.weight(.medium))
                                .lineLimit(stacked || isExpanded ? nil : 1)
                            if !stacked, !excerpt.isEmpty { Text("·") }
                        }
                        if !excerpt.isEmpty { Text(excerpt).lineLimit(stacked ? 3 : 1) }
                    }
                    .font(.subheadline)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(Rectangle())
                    .onTapGesture(perform: onToggle)
                }
            }
            .foregroundStyle(palette.foregroundMuted.color)
            .multilineTextAlignment(.leading)
            .accessibilityHidden(true)

            Button(action: onToggle) {
                Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                    .font(.caption.weight(.semibold))
                    .dynamicTypeSize(...DynamicTypeSize.xxxLarge)
                    .frame(width: touch, height: touch)
                    .contentShape(Rectangle())
            }
            .accessibilityLabel([title, note, device, excerpt, toggleLabel]
                .compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: ", "))
        }
        .buttonStyle(.plain)
        .foregroundStyle(palette.iconMuted.color)
        .padding(.vertical, 7)
    }
}
