package si.goat.mobile.designsystem.theme

import android.os.Build
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.platform.LocalContext

val LocalGoatColors = staticCompositionLocalOf { GoatTokens.LightColors }

object GoatTheme {
    val colors: GoatColorTokens
        @Composable
        get() = LocalGoatColors.current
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

    CompositionLocalProvider(LocalGoatColors provides tokens) {
        MaterialTheme(
            colorScheme = tokens.toMaterialColorScheme(),
            typography = GoatTokens.TypographySet,
            content = content,
        )
    }
}
