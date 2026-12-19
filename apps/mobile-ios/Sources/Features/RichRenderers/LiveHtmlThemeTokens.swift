import Foundation
import Security
import SwiftUI

#if canImport(WebKit)
import WebKit
#endif
#if canImport(UIKit)
import UIKit
#elseif canImport(AppKit)
import AppKit
#endif

// MARK: - Exact RN htmlRenderTheme CSS Token Mapping

/// Maps `GoatColorPalette` + `ColorScheme` to exact RN `htmlRenderTheme` & mobile theme CSS variables.
public enum LiveHtmlThemeTokens {
    private static let defaultSansFont =
        #"-apple-system, BlinkMacSystemFont, "Pretendard Variable", "Pretendard", "Apple SD Gothic Neo", system-ui, sans-serif"#
    private static let defaultMonoFont =
        #""SF Mono", "SFMono-Regular", Menlo, Consolas, monospace"#

    public static func cssVariables(
        for palette: GoatColorPalette,
        colorScheme: ColorScheme,
        fontScale: CGFloat = 1.0
    ) -> [(String, String)] {
        let clampedScale = min(1.35, max(0.85, fontScale.isFinite ? fontScale : 1.0))
        let chartPalette = colorScheme == .dark ? GoatChartSeriesPalette.dark : GoatChartSeriesPalette.light
        let scaleStr = String(format: "%.2f", clampedScale)

        return [
            // Exact RN mobile CSS variables
            ("--color-screen", palette.screen.hexString),
            ("--color-card", palette.card.hexString),
            ("--color-foreground", palette.foreground.hexString),
            ("--color-foreground-muted", palette.foregroundMuted.hexString),
            ("--color-border", palette.border.hexString),
            ("--color-focus", palette.focus.hexString),

            // Canonical GOAT htmlRenderTheme variables
            ("--background", palette.screen.hexString),
            ("--foreground", palette.foreground.hexString),
            ("--surface-canvas", palette.screen.hexString),
            ("--surface-code-well", palette.recessedTray.hexString),
            ("--surface-card", palette.card.hexString),
            ("--surface-card-raised", palette.groupedCard.hexString),
            ("--surface-overlay", palette.sheet.hexString),
            ("--card", palette.card.hexString),
            ("--card-foreground", palette.foreground.hexString),
            ("--muted", palette.recessedTray.hexString),
            ("--muted-foreground", palette.foregroundMuted.hexString),
            ("--border", palette.border.hexString),
            ("--input", palette.border.hexString),
            ("--ring", palette.focus.hexString),
            ("--primary", palette.primary.hexString),
            ("--primary-foreground", palette.primaryForeground.hexString),
            ("--accent", palette.focus.hexString),
            ("--accent-foreground", palette.primaryForeground.hexString),
            ("--destructive", palette.danger.hexString),
            ("--destructive-foreground", palette.primaryForeground.hexString),
            ("--warning", palette.warning.hexString),
            ("--success", palette.statusOnline.hexString),
            ("--code-background", palette.recessedTray.hexString),
            ("--code-foreground", palette.foreground.hexString),
            ("--chart-1", chartPalette[0].hexString),
            ("--chart-2", chartPalette[1].hexString),
            ("--chart-3", chartPalette[2].hexString),
            ("--chart-4", chartPalette[3].hexString),
            ("--chart-5", chartPalette[4].hexString),
            ("--chart-6", chartPalette[5].hexString),
            ("--radius", "10px"),
            ("--font-sans", defaultSansFont),
            ("--font-mono", defaultMonoFont),
            ("--goat-font-scale", scaleStr),
        ]
    }

    public static func rootCSSRule(for palette: GoatColorPalette, colorScheme: ColorScheme, fontScale: CGFloat = 1.0) -> String {
        let modeName = colorScheme == .dark ? "dark" : "light"
        let declarations = cssVariables(for: palette, colorScheme: colorScheme, fontScale: fontScale)
            .map { name, value in
                "\(name):\(LiveHtmlSecurityPolicy.sanitizeCSSValue(value));"
            }
            .joined()
        return ":root{color-scheme:\(modeName);\(declarations)}"
    }
}

