import Foundation
import SwiftUI

/// Platform-independent sRGB color representation supporting exact hex serialization and WCAG 2.2 contrast math.
public struct GoatHexColor: Sendable, Equatable, Hashable {
    public let red: UInt8
    public let green: UInt8
    public let blue: UInt8

    public init(hex: UInt32) {
        self.red = UInt8((hex >> 16) & 0xFF)
        self.green = UInt8((hex >> 8) & 0xFF)
        self.blue = UInt8(hex & 0xFF)
    }

    public init(red: UInt8, green: UInt8, blue: UInt8) {
        self.red = red
        self.green = green
        self.blue = blue
    }

    public var hexString: String {
        String(format: "#%02X%02X%02X", red, green, blue)
    }

    public var color: Color {
        Color(
            .sRGB,
            red: Double(red) / 255.0,
            green: Double(green) / 255.0,
            blue: Double(blue) / 255.0,
            opacity: 1.0
        )
    }

    /// Relative luminance per WCAG 2.2 (0.0 black ... 1.0 white).
    public var relativeLuminance: Double {
        func linearize(_ channel: UInt8) -> Double {
            let s = Double(channel) / 255.0
            return s <= 0.04045 ? (s / 12.92) : pow((s + 0.055) / 1.055, 2.4)
        }
        return 0.2126 * linearize(red) + 0.7152 * linearize(green) + 0.0722 * linearize(blue)
    }

    /// WCAG 2.2 contrast ratio against `other` (range `1.0 ... 21.0`).
    public func contrastRatio(against other: GoatHexColor) -> Double {
        let l1 = max(relativeLuminance, other.relativeLuminance)
        let l2 = min(relativeLuminance, other.relativeLuminance)
        return (l1 + 0.05) / (l2 + 0.05)
    }
}

/// Complete neutral-chrome + semantic-only palette for GOAT 2 Native iOS, synced to the
/// `DESIGN.md` Recessed Precision canon (§2.1 surfaces, §2.2 ink, §10.2 mobile floor).
///
/// Rules:
/// - Neutral chrome: primary CTAs, selected pills, tabs, and switches stay theme-relative ink (`#15171B` / `#F1F2F5`).
/// - Semantic hue only: focus/links, status (`attention`, `statusOnline`, `warning`, `danger`), and PR badges.
/// - Flat opaque surfaces: zero gradients on cards, zero one-sided accent stripes, zero pure `#000000` canvas.
/// - Recessed floor, raised work: porcelain `#F1F2F4` / obsidian `#0B0B0D` floor under raised cards (`PHIL-01`).
public struct GoatColorPalette: Sendable, Equatable {
    // Surfaces (flat opaque; L0 floor is porcelain #F1F2F4 / obsidian #0B0B0D, never #000000)
    public let screen: GoatHexColor
    /// L2 raised card (`--surface-bevel-inner` light, `--surface-bevel-outer` dark).
    public let card: GoatHexColor
    /// Grouped controls: buttons, chips, search wells and secondary fills.
    public let groupedCard: GoatHexColor
    public let border: GoatHexColor
    /// L3 bottom-sheet surface (RN `--color-sheet`).
    public let sheet: GoatHexColor
    /// Recessed groove for sliders and trays (`--surface-row-selected`).
    public let recessedTray: GoatHexColor
    /// Tonal fill of a selected row inside a raised card (marks the choice once, `PHIL-01`).
    public let rowSelected: GoatHexColor

    // Neutral Chrome & Ink
    public let foreground: GoatHexColor
    public let foregroundMuted: GoatHexColor
    public let primary: GoatHexColor
    public let primaryForeground: GoatHexColor
    public let icon: GoatHexColor
    public let iconMuted: GoatHexColor

    // Semantic Hue (strictly reserved for focus/links, status, and PR badges)
    public let focus: GoatHexColor
    public let attention: GoatHexColor
    public let statusOnline: GoatHexColor
    public let warning: GoatHexColor
    public let danger: GoatHexColor
    public let prOpen: GoatHexColor
    public let prMerged: GoatHexColor
    public let prClosed: GoatHexColor
    public let prDraft: GoatHexColor

    // Diff & Terminal semantic tokens (flat opaque surfaces meeting WCAG AA)
    public let diffAddForeground: GoatHexColor
    public let diffAddSurface: GoatHexColor
    public let diffRemoveForeground: GoatHexColor
    public let diffRemoveSurface: GoatHexColor
    public let diffHunkForeground: GoatHexColor
    public let diffHunkSurface: GoatHexColor
    public let terminalCanvas: GoatHexColor
    public let terminalForeground: GoatHexColor
    public let terminalMuted: GoatHexColor

