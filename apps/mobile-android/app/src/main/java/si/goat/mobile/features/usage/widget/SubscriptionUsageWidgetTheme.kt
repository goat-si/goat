package si.goat.mobile.features.usage.widget

import android.content.Context
import android.os.Build
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import java.util.Locale
import kotlin.math.roundToInt
import si.goat.mobile.core.auth.AppPreferences
import si.goat.mobile.core.auth.AppThemeMode
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatThemePaletteId
import si.goat.mobile.designsystem.theme.GoatThemePalettes
import si.goat.mobile.designsystem.theme.GoatTokens

private val WIDGET_HEX_COLOR_REGEX = Regex("^#(?:[0-9A-Fa-f]{6}|[0-9A-Fa-f]{8})$")

/**
 * Resolved color palette stored inside a [SubscriptionUsageWidgetSnapshot], mirroring RN
 * `widgets/widgetTheme.ts`.
 */
data class SubscriptionUsageWidgetPalette(
    val background: String,
    val foreground: String,
    val secondary: String,
    val accent: String,
    val track: String,
    val danger: String,
)

/**
 * Active app theme mode (`system`, `light`, or `dark`) and pre-resolved Light/Dark widget palettes
 * so the home-screen widget renders the user's active palette or Material You colors even when
 * the app process is not running.
 */
data class SubscriptionUsageWidgetTheme(
    val mode: String,
    val light: SubscriptionUsageWidgetPalette,
    val dark: SubscriptionUsageWidgetPalette,
) {
    fun resolvePalette(systemDarkTheme: Boolean): SubscriptionUsageWidgetPalette = when (mode.lowercase(Locale.US)) {
        "light" -> light
        "dark" -> dark
        else -> if (systemDarkTheme) dark else light
    }
}

/**
 * Resolves the Light and Dark [SubscriptionUsageWidgetPalette]s from [preferences] and the current
 * Android [context] (for Material You on Android 12+ / SDK 31+).
 */
fun buildWidgetTheme(
    preferences: AppPreferences,
    context: Context,
    sdkInt: Int = Build.VERSION.SDK_INT,
): SubscriptionUsageWidgetTheme {
    val mode = when (preferences.themeMode) {
        AppThemeMode.SYSTEM -> "system"
        AppThemeMode.LIGHT -> "light"
        AppThemeMode.DARK -> "dark"
    }
    return SubscriptionUsageWidgetTheme(
        mode = mode,
        light = paletteForAppearance(preferences, context, darkTheme = false, sdkInt = sdkInt),
        dark = paletteForAppearance(preferences, context, darkTheme = true, sdkInt = sdkInt),
    )
}

private fun paletteForAppearance(
    preferences: AppPreferences,
    context: Context,
    darkTheme: Boolean,
    sdkInt: Int,
): SubscriptionUsageWidgetPalette {
    val materialYou = preferences.isMaterialYouActive(darkTheme, sdkInt)
    val palette = GoatThemePalettes.resolve(preferences.activeThemeId(darkTheme))
    val tokens: GoatColorTokens = when {
        materialYou && sdkInt >= Build.VERSION_CODES.S -> {
            val dynamicScheme = runCatching {
                if (darkTheme) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context)
            }.getOrNull()
            if (dynamicScheme != null) {
                GoatTokens.applyDynamicColor(dynamicScheme, darkTheme)
            } else {
                if (darkTheme) GoatTokens.DarkColors else GoatTokens.LightColors
            }
        }
        palette.id == GoatThemePaletteId.STOCK -> if (darkTheme) GoatTokens.DarkColors else GoatTokens.LightColors
        else -> palette.tokens(darkTheme)
    }

    val accentColor = if (!materialYou && palette.id != GoatThemePaletteId.STOCK) {
        tokens.focus
    } else {
        tokens.primary
    }

    return SubscriptionUsageWidgetPalette(
        background = toWidgetHexColor(tokens.card),
        foreground = toWidgetHexColor(tokens.foreground),
        secondary = toWidgetHexColor(tokens.foregroundMuted),
        accent = toWidgetHexColor(accentColor),
        // Match RN widgetTheme.ts: 16% foreground flattened over card keeps unfilled track visible.
        track = flattenWidgetColor(tokens.foreground, 0.16f, tokens.card),
        danger = toWidgetHexColor(tokens.danger),
    )
}

