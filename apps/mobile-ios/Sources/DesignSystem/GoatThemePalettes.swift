import Foundation
import SwiftUI

/// The four theme-specific color tokens varied by each curated GOAT 2 Recessed Precision palette
/// (`DESIGN.md` §2.1.1, 1:1 synced with `packages/goat2-client/src/shared/themePalettes.ts`
/// and `apps/mobile/src/lib/mobileThemePaletteColors.ts`).
///
/// All six curated palettes share the neutral chrome, floor, ink, border, and semantic signal
/// tokens (`FE-COLOR-RESTRAINT-01`) and vary strictly these four tokens.
public struct GoatThemeSurfaceQuad: Sendable, Equatable, Hashable {
    public let canvas: GoatHexColor
    public let surface: GoatHexColor
    public let surfaceRaised: GoatHexColor
    public let accent: GoatHexColor

    public init(
        canvas: GoatHexColor,
        surface: GoatHexColor,
        surfaceRaised: GoatHexColor,
        accent: GoatHexColor
    ) {
        self.canvas = canvas
        self.surface = surface
        self.surfaceRaised = surfaceRaised
        self.accent = accent
    }
}

/// Compact swatch preview metadata for Appearance pickers and theme cards.
public struct GoatThemePreviewSwatch: Sendable, Equatable, Hashable {
    public let canvas: GoatHexColor
    public let surface: GoatHexColor
    public let accent: GoatHexColor
    public let primaryInk: GoatHexColor

    public init(
        canvas: GoatHexColor,
        surface: GoatHexColor,
        accent: GoatHexColor,
        primaryInk: GoatHexColor
    ) {
        self.canvas = canvas
        self.surface = surface
        self.accent = accent
        self.primaryInk = primaryInk
    }
}

/// Canonical 6-palette Recessed Precision theme registry for GOAT 2 Native iOS.
///
/// Raw values match `MOBILE_THEME_IDS` (`packages/goat2-client/src/shared/themePalettes.ts`):
/// `goat-code` (Stock Obsidian/Porcelain default), `goat-chat`, `grove`, `ocean`, `ember`, `iris`.
public enum GoatThemePaletteID: String, CaseIterable, Identifiable, Sendable, Equatable, Hashable, Codable {
    case stock = "goat-code"
    case goatChat = "goat-chat"
    case grove = "grove"
    case ocean = "ocean"
    case ember = "ember"
    case iris = "iris"

    public var id: String { rawValue }

    /// User-facing theme label matching desktop/web/RN Settings -> Appearance.
    public var displayName: String {
        switch self {
        case .stock:
            return "GOAT"
        case .goatChat:
            return "GOAT Chat"
        case .grove:
            return "Grove"
        case .ocean:
            return "Ocean"
        case .ember:
            return "Ember"
        case .iris:
            return "Iris"
        }
    }

    /// Concise tactile subtitle describing the neutral + accent pairing.
    public var subtitle: String {
        switch self {
        case .stock:
            return "Obsidian & Porcelain"
        case .goatChat:
            return "Rose & Plum"
        case .grove:
            return "Sage & Pine"
        case .ocean:
            return "Slate & Cobalt"
        case .ember:
            return "Sand & Terracotta"
        case .iris:
            return "Lavender & Violet"
        }
    }

    /// Normalizes persisted or cross-platform theme IDs (`goat-code`, `stock`, `default`, `goat`,
    /// `goat-chat`, `grove`, `ocean`, `ember`, `iris`), falling back cleanly to `.stock`.
    public static func normalize(_ rawID: String?) -> GoatThemePaletteID {
        guard let trimmed = rawID?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
              !trimmed.isEmpty
        else {
            return .stock
        }
        switch trimmed {
        case "goat-code", "stock", "default", "goat":
            return .stock
        case "goat-chat":
            return .goatChat
        case "grove":
            return .grove
        case "ocean":
            return .ocean
        case "ember":
            return .ember
        case "iris":
            return .iris
        default:
            return .stock
        }
    }

