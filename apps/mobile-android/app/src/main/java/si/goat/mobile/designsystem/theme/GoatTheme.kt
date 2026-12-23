package si.goat.mobile.designsystem.theme

import android.os.Build
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import java.util.Locale

val LocalGoatColors = staticCompositionLocalOf { GoatTokens.LightColors }
val LocalGoatType = staticCompositionLocalOf { GoatType.DefaultScale }

object GoatTheme {
    val colors: GoatColorTokens
        @Composable
        get() = LocalGoatColors.current

    val type: GoatTypeScale
        @Composable
        get() = LocalGoatType.current

    val textAppearance: GoatTextAppearance
        @Composable
        get() = LocalGoatTextAppearance.current
}

@Composable
internal fun rememberActiveThemeLocale(): Locale {
    val config = LocalConfiguration.current
    return remember(config) {
        if (!config.locales.isEmpty) config.locales[0] ?: Locale.getDefault()
        else Locale.getDefault()
    }
}

@Composable
fun GoatNativeTheme(
    darkTheme: Boolean = isSystemInDarkTheme(),
    dynamicColor: Boolean = false,
    content: @Composable () -> Unit,
) {
    val context = LocalContext.current
    val tokens = when {
        dynamicColor && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S -> {
            val scheme = if (darkTheme) {
                dynamicDarkColorScheme(context)
            } else {
                dynamicLightColorScheme(context)
            }
            GoatTokens.applyDynamicColor(scheme, darkTheme)
        }

        darkTheme -> GoatTokens.DarkColors
        else -> GoatTokens.LightColors
    }

    ProvideGoatTheme(tokens, content)
}

/** The one place [tokens], the type scale and the reader's text and color settings enter the tree, for every palette. */
@Composable
internal fun ProvideGoatTheme(tokens: GoatColorTokens, content: @Composable () -> Unit) {
    val app = LocalContext.current.applicationContext ?: LocalContext.current
    val appearance by remember(app) { GoatTextAppearanceStore.attach(app) }.collectAsState()
    val accessibility by remember(app) { GoatAccessibilityColorsStore.attach(app) }.collectAsState()
    val shown = remember(tokens, accessibility) { accessibility.applyTo(tokens) }
    val activeLocale = rememberActiveThemeLocale()
    val typography = remember(activeLocale, appearance) { GoatTokens.typographyForLocale(activeLocale, appearance) }
    val typeScale = remember(activeLocale, appearance) { GoatType.scaleForLocale(activeLocale, appearance) }
    CompositionLocalProvider(
        LocalGoatColors provides shown,
        // Material leaves this black, so an icon without its own tint would vanish in Dark.
        LocalContentColor provides shown.foreground,
        LocalGoatType provides typeScale,
        LocalGoatTextAppearance provides appearance,
    ) {
        MaterialTheme(
            colorScheme = shown.toMaterialColorScheme(),
            typography = typography,
            content = content,
        )
    }
}
