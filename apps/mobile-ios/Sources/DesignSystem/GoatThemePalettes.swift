import Foundation
import SwiftUI
#if canImport(GoatClientCore)
import GoatClientCore
#endif

/// Platform-independent mirror of Rust `FfiMobileThemePaletteTokens` (`LANE-RS-8`,
/// `crates/goat2-client-ffi/src/mobile_ui_contracts_ffi.rs`).
public struct RustMobileThemePaletteTokensDTO: Sendable, Equatable, Hashable {
    public let id: String
    public let label: String
    public let isDark: Bool
    public let screen: String
    public let canvas: String
    public let surface: String
    public let surfaceRaised: String
    public let card: String
    public let groupedCard: String
    public let recessedTray: String
    public let rowSelected: String
    public let border: String
    public let foreground: String
    public let foregroundMuted: String
    public let foregroundTertiary: String
    public let primary: String
    public let primaryForeground: String
    public let accent: String
    public let focus: String
    public let statusOnline: String
    public let error: String
    public let warning: String
    public let prOpen: String
    public let prMerged: String
    public let prClosed: String
    public let prDraft: String
    public let terminalBackground: String
    public let terminalForeground: String
    public let terminalMuted: String
}

/// Canonical bridge to Rust `mobile_ui_contracts_ffi` (`LANE-RS-8`: `normalize_mobile_theme_id`,
/// `resolve_mobile_theme_palette`, `all_mobile_theme_palettes`).
public enum GoatThemePaletteBridge {
    private static let cacheLock = NSLock()
    private static let paletteCache = PaletteCacheBox()

    private final class PaletteCacheBox: @unchecked Sendable {
        var quads: [String: GoatThemeSurfaceQuad] = [:]
        var palettes: [String: GoatColorPalette] = [:]
    }

    public static func parseHex(_ raw: String, fallback: UInt32) -> GoatHexColor {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        let digits = trimmed.hasPrefix("#") ? trimmed.dropFirst() : trimmed[...]
        guard digits.count == 6, let value = UInt32(digits, radix: 16) else {
            return GoatHexColor(hex: fallback)
        }
        return GoatHexColor(hex: value)
    }

    public static func normalizeThemeID(_ rawID: String?) -> GoatThemePaletteID {
        guard let trimmed = rawID?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else {
            return .stock
        }
        #if canImport(GoatClientCore)
        switch GoatClientCore.normalizeMobileThemeId(rawId: trimmed) {
        case .goatCode: return .stock
        case .goatChat: return .goatChat
        case .grove: return .grove
        case .ocean: return .ocean
        case .ember: return .ember
        case .iris: return .iris
        }
        #else
        switch trimmed.lowercased() {
        case "goat-code", "goat-code-light", "goat-code-dark", "stock", "default", "goat":
            return .stock
        case "goat-chat", "goat-chat-light", "goat-chat-dark":
            return .goatChat
        case "grove", "grove-light", "grove-dark":
            return .grove
        case "ocean", "ocean-light", "ocean-dark":
            return .ocean
        case "ember", "ember-light", "ember-dark":
            return .ember
        case "iris", "iris-light", "iris-dark":
            return .iris
        default:
            return .stock
        }
        #endif
    }

    public static func resolveTokens(themeID: String, isDark: Bool) -> RustMobileThemePaletteTokensDTO {
        #if canImport(GoatClientCore)
        return mapFFITokens(GoatClientCore.resolveMobileThemePalette(themeId: themeID, isDark: isDark))
        #else
        return fallbackTokens(for: normalizeThemeID(themeID), isDark: isDark)
        #endif
    }

    public static func allPalettes() -> [RustMobileThemePaletteTokensDTO] {
        #if canImport(GoatClientCore)
        return GoatClientCore.allMobileThemePalettes().map(mapFFITokens)
        #else
        return GoatThemePaletteID.allCases.flatMap { theme in
            [fallbackTokens(for: theme, isDark: false), fallbackTokens(for: theme, isDark: true)]
        }
        #endif
    }