    /// Verified Recessed Precision Light quad (`DESIGN.md` §2.1.1).
    public var lightQuad: GoatThemeSurfaceQuad {
        switch self {
        case .stock:
            return GoatThemeSurfaceQuad(
                canvas: GoatHexColor(hex: 0xFBFCFD),
                surface: GoatHexColor(hex: 0xEFF1F5),
                surfaceRaised: GoatHexColor(hex: 0xFDFDFE),
                accent: GoatHexColor(hex: 0x115EA6)
            )
        case .goatChat:
            return GoatThemeSurfaceQuad(
                canvas: GoatHexColor(hex: 0xFDFBFC),
                surface: GoatHexColor(hex: 0xF3EEF2),
                surfaceRaised: GoatHexColor(hex: 0xFEFCFD),
                accent: GoatHexColor(hex: 0x9E315C)
            )
        case .grove:
            return GoatThemeSurfaceQuad(
                canvas: GoatHexColor(hex: 0xF9FCFA),
                surface: GoatHexColor(hex: 0xECF2EE),
                surfaceRaised: GoatHexColor(hex: 0xFCFEFD),
                accent: GoatHexColor(hex: 0x126847)
            )
        case .ocean:
            return GoatThemeSurfaceQuad(
                canvas: GoatHexColor(hex: 0xF9FBFE),
                surface: GoatHexColor(hex: 0xECF1F6),
                surfaceRaised: GoatHexColor(hex: 0xFCFDFD),
                accent: GoatHexColor(hex: 0x105E9C)
            )
        case .ember:
            return GoatThemeSurfaceQuad(
                canvas: GoatHexColor(hex: 0xFDFBF9),
                surface: GoatHexColor(hex: 0xF4EFEB),
                surfaceRaised: GoatHexColor(hex: 0xFEFDFC),
                accent: GoatHexColor(hex: 0x99421C)
            )
        case .iris:
            return GoatThemeSurfaceQuad(
                canvas: GoatHexColor(hex: 0xFBFAFE),
                surface: GoatHexColor(hex: 0xF0EEF7),
                surfaceRaised: GoatHexColor(hex: 0xFDFCFF),
                accent: GoatHexColor(hex: 0x6242A6)
            )
        }
    }

    /// Verified Recessed Precision Dark quad (`DESIGN.md` §2.1.1).
    public var darkQuad: GoatThemeSurfaceQuad {
        switch self {
        case .stock:
            return GoatThemeSurfaceQuad(
                canvas: GoatHexColor(hex: 0x16171A),
                surface: GoatHexColor(hex: 0x24262C),
                surfaceRaised: GoatHexColor(hex: 0x2B2E35),
                accent: GoatHexColor(hex: 0x83C1FF)
            )
        case .goatChat:
            return GoatThemeSurfaceQuad(
                canvas: GoatHexColor(hex: 0x19161A),
                surface: GoatHexColor(hex: 0x28242C),
                surfaceRaised: GoatHexColor(hex: 0x302B34),
                accent: GoatHexColor(hex: 0xF3A1C5)
            )
        case .grove:
            return GoatThemeSurfaceQuad(
                canvas: GoatHexColor(hex: 0x141916),
                surface: GoatHexColor(hex: 0x222924),
                surfaceRaised: GoatHexColor(hex: 0x29322C),
                accent: GoatHexColor(hex: 0x80D6A1)
            )
        case .ocean:
            return GoatThemeSurfaceQuad(
                canvas: GoatHexColor(hex: 0x14181D),
                surface: GoatHexColor(hex: 0x222831),
                surfaceRaised: GoatHexColor(hex: 0x29303B),
                accent: GoatHexColor(hex: 0x84C5FF)
            )
        case .ember:
            return GoatThemeSurfaceQuad(
                canvas: GoatHexColor(hex: 0x1B1614),
                surface: GoatHexColor(hex: 0x2B2521),
                surfaceRaised: GoatHexColor(hex: 0x342D28),
                accent: GoatHexColor(hex: 0xF8B08A)
            )
        case .iris:
            return GoatThemeSurfaceQuad(
                canvas: GoatHexColor(hex: 0x18161E),
                surface: GoatHexColor(hex: 0x272431),
                surfaceRaised: GoatHexColor(hex: 0x302C3A),
                accent: GoatHexColor(hex: 0xC1AFFF)
            )
        }
    }

