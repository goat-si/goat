package ai.trygoat.bridge.ui

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.LocalContentColor
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.ui.res.colorResource
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp
import ai.trygoat.bridge.R

private val BridgeTypography = Typography(
    headlineMedium = TextStyle(fontSize = 28.sp, lineHeight = 34.sp, fontWeight = FontWeight.SemiBold),
    titleMedium = TextStyle(fontSize = 17.sp, lineHeight = 24.sp, fontWeight = FontWeight.SemiBold),
    bodyLarge = TextStyle(fontSize = 16.sp, lineHeight = 24.sp),
    bodyMedium = TextStyle(fontSize = 14.sp, lineHeight = 20.sp),
    labelLarge = TextStyle(fontSize = 16.sp, lineHeight = 22.sp, fontWeight = FontWeight.SemiBold),
)

/** The neutral Stock palette of DESIGN.md. Buttons are ink, and only failures and warnings have a hue. */
@Composable
fun BridgeTheme(content: @Composable () -> Unit) {
    val base = if (isSystemInDarkTheme()) darkColorScheme() else lightColorScheme()
    val colors = base.copy(
        primary = colorResource(R.color.bridge_ink),
        onPrimary = colorResource(R.color.bridge_on_ink),
        background = colorResource(R.color.bridge_screen),
        onBackground = colorResource(R.color.bridge_ink),
        surface = colorResource(R.color.bridge_card),
        onSurface = colorResource(R.color.bridge_ink),
        surfaceVariant = colorResource(R.color.bridge_grouped),
        onSurfaceVariant = colorResource(R.color.bridge_ink_muted),
        surfaceContainerHighest = colorResource(R.color.bridge_grouped),
        outline = colorResource(R.color.bridge_ink_tertiary),
        outlineVariant = colorResource(R.color.bridge_border),
        tertiary = colorResource(R.color.bridge_focus),
        error = colorResource(R.color.bridge_danger),
        errorContainer = colorResource(R.color.bridge_danger_surface),
        onErrorContainer = colorResource(R.color.bridge_danger),
    )
    MaterialTheme(colorScheme = colors, typography = BridgeTypography) {
        // Text outside a Surface would otherwise stay black in the dark theme.
        CompositionLocalProvider(LocalContentColor provides colors.onBackground, content = content)
    }
}

