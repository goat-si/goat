package si.goat.mobile.features.settings.pages

import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.graphics.luminance
import si.goat.mobile.designsystem.theme.GoatColorTokens
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** WCAG contrast that text needs, and the lower one for the parts of a control. */
internal const val MIN_TEXT_CONTRAST = 4.5f
internal const val MIN_CONTROL_CONTRAST = 3f

internal fun contrast(a: Color, b: Color): Float {
    val (x, y) = a.luminance() to b.luminance()
    return (maxOf(x, y) + 0.05f) / (minOf(x, y) + 0.05f)
}

/** The first of [inks] that reaches [minimum] on every surface, else the one that comes closest. */
internal fun firstVisible(surfaces: List<Color>, minimum: Float, inks: List<Color>): Color {
    fun worst(ink: Color) = surfaces.minOf { contrast(ink, it) }
    return inks.firstOrNull { worst(it) >= minimum } ?: inks.maxBy(::worst)
}

/** An off switch: [ink] draws the outline and the thumb, visible against both the [track] and the card around it. */
internal data class OffSwitchColors(val track: Color, val ink: Color, val disabledInk: Color)

internal fun offSwitchColors(colors: GoatColorTokens): OffSwitchColors {
    val track = colors.switchInactiveTrack.compositeOver(colors.card)
    val ink = firstVisible(
        listOf(track, colors.card, colors.groupedCard), MIN_CONTROL_CONTRAST,
        listOf(colors.switchInactiveThumb, colors.foregroundMuted, colors.foreground),
    )
    return OffSwitchColors(track, ink, ink.copy(alpha = 0.55f).compositeOver(track))
}

/** The switch of every Settings page. Material's own off colours vanish on GOAT's cards in both appearances. */
@Composable
internal fun SettingsSwitch(
    checked: Boolean,
    onCheckedChange: ((Boolean) -> Unit)?,
    modifier: Modifier = Modifier,
    enabled: Boolean = true,
) {
    val colors = GoatTheme.colors
    val off = offSwitchColors(colors)
    Switch(
        checked = checked,
        onCheckedChange = onCheckedChange,
        modifier = modifier,
        enabled = enabled,
        colors = SwitchDefaults.colors(
            checkedTrackColor = colors.switchActiveTrack,
            checkedThumbColor = colors.switchActiveThumb,
            checkedBorderColor = colors.switchActiveTrack,
            uncheckedTrackColor = off.track,
            uncheckedThumbColor = off.ink,
            uncheckedBorderColor = off.ink,
            disabledCheckedTrackColor = colors.switchActiveTrack.copy(alpha = 0.45f).compositeOver(colors.card),
            disabledCheckedThumbColor = colors.switchActiveThumb,
            disabledUncheckedTrackColor = off.track,
            disabledUncheckedThumbColor = off.disabledInk,
            disabledUncheckedBorderColor = off.disabledInk,
        ),
    )
}

/** The text colours of the terminal preview. Several light themes keep a dark terminal, where their dark green cannot be read. */
internal data class TerminalPreviewInks(val text: Color, val muted: Color, val success: Color)

internal fun terminalPreviewInks(colors: GoatColorTokens): TerminalPreviewInks {
    val canvas = listOf(colors.terminalCanvas)
    val text = firstVisible(canvas, MIN_TEXT_CONTRAST, listOf(colors.terminalForeground, Color.White, Color.Black))
    return TerminalPreviewInks(
        text = text,
        muted = firstVisible(canvas, MIN_TEXT_CONTRAST, listOf(colors.terminalMuted, text)),
        success = firstVisible(canvas, MIN_TEXT_CONTRAST, listOf(colors.statusOnline, GoatTokens.DarkStatusOnline, GoatTokens.LightStatusOnline, text)),
    )
}
