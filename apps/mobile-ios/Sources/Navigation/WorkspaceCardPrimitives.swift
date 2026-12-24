import SwiftUI

/// RN Recessed Precision derived surface colors that complement `GoatColorPalette`
/// without mutating read-only `GoatTokens.swift`.
public enum RNWorkspaceSurfaces {
    /// The flat Threads and Inbox lists use a white canvas without changing grouped screens.
    static func listCanvas(for palette: GoatColorPalette) -> GoatHexColor {
        isDark(palette) ? palette.screen : GoatHexColor(hex: 0xFFFFFF)
    }

    /// Returns true when the resolved palette is dark mode.
    public static func isDark(_ palette: GoatColorPalette) -> Bool {
        palette.screen.relativeLuminance < 0.5
    }

    /// Exact RN `threadSelected` fill (`#FFFFFF` Light / `#2C3038` Dark) for the Muse dock active tab pill.
    public static func threadSelected(for palette: GoatColorPalette) -> Color {
        isDark(palette)
            ? GoatHexColor(hex: 0x2C3038).color
            : GoatHexColor(hex: 0xFFFFFF).color
    }

    /// Exact RN `cardAlt` (`surfaceRaised`, `#FDFDFE` Light / `#2B2E35` Dark) for Inbox decision & approval cards.
    public static func cardAlt(for palette: GoatColorPalette) -> Color {
        isDark(palette)
            ? GoatHexColor(hex: 0x2B2E35).color
            : GoatHexColor(hex: 0xFDFDFE).color
    }

    /// Exact RN `--color-card` (`#EFF1F5` Light / `#24262C` Dark): soft surface fill for Inbox grouped card rows
    /// and the active segment of the Grouped/Focus toggle (`generated-uniwind-default-theme-variables.json`).
    public static func rnCardHex(for palette: GoatColorPalette) -> GoatHexColor {
        isDark(palette) ? palette.card : palette.groupedCard
    }

    public static func rnCard(for palette: GoatColorPalette) -> Color {
        rnCardHex(for: palette).color
    }

    /// Exact RN `--color-grouped-card` (`#FDFDFE` Light / `#2B2E35` Dark): raised white header surface for Inbox
    /// machine group headers, unselected Inbox filter pills, the Grouped/Focus outer track, and Bots status chips.
    public static func rnGroupedCardHex(for palette: GoatColorPalette) -> GoatHexColor {
        isDark(palette) ? palette.groupedCard : palette.card
    }

    public static func rnGroupedCard(for palette: GoatColorPalette) -> Color {
        rnGroupedCardHex(for: palette).color
    }

    /// Exact RN `--color-secondary` (`#EFF1F5` Light / `#24262C` Dark): borderless secondary pill fill for
    /// Inbox Focus approval actions (`Allow session`, `Decline`) and footer controls (`Next`, `Open thread`).
    public static func rnSecondaryPillHex(for palette: GoatColorPalette) -> GoatHexColor {
        isDark(palette) ? palette.card : palette.groupedCard
    }

    public static func rnSecondaryPill(for palette: GoatColorPalette) -> Color {
        rnSecondaryPillHex(for: palette).color
    }

    /// Exact RN `borderSubtle` (`70%` opacity hairline) for flat row and inset group separators.
    public static func borderSubtle(for palette: GoatColorPalette) -> Color {
        palette.border.color.opacity(0.7)
    }
}

/// Sizes of every chip in a filter strip. Selection changes colors only.
enum WorkspaceChipMetrics {
    static let height: CGFloat = 34
    static let horizontalPadding: CGFloat = 12
    static let verticalPadding: CGFloat = 6
    static let gap: CGFloat = 6
    static let spacing: CGFloat = 8
    static let labelSize: CGFloat = 14
    static let iconSize: CGFloat = 14

    /// How much of a chip shows, its words and its pill alike.
    static func opacity(isEnabled: Bool, isPressed: Bool) -> Double {
        guard isEnabled else { return 0.45 }
        return isPressed ? 0.72 : 1
    }
}