    public func quad(for colorScheme: ColorScheme) -> GoatThemeSurfaceQuad {
        colorScheme == .dark ? darkQuad : lightQuad
    }

    /// Full WCAG 2.2 AA verified Light `GoatColorPalette` for this curated theme.
    public var lightPalette: GoatColorPalette {
        Self.buildLightPalette(from: lightQuad)
    }

    /// Full WCAG 2.2 AA verified Dark `GoatColorPalette` for this curated theme.
    public var darkPalette: GoatColorPalette {
        Self.buildDarkPalette(from: darkQuad)
    }

    public func palette(for colorScheme: ColorScheme) -> GoatColorPalette {
        colorScheme == .dark ? darkPalette : lightPalette
    }

    public func previewSwatch(for colorScheme: ColorScheme) -> GoatThemePreviewSwatch {
        let q = quad(for: colorScheme)
        let ink = colorScheme == .dark ? GoatHexColor(hex: 0xF1F2F5) : GoatHexColor(hex: 0x15171B)
        return GoatThemePreviewSwatch(
            canvas: q.canvas,
            surface: q.surface,
            accent: q.accent,
            primaryInk: ink
        )
    }

    private static func buildLightPalette(from quad: GoatThemeSurfaceQuad) -> GoatColorPalette {
        // Recessed Precision Light canon (DESIGN.md §2.1, §2.2, §10.2):
        // Porcelain #F1F2F4 L0 floor; raised cards step up to quad.surfaceRaised; grouped wells use quad.surface;
        // zero legacy #181818 terminal canvas (uses canonical #101114 code well).
        GoatColorPalette(
            screen: GoatHexColor(hex: 0xF1F2F4),
            card: quad.surfaceRaised,
            groupedCard: quad.surface,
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
            focus: quad.accent,
            attention: GoatHexColor(hex: 0x9A4708),
            statusOnline: GoatHexColor(hex: 0x0F6D43),
            warning: GoatHexColor(hex: 0x9A4708),
            danger: GoatHexColor(hex: 0xB51D2B),
            prOpen: GoatHexColor(hex: 0x0F6D43),
            prMerged: GoatHexColor(hex: 0x6242A6),
            prClosed: GoatHexColor(hex: 0xB51D2B),
            prDraft: GoatHexColor(hex: 0x555E6B),
            diffAddForeground: GoatHexColor(hex: 0x0F6D43),
            diffAddSurface: GoatHexColor(hex: 0xECFDF5),
            diffRemoveForeground: GoatHexColor(hex: 0xB51D2B),
            diffRemoveSurface: GoatHexColor(hex: 0xFEF2F2),
            diffHunkForeground: GoatHexColor(hex: 0x115EA6),
            diffHunkSurface: GoatHexColor(hex: 0xEFF6FF),
            terminalCanvas: GoatHexColor(hex: 0xF5F6F8),
            terminalForeground: GoatHexColor(hex: 0x15171B),
            terminalMuted: GoatHexColor(hex: 0x555E6B)
        )
    }

