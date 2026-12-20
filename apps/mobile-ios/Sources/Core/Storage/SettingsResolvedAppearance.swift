import SwiftUI

/// What the app root applies from Settings > Appearance (RN AppearancePreferencesProvider).
public struct SettingsResolvedAppearance: Equatable, Sendable {
    /// nil follows the system (RN themeMode "system").
    public let colorScheme: ColorScheme?
    public let lightTheme: GoatThemePaletteID
    public let darkTheme: GoatThemePaletteID
    /// Settings > Appearance > Text size as a Dynamic Type size; nil follows the system setting.
    public let dynamicTypeSize: DynamicTypeSize?

    public func theme(for scheme: ColorScheme) -> GoatThemePaletteID {
        scheme == .dark ? darkTheme : lightTheme
    }
}

extension SettingsPreferenceDocument {
    public var appearance: SettingsResolvedAppearance {
        let scheme: ColorScheme? = switch resolvedThemeMode {
        case .system: nil
        case .light: .light
        case .dark: .dark
        }
        let textSizeSet = baseFontSize != nil || markdownFontSize != nil
        return SettingsResolvedAppearance(
            colorScheme: scheme,
            lightTheme: resolvedLightThemeID,
            darkTheme: resolvedDarkThemeID,
            dynamicTypeSize: textSizeSet ? Self.dynamicTypeSize(forBase: resolvedBaseFontSize) : nil
        )
    }

    /// RN scales every text style by base / 16 (lib/appearancePreferences.ts, typography.ts body 16). iOS body is
    /// 17 pt at .large; the nearest Dynamic Type step to the same ratio keeps native text styles and line breaking.
    static func dynamicTypeSize(forBase base: Int) -> DynamicTypeSize {
        let ratio = Double(base) / Double(SettingsAppearanceMath.defaultBase)
        let steps: [(DynamicTypeSize, Double)] = [
            (.xSmall, 14), (.small, 15), (.medium, 16), (.large, 17), (.xLarge, 19), (.xxLarge, 21), (.xxxLarge, 23),
        ]
        var best = steps[3]
        for step in steps where abs(step.1 / 17 - ratio) <= abs(best.1 / 17 - ratio) {
            best = step
        }
        return best.0
    }
}

extension View {
    /// Applies Settings > Appearance > Text size when the user chose one.
    public func settingsTextSize(_ size: DynamicTypeSize?) -> some View {
        modifier(SettingsTextSizeModifier(size: size))
    }
}

private struct SettingsTextSizeModifier: ViewModifier {
    let size: DynamicTypeSize?

    func body(content: Content) -> some View {
        if let size {
            content.dynamicTypeSize(size)
        } else {
            content
        }
    }
}
