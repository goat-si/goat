import SwiftUI

/// The colors of the app under the names the kit of the Rust core and author code use. They mean the same as on Android
/// (`LiveVisualTheme.kt`): a `-foreground` of a signal color is text in that color.
public enum LiveHtmlThemeTokens {
    private static let defaultSansFont =
        #"-apple-system, BlinkMacSystemFont, "Pretendard Variable", "Pretendard", "Apple SD Gothic Neo", system-ui, sans-serif"#
    private static let defaultMonoFont =
        #""SF Mono", "SFMono-Regular", Menlo, Consolas, monospace"#

    public static func cssVariables(
        for palette: GoatColorPalette,
        colorScheme: ColorScheme
    ) -> [String: String] {
        let chartPalette = colorScheme == .dark ? GoatChartSeriesPalette.dark : GoatChartSeriesPalette.light

        return [
            // Exact RN mobile CSS variables
            "--color-screen": palette.screen.hexString,
            "--color-card": palette.card.hexString,
            "--color-foreground": palette.foreground.hexString,
            "--color-foreground-muted": palette.foregroundMuted.hexString,
            "--color-border": palette.border.hexString,
            "--color-focus": palette.focus.hexString,

            // Canonical GOAT htmlRenderTheme variables
            "--background": palette.screen.hexString,
            "--foreground": palette.foreground.hexString,
            "--surface-canvas": palette.screen.hexString,
            "--surface-code-well": palette.recessedTray.hexString,
            "--surface-card": palette.card.hexString,
            "--surface-card-raised": palette.groupedCard.hexString,
            "--surface-overlay": palette.sheet.hexString,
            "--card": palette.card.hexString,
            "--card-foreground": palette.foreground.hexString,
            "--muted": palette.recessedTray.hexString,
            "--muted-foreground": palette.foregroundMuted.hexString,
            "--popover": palette.card.hexString,
            "--popover-foreground": palette.foreground.hexString,
            "--secondary": palette.groupedCard.hexString,
            "--secondary-foreground": palette.foreground.hexString,
            "--border": palette.border.hexString,
            "--input": palette.border.hexString,
            "--ring": palette.focus.hexString,
            "--primary": palette.primary.hexString,
            "--primary-foreground": palette.primaryForeground.hexString,
            "--accent": palette.focus.hexString,
            "--accent-foreground": palette.primaryForeground.hexString,
            "--destructive": palette.danger.hexString,
            "--destructive-foreground": palette.danger.hexString,
            "--destructive-surface": palette.diffRemoveSurface.hexString,
            "--warning": palette.warning.hexString,
            "--warning-foreground": palette.warning.hexString,
            "--warning-surface": "color-mix(in srgb,\(palette.warning.hexString) 12%,\(palette.card.hexString))",
            "--success": palette.statusOnline.hexString,
            "--success-foreground": palette.statusOnline.hexString,
            "--info": palette.focus.hexString,
            "--info-foreground": palette.focus.hexString,
            "--code-background": palette.recessedTray.hexString,
            "--code-foreground": palette.foreground.hexString,
            "--chart-1": chartPalette[0].hexString,
            "--chart-2": chartPalette[1].hexString,
            "--chart-3": chartPalette[2].hexString,
            "--chart-4": chartPalette[3].hexString,
            "--chart-5": chartPalette[4].hexString,
            "--chart-6": chartPalette[5].hexString,
            "--radius": "10px",
            "--font-sans": defaultSansFont,
            "--font-mono": defaultMonoFont,
        ]
    }
}