    public static func quad(for theme: GoatThemePaletteID, isDark: Bool) -> GoatThemeSurfaceQuad {
        let key = "\(theme.rawValue)|\(isDark ? 1 : 0)"
        return cacheLock.withLock {
            if let cached = paletteCache.quads[key] { return cached }
            let tokens = resolveTokens(themeID: theme.rawValue, isDark: isDark)
            let resolved = GoatThemeSurfaceQuad(
                canvas: parseHex(tokens.canvas, fallback: isDark ? 0x16171A : 0xFBFCFD),
                surface: parseHex(tokens.surface, fallback: isDark ? 0x24262C : 0xEFF1F5),
                surfaceRaised: parseHex(tokens.surfaceRaised, fallback: isDark ? 0x2B2E35 : 0xFDFDFE),
                accent: parseHex(tokens.accent, fallback: isDark ? 0x83C1FF : 0x115EA6)
            )
            paletteCache.quads[key] = resolved
            return resolved
        }
    }

    public static func palette(for theme: GoatThemePaletteID, isDark: Bool) -> GoatColorPalette {
        let key = "\(theme.rawValue)|\(isDark ? 1 : 0)"
        return cacheLock.withLock {
            if let cached = paletteCache.palettes[key] { return cached }
            let resolved = colorPalette(from: resolveTokens(themeID: theme.rawValue, isDark: isDark))
            paletteCache.palettes[key] = resolved
            return resolved
        }
    }

    public static func colorPalette(from tokens: RustMobileThemePaletteTokensDTO) -> GoatColorPalette {
        let dark = tokens.isDark
        let screen = parseHex(tokens.screen, fallback: dark ? 0x0B0B0D : 0xF1F2F4)
        let foreground = parseHex(tokens.foreground, fallback: dark ? 0xF1F2F5 : 0x15171B)
        let statusOnline = parseHex(tokens.statusOnline, fallback: dark ? 0x6EE7B7 : 0x0F6D43)
        let warning = parseHex(tokens.warning, fallback: dark ? 0xFCD34D : 0x9A4708)
        let error = parseHex(tokens.error, fallback: dark ? 0xFF7B86 : 0xB51D2B)
        return GoatColorPalette(
            screen: screen,
            card: parseHex(tokens.card, fallback: dark ? 0x24262C : 0xFDFDFE),
            groupedCard: parseHex(tokens.groupedCard, fallback: dark ? 0x2B2E35 : 0xEFF1F5),
            border: parseHex(tokens.border, fallback: dark ? 0x2D3038 : 0xDCDFE5),
            sheet: screen,
            recessedTray: parseHex(tokens.recessedTray, fallback: dark ? 0x23262D : 0xE0E4EB),
            rowSelected: parseHex(tokens.rowSelected, fallback: dark ? 0x2C3038 : 0xE0E4EB),
            foreground: foreground,
            foregroundMuted: parseHex(tokens.foregroundMuted, fallback: dark ? 0xBCC2CF : 0x363E49),
            primary: parseHex(tokens.primary, fallback: dark ? 0xF1F2F5 : 0x15171B),
            primaryForeground: parseHex(tokens.primaryForeground, fallback: dark ? 0x15171B : 0xFFFFFF),
            icon: foreground,
            iconMuted: parseHex(tokens.foregroundTertiary, fallback: dark ? 0x9BA3B3 : 0x555E6B),
            focus: parseHex(tokens.focus, fallback: dark ? 0x83C1FF : 0x115EA6),
            attention: warning,
            statusOnline: statusOnline,
            warning: warning,
            danger: error,
            prOpen: parseHex(tokens.prOpen, fallback: dark ? 0x6EE7B7 : 0x0F6D43),
            prMerged: parseHex(tokens.prMerged, fallback: dark ? 0xC1AFFF : 0x6242A6),
            prClosed: parseHex(tokens.prClosed, fallback: dark ? 0xFF7B86 : 0xB51D2B),
            prDraft: parseHex(tokens.prDraft, fallback: dark ? 0xBCC2CF : 0x555E6B),
            diffAddForeground: statusOnline,
            diffAddSurface: GoatHexColor(hex: dark ? 0x132A22 : 0xECFDF5),
            diffRemoveForeground: error,
            diffRemoveSurface: GoatHexColor(hex: dark ? 0x30181A : 0xFEF2F2),
            diffHunkForeground: GoatHexColor(hex: dark ? 0x83C1FF : 0x115EA6),
            diffHunkSurface: GoatHexColor(hex: dark ? 0x192433 : 0xEFF6FF),
            terminalCanvas: parseHex(tokens.terminalBackground, fallback: dark ? 0x101114 : 0xF5F6F8),
            terminalForeground: parseHex(tokens.terminalForeground, fallback: dark ? 0xF1F2F5 : 0x15171B),
            terminalMuted: parseHex(tokens.terminalMuted, fallback: dark ? 0x9BA3B3 : 0x555E6B)
        )
    }