    private static func buildDarkPalette(from quad: GoatThemeSurfaceQuad) -> GoatColorPalette {
        // Recessed Precision Dark canon (DESIGN.md §2.1, §2.2, §10.2):
        // Obsidian #0B0B0D L0 floor; raised cards step up to quad.surface; grouped wells use quad.surfaceRaised;
        // neutral #2C3038 rowSelected & #23262D recessedTray (shared across all 6 palettes per DESIGN.md §2.1.1 & GoatTokens.swift);
        // zero pure #000000 or legacy #181818 canvas (terminal uses canonical #101114 code well).
        GoatColorPalette(
            screen: GoatHexColor(hex: 0x0B0B0D),
            card: quad.surface,
            groupedCard: quad.surfaceRaised,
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
            focus: quad.accent,
            attention: GoatHexColor(hex: 0xFCD34D),
            statusOnline: GoatHexColor(hex: 0x6EE7B7),
            warning: GoatHexColor(hex: 0xFCD34D),
            danger: GoatHexColor(hex: 0xFF7B86),
            prOpen: GoatHexColor(hex: 0x6EE7B7),
            prMerged: GoatHexColor(hex: 0xC1AFFF),
            prClosed: GoatHexColor(hex: 0xFF7B86),
            prDraft: GoatHexColor(hex: 0xBCC2CF),
            diffAddForeground: GoatHexColor(hex: 0x6EE7B7),
            diffAddSurface: GoatHexColor(hex: 0x132A22),
            diffRemoveForeground: GoatHexColor(hex: 0xFF7B86),
            diffRemoveSurface: GoatHexColor(hex: 0x30181A),
            diffHunkForeground: GoatHexColor(hex: 0x83C1FF),
            diffHunkSurface: GoatHexColor(hex: 0x192433),
            terminalCanvas: GoatHexColor(hex: 0x101114),
            terminalForeground: GoatHexColor(hex: 0xF1F2F5),
            terminalMuted: GoatHexColor(hex: 0x9BA3B3)
        )
    }
}

public extension GoatColorPalette {
    /// Ordered list of all 6 curated Recessed Precision themes.
    static let curatedPalettes: [GoatThemePaletteID] = GoatThemePaletteID.allCases

    /// Resolves any of the 6 curated Recessed Precision palettes for the given color scheme.
    static func resolved(
        theme: GoatThemePaletteID,
        for colorScheme: ColorScheme
    ) -> GoatColorPalette {
        theme.palette(for: colorScheme)
    }
}

private struct GoatThemePaletteIDEnvironmentKey: EnvironmentKey {
    static let defaultValue: GoatThemePaletteID = .stock
}

public extension EnvironmentValues {
    /// Active curated GOAT 2 theme identifier (defaults to `.stock` Obsidian & Porcelain).
    var goatThemePaletteID: GoatThemePaletteID {
        get { self[GoatThemePaletteIDEnvironmentKey.self] }
        set { self[GoatThemePaletteIDEnvironmentKey.self] = newValue }
    }
}

public extension View {
    /// Injects both `goatThemePaletteID` and the resolved `goatPalette` for a curated theme and scheme.
    func goatThemePalette(
        _ theme: GoatThemePaletteID,
        colorScheme: ColorScheme
    ) -> some View {
        self
            .environment(\.goatThemePaletteID, theme)
            .environment(\.goatPalette, theme.palette(for: colorScheme))
    }
}

// MARK: - Dynamic Type-Safe Typography Helpers (INV-07 >= 12pt Floor & Korean >= 600 Emphasis)

/// Semantic typography roles aligned with `GoatTokens.Typography` and `DESIGN.md` §8.1.
/// Every role anchors to a relative `Font.TextStyle` for native Dynamic Type scaling and
/// enforces the `12pt` hard reading floor (`INV-07` / `FE-TYPO-FLOOR-01`).
public enum GoatTypographyRole: String, CaseIterable, Sendable, Equatable, Hashable {
    case headerTitle
    case sectionTitle
    case rowTitle
    case body
    case caption
    case badge
    case pill
    case mono
    case workLog

    /// Unscaled base point size at `.large` (default) Dynamic Type.
    public var basePointSize: CGFloat {
        switch self {
        case .headerTitle:
            return 18
        case .sectionTitle:
            return 15
        case .rowTitle:
            return 16
        case .body:
            return 15
        case .caption:
            return 13
        case .badge:
            return 12
        case .pill:
            return 13
        case .mono:
            return 13
        case .workLog:
            return 12
        }
    }

    /// Relative `Font.TextStyle` curve paired with `@ScaledMetric(relativeTo:)`.
    public var relativeTextStyle: Font.TextStyle {
        switch self {
        case .headerTitle:
            return .headline
        case .sectionTitle:
            return .subheadline
        case .rowTitle:
            return .body
        case .body:
            return .body
        case .caption:
            return .footnote
        case .badge:
            return .caption
        case .pill:
            return .footnote
        case .mono:
            return .footnote
        case .workLog:
            return .caption
        }
    }

