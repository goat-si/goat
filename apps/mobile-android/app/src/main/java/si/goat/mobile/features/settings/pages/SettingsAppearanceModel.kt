package si.goat.mobile.features.settings.pages

import si.goat.mobile.designsystem.theme.GoatDiffColors
import si.goat.mobile.designsystem.theme.GoatTextAppearance
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError
import si.goat.mobile.features.settings.SettingsAppearancePrefs
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsThemePalette

/**
 * Appearance theme options, separate light/dark theme selection, and preview mutation handler.
 * RN truth:
 * - apps/mobile/src/features/settings/SettingsAppearanceRouteScreen.tsx:16-29
 * - apps/mobile/src/features/settings/appearance/sections/ThemeAppearanceSection.tsx:333-396
 * - apps/mobile/src/lib/mobileTheme.ts:37-101
 * - apps/mobile/src/features/terminal/terminalPreferences.ts:1-12
 */
data class SettingsAppearanceThemeOption(
    val id: String,
    val label: String,
)

object SettingsAppearanceModel {
    const val MATERIAL_YOU_ID = "material-you"
    const val MATERIAL_YOU_LABEL = "Material You"
    const val SECTION_THEME = "Theme"
    const val SECTION_COMPUTER_THEME = "Computer theme"
    const val SECTION_AGENT_THEME = "Agent theme"
    const val SECTION_TEXT = "Text"
    const val SECTION_TERMINAL = "Terminal"
    const val SECTION_CODE_DIFFS = "Code & Diffs"
    const val SECTION_ACCESSIBILITY = "Accessibility"
    const val HIGH_CONTRAST_DETAIL = "Increase border and muted-text contrast across light and dark surfaces."

    /** In the order of [GoatDiffColors]. */
    val DIFF_COLOR_LABELS = listOf("Red / Green", "Blue / Orange")
    const val AGENT_RESET_LABEL = "Reset to default"
    const val AGENT_RESET_SUBTITLE = "Removes the theme and layout an agent set on this machine."
    val TEXT_SIZE_RANGE = GoatTextAppearance.TEXT_SIZE_RANGE
    val TERMINAL_SIZE_RANGE = 6..14
    val CODE_SIZE_RANGE = GoatTextAppearance.CODE_SIZE_RANGE

    /** RN MOBILE_THEME_OPTIONS filtered by systemColorsAvailable (mobileTheme.ts:37-44, ThemeAppearanceSection.tsx:353-355). */
    fun availableThemeOptions(dynamicColorAvailable: Boolean): List<SettingsAppearanceThemeOption> = buildList {
        add(SettingsAppearanceThemeOption(SettingsThemePalette.GOAT.id, SettingsThemePalette.GOAT.label))
        if (dynamicColorAvailable) {
            add(SettingsAppearanceThemeOption(MATERIAL_YOU_ID, MATERIAL_YOU_LABEL))
        }
        SettingsThemePalette.entries
            .filter { it != SettingsThemePalette.GOAT }
            .forEach { palette -> add(SettingsAppearanceThemeOption(palette.id, palette.label)) }
    }

    fun selectedThemeIndex(options: List<SettingsAppearanceThemeOption>, themeId: String): Int {
        val index = options.indexOfFirst { it.id == themeId }
        return if (index >= 0) index else 0
    }

    /** Select a theme for one appearance (light or dark), matching mobileTheme.ts:78-93. */
    fun selectForAppearance(
        prefs: SettingsAppearancePrefs,
        dark: Boolean,
        themeId: String,
    ): SettingsAppearancePrefs {
        val nextLight = if (dark) prefs.lightThemeId else themeId
        val nextDark = if (dark) themeId else prefs.darkThemeId
        val palette = SettingsThemePalette.entries.firstOrNull { it.id == themeId } ?: prefs.palette
        return prefs.copy(
            lightThemeId = nextLight,
            darkThemeId = nextDark,
            palette = palette,
            useMaterialYou = nextLight == MATERIAL_YOU_ID || nextDark == MATERIAL_YOU_ID,
        )
    }