    /// How marks in replies are drawn.
    public var marks = GoatMarkTheme.plain

    /// High-contrast solid crimson stop-action fill guaranteed >= 4.5:1 with white foreground in both Light and Dark.
    public var stopActionFill: GoatHexColor {
        isDark ? GoatHexColor(hex: 0xDC2626) : GoatHexColor(hex: 0x9E1C22)
    }

    public static let light = GoatColorPalette(
        screen: GoatHexColor(hex: 0xF1F2F4),
        card: GoatHexColor(hex: 0xFDFDFE),
        groupedCard: GoatHexColor(hex: 0xEAECF0),
        border: GoatHexColor(hex: 0xDCDFE5),
        sheet: GoatHexColor(hex: 0xF1F2F4),
        recessedTray: GoatHexColor(hex: 0xE0E4EB),
        rowSelected: GoatHexColor(hex: 0xE0E4EB),
        foreground: GoatHexColor(hex: 0x15171B),
        foregroundMuted: GoatHexColor(hex: 0x363E49),
        primary: GoatHexColor(hex: 0x15171B),
        primaryForeground: GoatHexColor(hex: 0xFFFFFF),
        icon: GoatHexColor(hex: 0x15171B),
        iconMuted: GoatHexColor(hex: 0x555E6B),
        // Canon --signal-needs: the legacy #0169CC falls to 4.23:1 on recessed trays and selected rows.
        focus: GoatHexColor(hex: 0x115EA6),
        // Canon --signal-warning: the legacy #B45309 falls to 4.49:1 on the porcelain floor.
        attention: GoatHexColor(hex: 0x9A4708),
        // Canon --signal-success: the legacy #059669 falls to 3.36:1 on the porcelain floor and is used as text.
        statusOnline: GoatHexColor(hex: 0x0F6D43),
        warning: GoatHexColor(hex: 0x9A4708),
        danger: GoatHexColor(hex: 0xC10007),
        prOpen: GoatHexColor(hex: 0x0F6D43),
        prMerged: GoatHexColor(hex: 0x7C3AED),
        prClosed: GoatHexColor(hex: 0xC10007),
        prDraft: GoatHexColor(hex: 0x5D5D5D),
        diffAddForeground: GoatHexColor(hex: 0x047857),
        diffAddSurface: GoatHexColor(hex: 0xECFDF5),
        diffRemoveForeground: GoatHexColor(hex: 0xB91C1C),
        diffRemoveSurface: GoatHexColor(hex: 0xFEF2F2),
        diffHunkForeground: GoatHexColor(hex: 0x0169CC),
        diffHunkSurface: GoatHexColor(hex: 0xEFF6FF),
        terminalCanvas: GoatHexColor(hex: 0x181818),
        terminalForeground: GoatHexColor(hex: 0xECECEC),
        terminalMuted: GoatHexColor(hex: 0xA3A3A3)
    )

    public static let dark = GoatColorPalette(
        screen: GoatHexColor(hex: 0x0B0B0D),
        card: GoatHexColor(hex: 0x24262C),
        groupedCard: GoatHexColor(hex: 0x2B2E35),
        border: GoatHexColor(hex: 0x2D3038),
        sheet: GoatHexColor(hex: 0x0B0B0D),
        recessedTray: GoatHexColor(hex: 0x23262D),
        rowSelected: GoatHexColor(hex: 0x2C3038),
        foreground: GoatHexColor(hex: 0xF1F2F5),
        foregroundMuted: GoatHexColor(hex: 0xBCC2CF),
        primary: GoatHexColor(hex: 0xF1F2F5),
        primaryForeground: GoatHexColor(hex: 0x15171B),
        icon: GoatHexColor(hex: 0xF1F2F5),
        iconMuted: GoatHexColor(hex: 0x9BA3B3),
        focus: GoatHexColor(hex: 0x339CFF),
        attention: GoatHexColor(hex: 0xFBBF24),
        statusOnline: GoatHexColor(hex: 0x34D399),
        warning: GoatHexColor(hex: 0xFBBF24),
        danger: GoatHexColor(hex: 0xF87171),
        prOpen: GoatHexColor(hex: 0x34D399),
        prMerged: GoatHexColor(hex: 0xA78BFA),
        prClosed: GoatHexColor(hex: 0xF87171),
        prDraft: GoatHexColor(hex: 0xA3A3A3),
        diffAddForeground: GoatHexColor(hex: 0x34D399),
        diffAddSurface: GoatHexColor(hex: 0x132A22),
        diffRemoveForeground: GoatHexColor(hex: 0xF87171),
        diffRemoveSurface: GoatHexColor(hex: 0x30181A),
        diffHunkForeground: GoatHexColor(hex: 0x60A5FA),
        diffHunkSurface: GoatHexColor(hex: 0x192433),
        terminalCanvas: GoatHexColor(hex: 0x141414),
        terminalForeground: GoatHexColor(hex: 0xECECEC),
        terminalMuted: GoatHexColor(hex: 0xA3A3A3)
    )