fun parseWidgetHexColor(hex: String?): Int? {
    val trimmed = hex?.trim() ?: return null
    if (!WIDGET_HEX_COLOR_REGEX.matches(trimmed)) return null
    val digits = trimmed.substring(1)
    val parsed = digits.toLongOrNull(16) ?: return null
    return if (digits.length == 6) {
        (0xFF000000L or parsed).toInt()
    } else {
        parsed.toInt()
    }
}

internal fun toWidgetHexColor(color: Color): String {
    val rgb = color.toArgb() and 0x00FFFFFF
    return String.format(Locale.US, "#%06X", rgb)
}

internal fun flattenWidgetColor(foreground: Color, alpha: Float, background: Color): String {
    val clamped = alpha.coerceIn(0f, 1f)
    val inv = 1f - clamped
    val r = ((foreground.red * clamped + background.red * inv) * 255f).roundToInt().coerceIn(0, 255)
    val g = ((foreground.green * clamped + background.green * inv) * 255f).roundToInt().coerceIn(0, 255)
    val b = ((foreground.blue * clamped + background.blue * inv) * 255f).roundToInt().coerceIn(0, 255)
    return String.format(Locale.US, "#%02X%02X%02X", r, g, b)
}

internal fun encodeWidgetThemeJson(
    sb: StringBuilder,
    theme: SubscriptionUsageWidgetTheme,
    appendQuoted: StringBuilder.(String) -> StringBuilder,
) {
    fun appendPalette(p: SubscriptionUsageWidgetPalette) {
        sb.append("{\"background\":")
        sb.appendQuoted(p.background).append(",\"foreground\":")
        sb.appendQuoted(p.foreground).append(",\"secondary\":")
        sb.appendQuoted(p.secondary).append(",\"accent\":")
        sb.appendQuoted(p.accent).append(",\"track\":")
        sb.appendQuoted(p.track).append(",\"danger\":")
        sb.appendQuoted(p.danger).append('}')
    }
    sb.append("{\"mode\":")
    sb.appendQuoted(theme.mode).append(",\"light\":")
    appendPalette(theme.light)
    sb.append(",\"dark\":")
    appendPalette(theme.dark)
    sb.append('}')
}

@Suppress("UNCHECKED_CAST")
internal fun decodeWidgetThemeJson(raw: Any?): SubscriptionUsageWidgetTheme? {
    val map = raw as? Map<String, Any?> ?: return null
    val mode = (map["mode"] as? String)?.trim()?.lowercase(Locale.US)?.takeIf {
        it == "system" || it == "light" || it == "dark"
    } ?: return null
    val light = decodeWidgetPaletteJson(map["light"]) ?: return null
    val dark = decodeWidgetPaletteJson(map["dark"]) ?: return null
    return SubscriptionUsageWidgetTheme(mode = mode, light = light, dark = dark)
}

@Suppress("UNCHECKED_CAST")
private fun decodeWidgetPaletteJson(raw: Any?): SubscriptionUsageWidgetPalette? {
    val map = raw as? Map<String, Any?> ?: return null
    fun hex(key: String): String? = (map[key] as? String)?.trim()?.takeIf { WIDGET_HEX_COLOR_REGEX.matches(it) }
    return SubscriptionUsageWidgetPalette(
        background = hex("background") ?: return null,
        foreground = hex("foreground") ?: return null,
        secondary = hex("secondary") ?: return null,
        accent = hex("accent") ?: return null,
        track = hex("track") ?: return null,
        danger = hex("danger") ?: return null,
    )
}
