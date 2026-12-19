import Foundation

/// RN's terminal colors (`terminalTheme.ts:39-131`): the Pierre 16-color palette with the default theme's
/// terminal background, foreground and accent cursor (`mobileThemePaletteColors.ts:73-75,137-139,164-175`).
/// Plain values, so the macOS tests cover them; the Ghostty surface reads `ghosttyConfig`.
struct TerminalThemeSpec: Equatable {
    let isDark: Bool
    let background: String
    let foreground: String
    let mutedForeground: String
    let cursor: String
    let palette: [String]

    static func make(dark: Bool) -> TerminalThemeSpec {
        let ansi = dark ? darkPalette : lightPalette
        return TerminalThemeSpec(
            isDark: dark,
            background: dark ? "#101114" : "#f5f6f8",
            foreground: dark ? "#f1f2f5" : "#15171b",
            mutedForeground: "#8E8E95",
            cursor: dark ? "#83c1ff" : "#115ea6",
            palette: ansi
        )
    }

    /// RN `buildGhosttyThemeConfig` (`terminalTheme.ts:118-131`).
    var ghosttyConfig: String {
        var lines = [
            "background = \(background)",
            "foreground = \(foreground)",
            "cursor-color = \(cursor)",
            "cursor-text = \(background)",
        ]
        for (index, color) in palette.enumerated() {
            lines.append("palette = \(index)=\(color)")
        }
        return lines.joined(separator: "\n") + "\n"
    }

    var appearanceScheme: String { isDark ? "dark" : "light" }

    var backgroundColor: GoatHexColor { Self.hexColor(background) }
    var foregroundColor: GoatHexColor { Self.hexColor(foreground) }
    var mutedForegroundColor: GoatHexColor { Self.hexColor(mutedForeground) }

    private static func hexColor(_ value: String) -> GoatHexColor {
        GoatHexColor(hex: UInt32(value.dropFirst(), radix: 16) ?? 0)
    }

    private static let lightPalette = [
        "#1F1F21", "#ff2e3f", "#0dbe4e", "#ffca00", "#009fff", "#c635e4", "#08c0ef", "#c6c6c8",
        "#1F1F21", "#ff2e3f", "#0dbe4e", "#ffca00", "#009fff", "#c635e4", "#08c0ef", "#c6c6c8",
    ]
    private static let darkPalette = [
        "#141415", "#ff2e3f", "#0dbe4e", "#ffca00", "#009fff", "#c635e4", "#08c0ef", "#c6c6c8",
        "#141415", "#ff2e3f", "#0dbe4e", "#ffca00", "#009fff", "#c635e4", "#08c0ef", "#c6c6c8",
    ]
}
