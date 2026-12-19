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

/// Complete neutral-chrome + semantic-only palette for GOAT 2 Native iOS.
///
/// Rules:
/// - Neutral chrome: primary CTAs, selected pills, tabs, and switches stay theme-relative ink (`#0D0D0D` / `#ECECEC`).
/// - Semantic hue only: focus/links, status (`attention`, `statusOnline`, `warning`, `danger`), and PR badges.
/// - Flat opaque surfaces: zero gradients on cards, zero one-sided accent stripes, zero pure `#000000` canvas.
public struct GoatColorPalette: Sendable, Equatable {
    // Surfaces (flat opaque; dark screen is #181818, never #000000)
    public let screen: GoatHexColor
    public let card: GoatHexColor
    public let groupedCard: GoatHexColor
    public let border: GoatHexColor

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

    public static let light = GoatColorPalette(
        screen: GoatHexColor(hex: 0xFFFFFF),
        card: GoatHexColor(hex: 0xF7F7F7),
        groupedCard: GoatHexColor(hex: 0xF3F3F3),
        border: GoatHexColor(hex: 0xE5E5E5),
        foreground: GoatHexColor(hex: 0x0D0D0D),
        foregroundMuted: GoatHexColor(hex: 0x5D5D5D),
        primary: GoatHexColor(hex: 0x0D0D0D),
        primaryForeground: GoatHexColor(hex: 0xFFFFFF),
        icon: GoatHexColor(hex: 0x0D0D0D),
        iconMuted: GoatHexColor(hex: 0x5D5D5D),
        focus: GoatHexColor(hex: 0x0169CC),
        attention: GoatHexColor(hex: 0xB45309),
        statusOnline: GoatHexColor(hex: 0x059669),
        warning: GoatHexColor(hex: 0xB45309),
        danger: GoatHexColor(hex: 0xC10007),
        prOpen: GoatHexColor(hex: 0x059669),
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
        screen: GoatHexColor(hex: 0x181818),
        card: GoatHexColor(hex: 0x212121),
        groupedCard: GoatHexColor(hex: 0x2C2C2C),
        border: GoatHexColor(hex: 0x2F2F2F),
        foreground: GoatHexColor(hex: 0xECECEC),
        foregroundMuted: GoatHexColor(hex: 0xA3A3A3),
        primary: GoatHexColor(hex: 0xECECEC),
        primaryForeground: GoatHexColor(hex: 0x181818),
        icon: GoatHexColor(hex: 0xECECEC),
        iconMuted: GoatHexColor(hex: 0xA3A3A3),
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
    }

    public enum Typography {
        public static let headerTitle = Font.system(size: 18, weight: .semibold, design: .default)
        public static let sectionTitle = Font.system(size: 15, weight: .semibold, design: .default)
        public static let rowTitle = Font.system(size: 16, weight: .medium, design: .default)
        public static let body = Font.system(size: 15, weight: .regular, design: .default)
        public static let caption = Font.system(size: 13, weight: .regular, design: .default)
        public static let badge = Font.system(size: 12, weight: .semibold, design: .default)
        public static let pill = Font.system(size: 13, weight: .medium, design: .default)
        public static let mono = Font.system(size: 13, weight: .regular, design: .monospaced)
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