    public static func resolved(for colorScheme: ColorScheme) -> GoatColorPalette {
        colorScheme == .dark ? .dark : .light
    }

    /// True for dark color palettes (obsidian floor luminance `< 0.2`), covering both base `.dark`
    /// and all 6 curated dark palettes (`GoatThemePaletteID.*.darkPalette`).
    public var isDark: Bool {
        screen.relativeLuminance < 0.2
    }

    /// Hairline divider: the border at 70% (RN `--color-border-subtle`), for real boundaries only (`PHIL-01`).
    public var hairlineColor: Color {
        border.color.opacity(0.7)
    }

    /// Opaque WCAG 2.2 AA (`>= 4.5:1`) foreground & surface colors for Pull Request status badges
    /// across all 6 curated light/dark palettes and base `.light`/`.dark` (`P0-16`).
    public func prStatusBadgeColors(
        state: PrState,
        isDraft: Bool
    ) -> (foreground: GoatHexColor, background: GoatHexColor) {
        let effectiveDraft = state == .draft || (state == .open && isDraft)
        if isDark {
            if effectiveDraft {
                return (foreground: GoatHexColor(hex: 0xBCC2CF), background: GoatHexColor(hex: 0x23262D))
            }
            switch state {
            case .merged:
                return (foreground: prMerged, background: GoatHexColor(hex: 0x27213A))
            case .closed:
                return (foreground: prClosed, background: GoatHexColor(hex: 0x3A1E22))
            case .draft:
                return (foreground: GoatHexColor(hex: 0xBCC2CF), background: GoatHexColor(hex: 0x23262D))
            case .open:
                return (foreground: prOpen, background: GoatHexColor(hex: 0x132A22))
            }
        } else {
            if effectiveDraft {
                return (foreground: prDraft, background: GoatHexColor(hex: 0xEBEEF2))
            }
            switch state {
            case .merged:
                return (foreground: prMerged, background: GoatHexColor(hex: 0xF1ECFA))
            case .closed:
                return (foreground: prClosed, background: GoatHexColor(hex: 0xFBECEF))
            case .draft:
                return (foreground: prDraft, background: GoatHexColor(hex: 0xEBEEF2))
            case .open:
                return (foreground: prOpen, background: GoatHexColor(hex: 0xE6F5EE))
            }
        }
    }

    /// Opaque WCAG 2.2 AA (`>= 4.5:1`) background fill for a Pull Request label pill.
    /// Applies a subtle 12% opaque blend of `dotHex` over `groupedCard` when contrast stays `>= 4.5:1`,
    /// otherwise falls back cleanly to `groupedCard`.
    public func prLabelBadgeBackground(dotHex: GoatHexColor?) -> GoatHexColor {
        guard let dotHex else { return groupedCard }
        let alpha = isDark ? 0.10 : 0.12
        let inv = 1.0 - alpha
        let r = UInt8(min(255, max(0, Int((Double(dotHex.red) * alpha + Double(groupedCard.red) * inv).rounded()))))
        let g = UInt8(min(255, max(0, Int((Double(dotHex.green) * alpha + Double(groupedCard.green) * inv).rounded()))))
        let b = UInt8(min(255, max(0, Int((Double(dotHex.blue) * alpha + Double(groupedCard.blue) * inv).rounded()))))
        let blended = GoatHexColor(red: r, green: g, blue: b)
        return foreground.contrastRatio(against: blended) >= 4.5 ? blended : groupedCard
    }
}

/// Geometry, spacing, radii, and touch-target design tokens for GOAT 2 Native iOS.
public enum GoatTokens {
    public enum Radius {
        /// Standard card corner radius (`16pt`).
        public static let card: CGFloat = 16
        /// Expanded card corner radius (`22pt`, within `20-26pt`).
        public static let expandedCard: CGFloat = 22
        /// Pairing & onboarding card corner radius (`24pt`, within `20-26pt`).
        public static let pairingCard: CGFloat = 24
        /// Floating glass dock corner radius (`29pt`, within `28-30pt`).
        public static let floatingDock: CGFloat = 29
        /// Single-line compact composer pill radius (`27pt`).
        public static let composerCompact: CGFloat = 27
        /// Multiline composer pill radius (`31pt`).
        public static let composerMultiline: CGFloat = 31
        /// Compact status/filter pill radius.
        public static let pill: CGFloat = 999
    }