    #if canImport(GoatClientCore)
    private static func mapFFITokens(_ t: FfiMobileThemePaletteTokens) -> RustMobileThemePaletteTokensDTO {
        RustMobileThemePaletteTokensDTO(
            id: t.id,
            label: t.label,
            isDark: t.isDark,
            screen: t.screen,
            canvas: t.canvas,
            surface: t.surface,
            surfaceRaised: t.surfaceRaised,
            card: t.card,
            groupedCard: t.groupedCard,
            recessedTray: t.recessedTray,
            rowSelected: t.rowSelected,
            border: t.border,
            foreground: t.foreground,
            foregroundMuted: t.foregroundMuted,
            foregroundTertiary: t.foregroundTertiary,
            primary: t.primary,
            primaryForeground: t.primaryForeground,
            accent: t.accent,
            focus: t.focus,
            statusOnline: t.statusOnline,
            error: t.error,
            warning: t.warning,
            prOpen: t.prOpen,
            prMerged: t.prMerged,
            prClosed: t.prClosed,
            prDraft: t.prDraft,
            terminalBackground: t.terminalBackground,
            terminalForeground: t.terminalForeground,
            terminalMuted: t.terminalMuted
        )
    }
    #else
    private static let hostFallbackQuads: [GoatThemePaletteID: (light: (String, String, String, String), dark: (String, String, String, String))] = [
        .stock: (("#FBFCFD", "#EFF1F5", "#FDFDFE", "#115EA6"), ("#16171A", "#24262C", "#2B2E35", "#83C1FF")),
        .goatChat: (("#FDFBFC", "#F3EEF2", "#FEFCFD", "#9E315C"), ("#19161A", "#28242C", "#302B34", "#F3A1C5")),
        .grove: (("#F9FCFA", "#ECF2EE", "#FCFEFD", "#126847"), ("#141916", "#222924", "#29322C", "#80D6A1")),
        .ocean: (("#F9FBFE", "#ECF1F6", "#FCFDFD", "#105E9C"), ("#14181D", "#222831", "#29303B", "#84C5FF")),
        .ember: (("#FDFBF9", "#F4EFEB", "#FEFDFC", "#99421C"), ("#1B1614", "#2B2521", "#342D28", "#F8B08A")),
        .iris: (("#FBFAFE", "#F0EEF7", "#FDFCFF", "#6242A6"), ("#18161E", "#272431", "#302C3A", "#C1AFFF")),
    ]

