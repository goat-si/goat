import SwiftUI

/// Horizontal wrapping layout matching RN `flex-row flex-wrap gap-2` for filter pills and action bars.
struct SettingsWrapFlowLayout: Layout {
    var spacing: CGFloat = 8
    var lineSpacing: CGFloat = 8

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let maxWidth = proposal.width ?? .infinity
        var width: CGFloat = 0
        var height: CGFloat = 0
        var lineWidth: CGFloat = 0
        var lineHeight: CGFloat = 0

        let subProposal = ProposedViewSize(width: maxWidth.isFinite ? maxWidth : nil, height: nil)
        for subview in subviews {
            let measured = subview.sizeThatFits(subProposal)
            let size = CGSize(width: min(measured.width, maxWidth), height: measured.height)
            if lineWidth > 0 && lineWidth + spacing + size.width > maxWidth {
                width = max(width, lineWidth)
                height += lineHeight + lineSpacing
                lineWidth = size.width
                lineHeight = size.height
            } else {
                if lineWidth > 0 { lineWidth += spacing }
                lineWidth += size.width
                lineHeight = max(lineHeight, size.height)
            }
        }
        width = max(width, lineWidth)
        height += lineHeight
        return CGSize(width: min(width, maxWidth), height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var x = bounds.minX
        var y = bounds.minY
        var lineHeight: CGFloat = 0
        let subProposal = ProposedViewSize(width: bounds.width, height: nil)

        for subview in subviews {
            let measured = subview.sizeThatFits(subProposal)
            let width = min(measured.width, bounds.width)
            if x > bounds.minX && x + width > bounds.maxX {
                x = bounds.minX
                y += lineHeight + lineSpacing
                lineHeight = 0
            }
            subview.place(
                at: CGPoint(x: x, y: y),
                proposal: ProposedViewSize(width: width, height: measured.height)
            )
            x += width + spacing
            lineHeight = max(lineHeight, measured.height)
        }
    }
}

/// Primary solid ink capsule pill label (RN `bg-foreground text-screen rounded-full min-h-11 px-4`).
struct SettingsPrimaryPillLabel: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    var compact: Bool = false

    var body: some View {
        Text(title)
            .font(compact ? .caption.weight(.medium) : .subheadline.weight(.medium))
            .foregroundStyle(palette.screen.color)
            .padding(.horizontal, compact ? 14 : 16)
            .padding(.vertical, compact ? 8 : 10)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .background(palette.foreground.color)
            .clipShape(Capsule())
    }
}

/// Outlined surface capsule pill label (RN `rounded-full border border-border bg-card min-h-11 px-4`).
struct SettingsOutlinedPillLabel: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    var selected: Bool = false
    var compact: Bool = false

    var body: some View {
        Text(title)
            .font(compact ? .caption.weight(.medium) : .subheadline.weight(.medium))
            .foregroundStyle(selected ? palette.screen.color : palette.foreground.color)
            .padding(.horizontal, compact ? 14 : 16)
            .padding(.vertical, compact ? 8 : 10)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .background(selected ? palette.foreground.color : palette.card.color)
            .clipShape(Capsule())
            .overlay(
                Capsule()
                    .strokeBorder(selected ? palette.foreground.color : palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
    }
}

/// Small read-only status/mode capsule pill (RN `ChannelBadgePill` / `StatusPill`).
struct SettingsBadgePill: View {
    enum Tone {
        case neutral
        case success
        case warning
        case danger
    }

    @Environment(\.goatPalette) private var palette
    let text: String
    var tone: Tone = .neutral

    var body: some View {
        Text(text)
            .font(.caption.weight(.medium))
            .foregroundStyle(foreground)
            .padding(.horizontal, 10)
            .padding(.vertical, 4)
            .background(palette.screen.color)
            .clipShape(Capsule())
            .overlay(
                Capsule()
                    .strokeBorder(border, lineWidth: GoatTokens.Layout.borderWidth)
            )
    }

    private var foreground: Color {
        switch tone {
        case .neutral: palette.foregroundMuted.color
        case .success: palette.statusOnline.color
        case .warning: palette.warning.color
        case .danger: palette.danger.color
        }
    }

    private var border: Color {
        switch tone {
        case .neutral: palette.border.color
        case .success: palette.statusOnline.color.opacity(0.35)
        case .warning: palette.warning.color.opacity(0.35)
        case .danger: palette.danger.color.opacity(0.35)
        }
    }
}

/// Bordered text input styling matching RN `min-h-11 rounded-xl border border-border bg-screen px-3`.
struct SettingsBorderedInputFieldStyle: ViewModifier {
    @Environment(\.goatPalette) private var palette
    var useScreenBackground: Bool = true

    func body(content: Content) -> some View {
        content
            .font(.subheadline)
            .foregroundStyle(palette.foreground.color)
            .padding(.horizontal, 12)
            .padding(.vertical, 10)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .background(useScreenBackground ? palette.screen.color : palette.card.color)
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
    }
}

extension View {
    func settingsBorderedInput(useScreenBackground: Bool = true) -> some View {
        modifier(SettingsBorderedInputFieldStyle(useScreenBackground: useScreenBackground))
    }

    /// Cohesive rounded card (`rounded-2xl border border-border bg-card p-4`) for Channels/Connectors.
    func settingsPanelCard(_ palette: GoatColorPalette, radius: CGFloat = GoatTokens.Radius.card, padding: CGFloat = 16) -> some View {
        self
            .padding(padding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(palette.card.color)
            .clipShape(RoundedRectangle(cornerRadius: radius, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: radius, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
    }
}
