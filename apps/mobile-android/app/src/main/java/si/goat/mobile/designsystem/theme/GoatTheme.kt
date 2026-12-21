package si.goat.mobile.designsystem.theme

import android.os.Build
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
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
    val activeLocale = rememberActiveThemeLocale()
    val typography = remember(activeLocale) { GoatTokens.typographyForLocale(activeLocale) }
    val typeScale = remember(activeLocale) { GoatType.scaleForLocale(activeLocale) }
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

    CompositionLocalProvider(
        LocalGoatColors provides tokens,
        LocalGoatType provides typeScale,
    ) {
        MaterialTheme(
            colorScheme = tokens.toMaterialColorScheme(),
            typography = typography,
            content = content,
        )
    }
}