    private static func fallbackTokens(for theme: GoatThemePaletteID, isDark: Bool) -> RustMobileThemePaletteTokensDTO {
        let entry = hostFallbackQuads[theme] ?? hostFallbackQuads[.stock]!
        let q = isDark ? entry.dark : entry.light
        return RustMobileThemePaletteTokensDTO(
            id: theme.rawValue,
            label: theme.displayName,
            isDark: isDark,
            screen: isDark ? "#0B0B0D" : "#F1F2F4",
            canvas: q.0,
            surface: q.1,
            surfaceRaised: q.2,
            card: isDark ? q.1 : q.2,
            groupedCard: isDark ? q.2 : q.1,
            recessedTray: isDark ? "#23262D" : "#E0E4EB",
            rowSelected: isDark ? "#2C3038" : "#E0E4EB",
            border: isDark ? "#2D3038" : "#DCDFE5",
            foreground: isDark ? "#F1F2F5" : "#15171B",
            foregroundMuted: isDark ? "#BCC2CF" : "#363E49",
            foregroundTertiary: isDark ? "#9BA3B3" : "#555E6B",
            primary: isDark ? "#F1F2F5" : "#15171B",
            primaryForeground: isDark ? "#15171B" : "#FFFFFF",
            accent: q.3,
            focus: q.3,
            statusOnline: isDark ? "#6EE7B7" : "#0F6D43",
            error: isDark ? "#FF7B86" : "#B51D2B",
            warning: isDark ? "#FCD34D" : "#9A4708",
            prOpen: isDark ? "#6EE7B7" : "#0F6D43",
            prMerged: isDark ? "#C1AFFF" : "#6242A6",
            prClosed: isDark ? "#FF7B86" : "#B51D2B",
            prDraft: isDark ? "#BCC2CF" : "#555E6B",
            terminalBackground: isDark ? "#101114" : "#F5F6F8",
            terminalForeground: isDark ? "#F1F2F5" : "#15171B",
            terminalMuted: isDark ? "#9BA3B3" : "#555E6B"
        )
    }
    #endif
}

