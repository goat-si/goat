package si.goat.mobile.designsystem.components

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import kotlin.math.max
import kotlin.math.min
import si.goat.mobile.designsystem.theme.GoatTheme

private val SwatchDarkCheckInk = Color(0xFF18181B)
private val SwatchDarkCheckLuminance = SwatchDarkCheckInk.luminance()

/**
 * Picks the higher-contrast checkmark ink ([SwatchDarkCheckInk] vs [Color.White]) for [color]
 * using WCAG 2.2 relative luminance (compositing translucent colors over [backingSurface]) so
 * light/pastel swatches switch to dark ink instead of low-contrast white-on-pastel (iOS
 * `BotFaceAvatarView.swift:600-601` parity).
 */
internal fun profileColorSwatchCheckTint(
    color: Color?,
    fallbackForeground: Color,
    backingSurface: Color = Color.White,
): Color {
    if (color == null) return fallbackForeground
    val effective = if (color.alpha < 1f) color.compositeOver(backingSurface) else color
    val bgLuminance = effective.luminance()
    val contrastWithWhite = (1.0f + 0.05f) / (bgLuminance + 0.05f)
    val contrastWithDark = (max(bgLuminance, SwatchDarkCheckLuminance) + 0.05f) /
        (min(bgLuminance, SwatchDarkCheckLuminance) + 0.05f)
    return if (contrastWithDark > contrastWithWhite) SwatchDarkCheckInk else Color.White
}

/** RN features/goat-bot/MobileBotColorField.tsx:32-70. */
@Composable
fun GoatProfileColorSwatch(label: String, color: Color?, checked: Boolean, enabled: Boolean, onClick: () -> Unit) {
    val theme = GoatTheme.colors
    Box(Modifier.size(44.dp).clickable(enabled = enabled, role = Role.RadioButton, onClick = onClick)
        .semantics { contentDescription = label; selected = checked }.padding(6.dp).clip(CircleShape)
        .background(color ?: theme.groupedCard).border(if (checked) 2.dp else 1.dp, theme.foreground, CircleShape),
        contentAlignment = Alignment.Center) {
        if (checked) Text("✓", color = profileColorSwatchCheckTint(color, theme.foreground, theme.groupedCard))
    }
}