    /// Default weight within the canonical `{regular (400), medium (500), semibold (600)}` triad.
    public var baseWeight: Font.Weight {
        switch self {
        case .headerTitle, .sectionTitle, .badge:
            return .semibold
        case .rowTitle, .pill:
            return .medium
        case .body, .caption, .mono, .workLog:
            return .regular
        }
    }

    public var fontDesign: Font.Design {
        switch self {
        case .mono:
            return .monospaced
        default:
            return .default
        }
    }
}

/// Dynamic Type-safe typography utilities enforcing the `INV-07` `>= 12pt` reading floor,
/// `{400, 500, 600}` weight restraint, Korean `>= 600` emphasis promotion, and `0` Korean body tracking.
public enum GoatTypography {
    /// Absolute reading typography floor (`DESIGN.md` §8.1, `INV-07`, `FE-TYPO-FLOOR-01`).
    public static let minimumPointSize: CGFloat = 12

    /// Clamps any candidate or `@ScaledMetric` point size so rendered text never drops below `12pt`.
    public static func clampedPointSize(
        _ candidate: CGFloat,
        minimum: CGFloat = minimumPointSize,
        maximum: CGFloat? = nil
    ) -> CGFloat {
        let floor = minimum.isFinite ? max(minimumPointSize, minimum) : minimumPointSize
        guard candidate.isFinite else {
            return floor
        }
        let raised = max(floor, candidate)
        if let maximum, maximum.isFinite {
            let ceiling = max(floor, maximum)
            return min(ceiling, raised)
        }
        return raised
    }

    /// Deterministic Dynamic Type scale multiplier matching Apple HIG text-size progression.
    public static func scaleFactor(for dynamicTypeSize: DynamicTypeSize) -> CGFloat {
        switch dynamicTypeSize {
        case .xSmall:
            return 0.82
        case .small:
            return 0.88
        case .medium:
            return 0.94
        case .large:
            return 1.00
        case .xLarge:
            return 1.12
        case .xxLarge:
            return 1.24
        case .xxxLarge:
            return 1.35
        case .accessibility1:
            return 1.65
        case .accessibility2:
            return 1.95
        case .accessibility3:
            return 2.35
        case .accessibility4:
            return 2.75
        case .accessibility5:
            return 3.12
        @unknown default:
            return 1.00
        }
    }

    /// Computes a Dynamic Type-scaled point size clamped strictly to `>= 12pt` (and optional ceiling).
    public static func scaledPointSize(
        baseSize: CGFloat,
        dynamicTypeSize: DynamicTypeSize,
        maximumPointSize: CGFloat? = nil
    ) -> CGFloat {
        let effectiveBase = clampedPointSize(baseSize)
        let scaled = (effectiveBase * scaleFactor(for: dynamicTypeSize)).rounded(.toNearestOrAwayFromZero)
        return clampedPointSize(scaled, minimum: minimumPointSize, maximum: maximumPointSize)
    }

    /// Computes the Dynamic Type-scaled point size for a semantic role, never dropping below `12pt`.
    public static func scaledPointSize(
        for role: GoatTypographyRole,
        dynamicTypeSize: DynamicTypeSize,
        maximumPointSize: CGFloat? = nil
    ) -> CGFloat {
        scaledPointSize(
            baseSize: role.basePointSize,
            dynamicTypeSize: dynamicTypeSize,
            maximumPointSize: maximumPointSize
        )
    }

    /// Returns true when the locale represents Korean copy (`ko`, `ko_KR`, `ko-Kore-KR`, etc.).
    public static func isKoreanLocale(_ locale: Locale) -> Bool {
        if let code = locale.language.languageCode?.identifier.lowercased(), code == "ko" {
            return true
        }
        let identifier = locale.identifier.lowercased()
        return identifier == "ko" || identifier.hasPrefix("ko_") || identifier.hasPrefix("ko-")
    }