/// The four theme-specific color tokens varied by each curated GOAT 2 Recessed Precision palette
/// (`DESIGN.md` §2.1.1, sourced canonically from Rust `resolve_mobile_theme_palette`).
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
/// Raw values match `MOBILE_THEME_IDS` (`crates/goat2-client-core/src/mobile_ui_contracts/theme_registry.rs`):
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
        case .stock: return "GOAT"
        case .goatChat: return "GOAT Chat"
        case .grove: return "Grove"
        case .ocean: return "Ocean"
        case .ember: return "Ember"
        case .iris: return "Iris"
        }
    }

    /// Concise tactile subtitle describing the neutral + accent pairing.
    public var subtitle: String {
        switch self {
        case .stock: return "Obsidian & Porcelain"
        case .goatChat: return "Rose & Plum"
        case .grove: return "Sage & Pine"
        case .ocean: return "Slate & Cobalt"
        case .ember: return "Sand & Terracotta"
        case .iris: return "Lavender & Violet"
        }
    }

    /// Normalizes persisted or cross-platform theme IDs via Rust `normalize_mobile_theme_id`,
    /// falling back cleanly to `.stock`.
    public static func normalize(_ rawID: String?) -> GoatThemePaletteID {
        GoatThemePaletteBridge.normalizeThemeID(rawID)
    }

    /// Verified Recessed Precision Light quad resolved from Rust `resolve_mobile_theme_palette`.
    public var lightQuad: GoatThemeSurfaceQuad {
        GoatThemePaletteBridge.quad(for: self, isDark: false)
    }

    /// Verified Recessed Precision Dark quad resolved from Rust `resolve_mobile_theme_palette`.
    public var darkQuad: GoatThemeSurfaceQuad {
        GoatThemePaletteBridge.quad(for: self, isDark: true)
    }

    public func quad(for colorScheme: ColorScheme) -> GoatThemeSurfaceQuad {
        GoatThemePaletteBridge.quad(for: self, isDark: colorScheme == .dark)
    }

    /// Full WCAG 2.2 AA verified Light `GoatColorPalette` resolved from Rust `resolve_mobile_theme_palette`.
    public var lightPalette: GoatColorPalette {
        GoatThemePaletteBridge.palette(for: self, isDark: false)
    }

    /// Full WCAG 2.2 AA verified Dark `GoatColorPalette` resolved from Rust `resolve_mobile_theme_palette`.
    public var darkPalette: GoatColorPalette {
        GoatThemePaletteBridge.palette(for: self, isDark: true)
    }

    public func palette(for colorScheme: ColorScheme) -> GoatColorPalette {
        GoatThemePaletteBridge.palette(for: self, isDark: colorScheme == .dark)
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
        locale: Locale = GoatL10n.activeLocale,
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

    /// Optical tracking (`letter-spacing: 0` on Korean copy per `DESIGN.md` §8.1).
    public static func tracking(
        for role: GoatTypographyRole,
        locale: Locale = GoatL10n.activeLocale
    ) -> CGFloat {
        isKoreanLocale(locale) ? 0 : 0
    }

    /// Returns `true` when `text` contains any Hangul scalar (Syllables or Jamo).
    public static func containsHangul(_ text: String) -> Bool {
        for scalar in text.unicodeScalars {
            let v = scalar.value
            if (0xAC00...0xD7AF).contains(v)
                || (0x1100...0x11FF).contains(v)
                || (0x3130...0x318F).contains(v)
                || (0xA960...0xA97F).contains(v)
                || (0xD7B0...0xD7FF).contains(v)
            {
                return true
            }
        }
        return false
    }

    /// Optical tracking helper enforcing `letter-spacing: 0` on Korean copy (`DESIGN.md` §8.1).
    public static func tracking(
        _ baseTracking: CGFloat,
        locale: Locale = GoatL10n.activeLocale
    ) -> CGFloat {
        guard baseTracking.isFinite else { return 0 }
        return isKoreanLocale(locale) ? 0 : baseTracking
    }

    /// Content-aware optical tracking helper: forces `0` tracking on Korean locales OR whenever `text`
    /// contains Hangul glyphs (preventing negative tracking from cramping Korean project/thread titles
    /// even when the app locale is English).
    public static func tracking(
        _ baseTracking: CGFloat,
        text: String,
        locale: Locale = GoatL10n.activeLocale
    ) -> CGFloat {
        guard baseTracking.isFinite else { return 0 }
        if isKoreanLocale(locale) || containsHangul(text) {
            return 0
        }
        return baseTracking
    }

    /// Extra line spacing for Hangul-bearing multi-line copy so dense Korean syllable blocks stay legible.
    public static func hangulLineSpacing(
        for text: String,
        locale: Locale = GoatL10n.activeLocale,
        baseSpacing: CGFloat = 2
    ) -> CGFloat {
        guard baseSpacing.isFinite, baseSpacing > 0 else { return 0 }
        return (isKoreanLocale(locale) || containsHangul(text)) ? baseSpacing : 0
    }

    /// Builds a Dynamic Type-safe SwiftUI `Font` for a role at an explicit `DynamicTypeSize`.
    public static func font(
        for role: GoatTypographyRole,
        dynamicTypeSize: DynamicTypeSize,
        locale: Locale = GoatL10n.activeLocale,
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
    public let baseTracking: CGFloat
    public let maximumPointSize: CGFloat?

    public init(
        role: GoatTypographyRole,
        isEmphasized: Bool = false,
        tabularDigits: Bool = false,
        tracking: CGFloat = 0,
        maximumPointSize: CGFloat? = nil
    ) {
        self.role = role
        self.isEmphasized = isEmphasized
        self.tabularDigits = tabularDigits
        self.baseTracking = tracking
        self.maximumPointSize = maximumPointSize
        self._scaledSize = ScaledMetric(
            wrappedValue: role.basePointSize,
            relativeTo: role.relativeTextStyle
        )
    }

    public func body(content: Content) -> some View {
        let effectiveLocale = GoatL10n.effectiveTypographyLocale(environmentLocale: locale)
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
        let resolvedTracking = GoatTypography.tracking(baseTracking, locale: effectiveLocale)
        let font = Font.system(size: clamped, weight: weight, design: role.fontDesign)
        if tabularDigits {
            content
                .font(font)
                .tracking(resolvedTracking)
                .monospacedDigit()
        } else {
            content
                .font(font)
                .tracking(resolvedTracking)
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
        tracking: CGFloat = 0,
        maximumPointSize: CGFloat? = nil
    ) -> some View {
        modifier(
            GoatScaledTypographyModifier(
                role: role,
                isEmphasized: emphasized,
                tabularDigits: tabularDigits,
                tracking: tracking,
                maximumPointSize: maximumPointSize
            )
        )
    }
}