/// The space a chip's words get inside the 34 pt pill.
private struct WorkspaceChipPadding: ViewModifier {
    func body(content: Content) -> some View {
        content
            .padding(.horizontal, WorkspaceChipMetrics.horizontalPadding)
            .padding(.vertical, WorkspaceChipMetrics.verticalPadding)
            .frame(minHeight: WorkspaceChipMetrics.height)
    }
}

/// The capsule of a chip. Its glass or fill covers the pill and nothing around it.
private struct WorkspaceChipSurface: ViewModifier {
    @Environment(\.goatPalette) private var palette
    @Environment(\.reviewForceMaterialFallback) private var forcesOpaque
    let isSelected: Bool
    let isGlass: Bool

    func body(content: Content) -> some View {
        let shape = Capsule(style: .continuous)
        if isGlass, !isSelected, !forcesOpaque {
            content.workspaceFloatingGlass(palette, in: shape, interactive: true)
        } else {
            content
                .background(isSelected ? palette.primary.color : palette.card.color, in: shape)
                .overlay(shape.strokeBorder(isSelected ? Color.clear : palette.border.color, lineWidth: GoatTokens.Layout.borderWidth))
        }
    }
}

/// The chip of a filter strip. The style draws the pill and then adds the clear 44 pt touch area. A Menu uses
/// `workspaceChipMenu`, which looks the same.
struct WorkspaceChipStyle: ButtonStyle {
    var isSelected = false
    var isGlass = false

    func makeBody(configuration: Configuration) -> some View {
        WorkspaceChipBody(label: configuration.label, isPressed: configuration.isPressed, isSelected: isSelected, isGlass: isGlass)
    }
}

private struct WorkspaceChipBody<Label: View>: View {
    @Environment(\.isEnabled) private var isEnabled
    let label: Label
    let isPressed: Bool
    let isSelected: Bool
    let isGlass: Bool

    var body: some View {
        label
            .modifier(WorkspaceChipPadding())
            .modifier(WorkspaceChipSurface(isSelected: isSelected, isGlass: isGlass))
            .opacity(WorkspaceChipMetrics.opacity(isEnabled: isEnabled, isPressed: isPressed))
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
    }
}

/// The words of a menu chip and its touch area, without the pill. It reports the press, because the pill dims with the words.
private struct WorkspaceChipMenuStyle: ButtonStyle {
    @Binding var pillHeight: CGFloat
    @Binding var isPressed: Bool

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .modifier(WorkspaceChipPadding())
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { pillHeight = $0 }
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
            .onChange(of: configuration.isPressed, initial: true) { _, pressed in isPressed = pressed }
    }
}

/// Glass anywhere inside a Menu, its button style included, is stretched over the whole 44 pt touch area on iOS 27. The pill
/// is drawn behind the Menu instead, as tall as the words with their padding.
private struct WorkspaceChipMenuModifier: ViewModifier {
    @Environment(\.isEnabled) private var isEnabled
    let isSelected: Bool
    let isGlass: Bool
    @State private var pillHeight = WorkspaceChipMetrics.height
    @State private var isPressed = false

    func body(content: Content) -> some View {
        content
            .menuStyle(.button)
            .buttonStyle(WorkspaceChipMenuStyle(pillHeight: $pillHeight, isPressed: $isPressed))
            .menuIndicator(.hidden)
            .background {
                Color.clear
                    .frame(height: pillHeight)
                    .modifier(WorkspaceChipSurface(isSelected: isSelected, isGlass: isGlass))
                    .accessibilityHidden(true)
            }
            .opacity(WorkspaceChipMetrics.opacity(isEnabled: isEnabled, isPressed: isPressed))
    }
}

extension View {
    /// Draws a Menu as a chip.
    func workspaceChipMenu(isSelected: Bool = false, isGlass: Bool = false) -> some View {
        modifier(WorkspaceChipMenuModifier(isSelected: isSelected, isGlass: isGlass))
    }