    public enum Layout {
        /// Minimum interactive hit target (`44x44pt` per Apple HIG & WCAG).
        public static let minTouchTarget: CGFloat = 44
        /// Shared `WorkspaceTabHeader` row height (`52pt`).
        public static let workspaceHeaderHeight: CGFloat = 52
        /// Horizontal screen edge inset (`16pt`).
        public static let screenHorizontalPadding: CGFloat = 16
        /// Trailing circular action button visual diameter (`38pt`, hosted inside a `44pt` hit target).
        public static let headerActionButtonSize: CGFloat = 38
        /// Header icon optical size (`18pt`).
        public static let headerIconSize: CGFloat = 18
        /// Inbox tab `needsYou` attention dot diameter (`8pt`).
        public static let attentionDotSize: CGFloat = 8
        /// Adaptive iPad `NavigationSplitView` width threshold (`>= 720pt`).
        public static let iPadSplitBreakpoint: CGFloat = 720
        /// Card internal padding (`14pt`).
        public static let cardPadding: CGFloat = 14
        /// Standard section spacing (`12pt`).
        public static let sectionSpacing: CGFloat = 12
        /// Hairline border width (`1pt`).
        public static let borderWidth: CGFloat = 1
        /// Retina hairline for dividers inside sheets and cards (`0.5pt`, `--hairline-width`).
        public static let hairlineWidth: CGFloat = 0.5
    }

    public enum Typography {
        public static let headerTitle = Font.system(.headline, design: .default, weight: .semibold)
        public static let sectionTitle = Font.system(.subheadline, design: .default, weight: .semibold)
        public static var rowTitle: Font {
            Font.system(.callout, design: .default, weight: GoatTypography.resolvedWeight(for: .rowTitle, locale: GoatL10n.activeLocale))
        }
        public static let body = Font.system(.subheadline, design: .default, weight: .regular)
        public static let caption = Font.system(.footnote, design: .default, weight: .regular)
        public static let badge = Font.system(.caption, design: .default, weight: .semibold)
        public static var pill: Font {
            Font.system(.footnote, design: .default, weight: GoatTypography.resolvedWeight(for: .pill, locale: GoatL10n.activeLocale))
        }
        public static let mono = Font.system(.footnote, design: .monospaced, weight: .regular)

        /// Dynamic Type-safe role resolver clamped strictly to `>= 12pt` (`INV-07`) with Korean `>= 600` emphasis.
        public static func font(
            for role: GoatTypographyRole,
            dynamicTypeSize: DynamicTypeSize,
            locale: Locale = GoatL10n.activeLocale,
            isEmphasized: Bool = false
        ) -> Font {
            GoatTypography.font(
                for: role,
                dynamicTypeSize: dynamicTypeSize,
                locale: locale,
                isEmphasized: isEmphasized
            )
        }
    }
}

private struct GoatPaletteEnvironmentKey: EnvironmentKey {
    static let defaultValue: GoatColorPalette = .light
}

public extension EnvironmentValues {
    var goatPalette: GoatColorPalette {
        get { self[GoatPaletteEnvironmentKey.self] }
        set { self[GoatPaletteEnvironmentKey.self] = newValue }
    }
}

public extension View {
    /// Applies `monospacedDigit()` for tabular counts, badges, and timers.
    func goatTabularDigits() -> some View {
        self.monospacedDigit()
    }

    /// Ensures every interactive control meets the `44x44pt` minimum touch target floor inside its hit shape.
    func goatMinTouchTarget() -> some View {
        self
            .frame(
                minWidth: GoatTokens.Layout.minTouchTarget,
                minHeight: GoatTokens.Layout.minTouchTarget
            )
            .contentShape(Rectangle())
    }

    /// Flat opaque GOAT card chrome with 16pt radius and 1pt border (zero gradients, zero accent stripes).
    func goatCardStyle(_ palette: GoatColorPalette, radius: CGFloat = GoatTokens.Radius.card) -> some View {
        self
            .background(palette.card.color)
            .clipShape(RoundedRectangle(cornerRadius: radius, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: radius, style: .continuous)
                    .strokeBorder(palette.border.color, lineWidth: GoatTokens.Layout.borderWidth)
            )
    }
}