    /** Select one theme for both appearances, matching mobileTheme.ts:95-101. */
    fun selectForBoth(
        prefs: SettingsAppearancePrefs,
        themeId: String,
    ): SettingsAppearancePrefs {
        val palette = SettingsThemePalette.entries.firstOrNull { it.id == themeId } ?: prefs.palette
        return prefs.copy(
            lightThemeId = themeId,
            darkThemeId = themeId,
            palette = palette,
            useMaterialYou = themeId == MATERIAL_YOU_ID,
        )
    }
}

internal fun applyAppearancePreviewMutation(
    snapshot: SettingsSuiteSnapshot,
    mutation: SettingsMutation,
): M4CResult<SettingsSuiteSnapshot>? {
    return when (mutation) {
        is SettingsMutation.Toggle -> if (mutation.id != SettingsControlIds.APPEARANCE_HIGH_CONTRAST) null else {
            M4CResult.Success(snapshot.copy(appearance = snapshot.appearance.copy(highContrast = mutation.value)))
        }
        is SettingsMutation.Choose -> when (mutation.id) {
            SettingsControlIds.APPEARANCE_DIFF_COLORS -> GoatDiffColors.entries.getOrNull(mutation.index)
                ?.let { M4CResult.Success(snapshot.copy(appearance = snapshot.appearance.copy(diffColors = it))) }
                ?: M4CResult.Failure(M4CServiceError.ValidationFailed("Choice ${mutation.id} is outside the available options."))
            SettingsControlIds.APPEARANCE_LIGHT_THEME,
            SettingsControlIds.APPEARANCE_DARK_THEME,
            SettingsControlIds.APPEARANCE_BOTH_THEMES,
            -> {
                val options = SettingsAppearanceModel.availableThemeOptions(snapshot.dynamicColorAvailable)
                val picked = options.getOrNull(mutation.index)
                    ?: return M4CResult.Failure(
                        M4CServiceError.ValidationFailed("Choice ${mutation.id} is outside the available options."),
                    )
                val next = if (mutation.id == SettingsControlIds.APPEARANCE_BOTH_THEMES) {
                    SettingsAppearanceModel.selectForBoth(snapshot.appearance, picked.id)
                } else {
                    val dark = mutation.id == SettingsControlIds.APPEARANCE_DARK_THEME
                    SettingsAppearanceModel.selectForAppearance(snapshot.appearance, dark, picked.id)
                }
                M4CResult.Success(snapshot.copy(appearance = next))
            }
            else -> null
        }
        is SettingsMutation.Step -> when (mutation.id) {
            SettingsControlIds.APPEARANCE_TERMINAL_SIZE -> {
                if (mutation.value !in SettingsAppearanceModel.TERMINAL_SIZE_RANGE) {
                    M4CResult.Failure(
                        M4CServiceError.ValidationFailed("Choice ${mutation.id} is outside the available options."),
                    )
                } else {
                    M4CResult.Success(
                        snapshot.copy(appearance = snapshot.appearance.copy(terminalFontPt = mutation.value.toDouble())),
                    )
                }
            }
            SettingsControlIds.APPEARANCE_TERMINAL_SIZE_HALF -> {
                val halfRange = (SettingsAppearanceModel.TERMINAL_SIZE_RANGE.first * 2)..(SettingsAppearanceModel.TERMINAL_SIZE_RANGE.last * 2)
                if (mutation.value !in halfRange) {
                    M4CResult.Failure(
                        M4CServiceError.ValidationFailed("Choice ${mutation.id} is outside the available options."),
                    )
                } else {
                    M4CResult.Success(
                        snapshot.copy(appearance = snapshot.appearance.copy(terminalFontPt = mutation.value / 2.0)),
                    )
                }
            }
            else -> null
        }
        else -> null
    }
}