    /// Lets the shadows of a horizontal chip strip fade out. The scroll view would cut them at its edges, and a list below
    /// it would paint over them: both leave a gray band with a hard lower edge.
    func workspaceChipStripShadows() -> some View {
        scrollClipDisabled().zIndex(1)
    }
}

/// What a chip says: an icon, a name, a count and a chevron. The pill comes from `WorkspaceChipStyle`.
struct WorkspaceChipLabel<Leading: View>: View {
    @Environment(\.goatPalette) private var palette
    let label: String
    var count: Int?
    var isSelected = false
    var trailingSymbol: String?
    @ViewBuilder let leading: () -> Leading

    var body: some View {
        HStack(spacing: WorkspaceChipMetrics.gap) {
            leading()
            Text(label)
                .goatScaledFont(size: WorkspaceChipMetrics.labelSize, weight: .medium)
                .foregroundStyle(isSelected ? palette.primaryForeground.color : palette.foreground.color)
                .lineLimit(1)
                .goatTabularDigits()
            if let count {
                Text("\(count)")
                    .goatScaledFont(size: WorkspaceChipMetrics.labelSize, weight: .medium)
                    .foregroundStyle(isSelected ? palette.primaryForeground.color : palette.foregroundMuted.color)
                    .goatTabularDigits()
            }
            if let trailingSymbol {
                Image(systemName: trailingSymbol)
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(isSelected ? palette.primaryForeground.color : palette.iconMuted.color)
                    .accessibilityHidden(true)
            }
        }
    }
}

extension WorkspaceChipLabel where Leading == EmptyView {
    init(label: String, count: Int? = nil, isSelected: Bool = false, trailingSymbol: String? = nil) {
        self.init(label: label, count: count, isSelected: isSelected, trailingSymbol: trailingSymbol) { EmptyView() }
    }
}

extension WorkspaceChipLabel where Leading == WorkspaceChipIcon {
    init(label: String, systemImage: String, count: Int? = nil, isSelected: Bool = false, trailingSymbol: String? = nil) {
        self.init(label: label, count: count, isSelected: isSelected, trailingSymbol: trailingSymbol) {
            WorkspaceChipIcon(systemImage: systemImage, isSelected: isSelected)
        }
    }
}

struct WorkspaceChipIcon: View {
    @Environment(\.goatPalette) private var palette
    let systemImage: String
    let isSelected: Bool

    var body: some View {
        Image(systemName: systemImage)
            .font(.system(size: WorkspaceChipMetrics.iconSize, weight: .medium))
            .foregroundStyle(isSelected ? palette.primaryForeground.color : palette.iconMuted.color)
            .accessibilityHidden(true)
    }
}

/// The same chip as a plain view, for a label that opens nothing or a button with a style of its own (machine pills).
struct RNCompactChip<Leading: View>: View {
    let label: String
    let isSelected: Bool
    let trailingSymbol: String?
    let isDisabled: Bool
    /// RN `<Chip glass />` (machine pills): floating glass instead of the opaque card fill.
    let isGlass: Bool
    @ViewBuilder let leading: () -> Leading

    init(
        label: String,
        isSelected: Bool = false,
        trailingSymbol: String? = nil,
        isDisabled: Bool = false,
        isGlass: Bool = false,
        @ViewBuilder leading: @escaping () -> Leading = { EmptyView() }
    ) {
        self.label = label
        self.isSelected = isSelected
        self.trailingSymbol = trailingSymbol
        self.isDisabled = isDisabled
        self.isGlass = isGlass
        self.leading = leading
    }

    var body: some View {
        WorkspaceChipLabel(label: label, isSelected: isSelected, trailingSymbol: trailingSymbol, leading: leading)
            .modifier(WorkspaceChipPadding())
            .modifier(WorkspaceChipSurface(isSelected: isSelected, isGlass: isGlass))
            .opacity(isDisabled ? 0.45 : 1.0)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
    }
}