    /// Resolves font weight strictly within `{regular (400), medium (500), semibold (600)}`.
    /// Promotes `.medium` emphasis to `.semibold` (`>= 600`) in Korean locales (`DESIGN.md` §8.1).
    public static func resolvedWeight(
        for role: GoatTypographyRole,
        locale: Locale = .current,
        isEmphasized: Bool = false
    ) -> Font.Weight {
        if isEmphasized {
            return .semibold
        }
        if isKoreanLocale(locale) && role.baseWeight == .medium {
            return .semibold
        }
        return role.baseWeight
    }

    /// Optical tracking (`letter-spacing: 0` on Korean prose per `DESIGN.md` §8.1).
    public static func tracking(
        for role: GoatTypographyRole,
        locale: Locale = .current
    ) -> CGFloat {
        if isKoreanLocale(locale) {
            return 0
        }
        return 0
    }

    /// Builds a Dynamic Type-safe SwiftUI `Font` for a role at an explicit `DynamicTypeSize`.
    public static func font(
        for role: GoatTypographyRole,
        dynamicTypeSize: DynamicTypeSize,
        locale: Locale = .current,
        isEmphasized: Bool = false,
        maximumPointSize: CGFloat? = nil
    ) -> Font {
        let size = scaledPointSize(
            for: role,
            dynamicTypeSize: dynamicTypeSize,
            maximumPointSize: maximumPointSize
        )
        let weight = resolvedWeight(for: role, locale: locale, isEmphasized: isEmphasized)
        return Font.system(size: size, weight: weight, design: role.fontDesign)
    }
}

/// SwiftUI modifier applying `@ScaledMetric(relativeTo:)` Dynamic Type scaling while clamping
/// the resolved point size to `>= 12pt` (`INV-07`), honoring Korean `>= 600` emphasis, and
/// optionally applying tabular numerals (`monospacedDigit()`).
public struct GoatScaledTypographyModifier: ViewModifier {
    @ScaledMetric private var scaledSize: CGFloat
    @Environment(\.locale) private var locale

    public let role: GoatTypographyRole
    public let isEmphasized: Bool
    public let tabularDigits: Bool
    public let maximumPointSize: CGFloat?

    public init(
        role: GoatTypographyRole,
        isEmphasized: Bool = false,
        tabularDigits: Bool = false,
        maximumPointSize: CGFloat? = nil
    ) {
        self.role = role
        self.isEmphasized = isEmphasized
        self.tabularDigits = tabularDigits
        self.maximumPointSize = maximumPointSize
        self._scaledSize = ScaledMetric(
            wrappedValue: role.basePointSize,
            relativeTo: role.relativeTextStyle
        )
    }

    public func body(content: Content) -> some View {
        let effectiveLocale = GoatTypography.isKoreanLocale(locale) ? locale : GoatL10n.activeLocale
        let clamped = GoatTypography.clampedPointSize(
            scaledSize,
            minimum: GoatTypography.minimumPointSize,
            maximum: maximumPointSize
        )
        let weight = GoatTypography.resolvedWeight(
            for: role,
            locale: effectiveLocale,
            isEmphasized: isEmphasized
        )
        let tracking = GoatTypography.tracking(for: role, locale: effectiveLocale)
        let font = Font.system(size: clamped, weight: weight, design: role.fontDesign)
        if tabularDigits {
            content
                .font(font)
                .tracking(tracking)
                .monospacedDigit()
        } else {
            content
                .font(font)
                .tracking(tracking)
        }
    }
}

public extension View {
    /// Applies Dynamic Type-safe GOAT typography backed by `@ScaledMetric(relativeTo:)` and
    /// clamped strictly to the `12pt` reading floor (`INV-07`).
    func goatFont(
        _ role: GoatTypographyRole,
        emphasized: Bool = false,
        tabularDigits: Bool = false,
        maximumPointSize: CGFloat? = nil
    ) -> some View {
        modifier(
            GoatScaledTypographyModifier(
                role: role,
                isEmphasized: emphasized,
                tabularDigits: tabularDigits,
                maximumPointSize: maximumPointSize
            )
        )
    }
}