/// Exact RN iOS inset-grouped `ListSection` (`cornerRadius: 24`, `groupedCard`, `1px` outer border).
struct RNInsetListSection<Content: View, Trailing: View>: View {
    @Environment(\.goatPalette) private var palette
    let title: String?
    let footer: String?
    @ViewBuilder let trailing: () -> Trailing
    @ViewBuilder let content: () -> Content

    init(
        title: String? = nil,
        footer: String? = nil,
        @ViewBuilder trailing: @escaping () -> Trailing = { EmptyView() },
        @ViewBuilder content: @escaping () -> Content
    ) {
        self.title = title
        self.footer = footer
        self.trailing = trailing
        self.content = content
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let title {
                HStack(alignment: .center, spacing: 8) {
                    Text(title)
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(palette.foregroundMuted.color)
                        .lineLimit(1)
                    Spacer(minLength: 8)
                    trailing()
                }
                .padding(.horizontal, 8)
            }

            VStack(spacing: 0) {
                content()
            }
            .background(palette.groupedCard.color)
            .clipShape(RoundedRectangle(cornerRadius: 24, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 24, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )

            if let footer {
                Text(footer)
                    .font(.system(size: 12, weight: .regular))
                    .foregroundStyle(palette.foregroundMuted.color)
                    .padding(.horizontal, 12)
            }
        }
    }
}

extension View {
    /// Exact RN `20pt` rounded `cardAlt` container for Inbox approval & durable decision cards.
    func rnInboxCardStyle(_ palette: GoatColorPalette, radius: CGFloat = 20) -> some View {
        self
            .background(RNWorkspaceSurfaces.cardAlt(for: palette))
            .clipShape(RoundedRectangle(cornerRadius: radius, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: radius, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
    }
}

/// Borderless recessed capsule action button for secondary actions inside `.goatCardStyle` cards (`PHIL-01`, `INV-03`).
/// Eliminates nested pill borders inside bordered cards while preserving the `44pt` touch floor.
struct GoatCardActionButton: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    let systemImage: String?
    let isDestructive: Bool
    let isFullWidth: Bool
    let isDisabled: Bool
    let horizontalPadding: CGFloat
    let minHeight: CGFloat
    let backgroundOverride: Color?
    let action: () -> Void

    init(
        _ title: String,
        systemImage: String? = nil,
        isDestructive: Bool = false,
        isFullWidth: Bool = false,
        isDisabled: Bool = false,
        horizontalPadding: CGFloat = 14,
        minHeight: CGFloat = GoatTokens.Layout.minTouchTarget,
        background: Color? = nil,
        action: @escaping () -> Void
    ) {
        self.title = title
        self.systemImage = systemImage
        self.isDestructive = isDestructive
        self.isFullWidth = isFullWidth
        self.isDisabled = isDisabled
        self.horizontalPadding = horizontalPadding
        self.minHeight = minHeight
        self.backgroundOverride = background
        self.action = action
    }

    var body: some View {
        Button(action: action) {
            HStack(spacing: 6) {
                if let systemImage {
                    Image(systemName: systemImage)
                        .font(.system(size: 14, weight: .medium))
                }
                Text(title)
                    .font(GoatTokens.Typography.pill)
            }
            .foregroundStyle(isDestructive ? palette.danger.color : palette.foreground.color)
            .padding(.horizontal, horizontalPadding)
            .frame(maxWidth: isFullWidth ? .infinity : nil)
            .frame(minHeight: minHeight)
            .background(backgroundOverride ?? palette.groupedCard.color)
            .clipShape(Capsule())
            .opacity(isDisabled ? 0.45 : 1.0)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(isDisabled)
    }
}

/// Borderless recessed circular icon button for compact icon actions inside `.goatCardStyle` cards (`PHIL-01`, `INV-03`).
struct GoatCardIconButton: View {
    @Environment(\.goatPalette) private var palette
    let systemImage: String
    let accessibilityLabel: String
    let isDisabled: Bool
    let action: () -> Void

    init(
        systemImage: String,
        accessibilityLabel: String,
        isDisabled: Bool = false,
        action: @escaping () -> Void
    ) {
        self.systemImage = systemImage
        self.accessibilityLabel = accessibilityLabel
        self.isDisabled = isDisabled
        self.action = action
    }

    var body: some View {
        Button(action: action) {
            Image(systemName: systemImage)
                .font(.system(size: 15, weight: .medium))
                .foregroundStyle(palette.icon.color)
                .frame(width: GoatTokens.Layout.minTouchTarget, height: GoatTokens.Layout.minTouchTarget)
                .background(palette.groupedCard.color)
                .clipShape(Circle())
                .opacity(isDisabled ? 0.45 : 1.0)
                .contentShape(Circle())
        }
        .buttonStyle(.plain)
        .disabled(isDisabled)
        .accessibilityLabel(accessibilityLabel)
    }
}

/// Unified flat choice row for Settings cards (`PHIL-01`, `PHIL-05`):
/// zero nested fills/borders and a single right-aligned monochrome checkmark when selected.
struct GoatFlatChoiceRow: View {
    @Environment(\.goatPalette) private var palette
    let title: String
    let subtitle: String?
    let isSelected: Bool
    let action: () -> Void

    init(
        title: String,
        subtitle: String? = nil,
        isSelected: Bool,
        action: @escaping () -> Void
    ) {
        self.title = title
        self.subtitle = subtitle
        self.isSelected = isSelected
        self.action = action
    }

    var body: some View {
        Button(action: action) {
            HStack(alignment: .center, spacing: 10) {
                VStack(alignment: .leading, spacing: 3) {
                    Text(title)
                        .font(.system(size: 15, weight: isSelected ? .semibold : .medium))
                        .foregroundStyle(palette.foreground.color)
                    if let subtitle {
                        Text(subtitle)
                            .font(GoatTokens.Typography.caption)
                            .foregroundStyle(palette.foregroundMuted.color)
                            .multilineTextAlignment(.leading)
                    }
                }
                Spacer(minLength: 8)
                if isSelected {
                    Image(systemName: "checkmark")
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(palette.primary.color)
                        .accessibilityHidden(true)
                }
            }
            .padding(.vertical, 6)
            .frame(minHeight: GoatTokens.Layout.minTouchTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }
}

/// Borderless recessed route indicator for use inside `.goatCardStyle` cards (`PHIL-01`, `INV-03`).
/// Mirrors `GoatRouteBadge` telemetry without nesting an inner capsule border inside a bordered card.
struct GoatCardRouteBadge: View {
    @Environment(\.goatPalette) private var palette
    let routeKind: ConnectionRouteKind
    let latencyMillis: Int?

    init(routeKind: ConnectionRouteKind, latencyMillis: Int? = nil) {
        self.routeKind = routeKind
        self.latencyMillis = latencyMillis
    }

    var body: some View {
        HStack(spacing: 5) {
            Image(systemName: routeKind.sfSymbol)
                .font(.system(size: 11, weight: .semibold))
                .foregroundStyle(routeColor)
                .accessibilityHidden(true)
            Text(routeKind.rawValue)
                .font(GoatTokens.Typography.badge)
                .foregroundStyle(palette.foreground.color)
                .lineLimit(1)
            if let latencyMillis {
                Text("\(latencyMillis)ms")
                    .font(GoatTokens.Typography.badge)
                    .foregroundStyle(palette.foregroundMuted.color)
                    .goatTabularDigits()
                    .lineLimit(1)
            }
        }
        .lineLimit(1)
        .fixedSize(horizontal: true, vertical: false)
        .padding(.horizontal, 9)
        .padding(.vertical, 4)
        .background(palette.card.color)
        .clipShape(Capsule())
        .layoutPriority(1)
    }

    private var routeColor: Color {
        switch routeKind {
        case .directLAN, .tailscaleDirect:
            return palette.statusOnline.color
        case .penRelay:
            return palette.focus.color
        }
    }
}
