package si.goat.mobile.features.settings.pages

import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.runtime.remember
import androidx.compose.ui.semantics.clearAndSetSemantics
import si.goat.mobile.designsystem.theme.GoatAccessibilityColors
import si.goat.mobile.designsystem.theme.GoatDiffColors
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatThemePaletteId
import si.goat.mobile.designsystem.theme.GoatThemePalettes
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.DarkMode
import androidx.compose.material.icons.outlined.LightMode
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.SettingsColorScheme
import si.goat.mobile.features.settings.SettingsThemePalette
import si.goat.mobile.features.settings.localizedSettingsText

/**
 * Extracted from SettingsAppearanceScreen.kt to stay under the 600-line file cap:
 * ColorSchemeModeCard, ThemePaletteCard, TerminalAppearancePreview, CodeAppearancePreview,
 * FontSizeSliderRow, AppearanceToggleRow.
 */
@Composable
internal fun AppearanceSectionHeading(title: String) {
    Text(
        text = localizedSettingsText(title),
        style = MaterialTheme.typography.labelLarge,
        color = GoatTheme.colors.foregroundMuted,
        modifier = Modifier.padding(horizontal = 8.dp),
    )
}

@Composable
internal fun ColorSchemeModeCard(
    scheme: SettingsColorScheme,
    selected: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val shape = RoundedCornerShape(GoatRadius.InsetSection)
    Surface(
        color = if (selected) colors.secondarySurface else colors.card,
        shape = shape,
        modifier = modifier
            .border(if (selected) 2.dp else 1.dp, if (selected) colors.primary else colors.border, shape)
            .selectable(selected = selected, role = Role.RadioButton, onClick = onClick),
    ) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(vertical = 12.dp, horizontal = 8.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Box(
                modifier = Modifier
                    .width(48.dp)
                    .height(74.dp)
                    .clip(RoundedCornerShape(10.dp))
                    .border(1.dp, colors.border, RoundedCornerShape(10.dp)),
            ) {
                when (scheme) {
                    SettingsColorScheme.LIGHT -> PhoneMockupHalf(isDark = false, modifier = Modifier.fillMaxSize())
                    SettingsColorScheme.DARK -> PhoneMockupHalf(isDark = true, modifier = Modifier.fillMaxSize())
                    SettingsColorScheme.SYSTEM -> Row(Modifier.fillMaxSize()) {
                        PhoneMockupHalf(isDark = false, modifier = Modifier.weight(1f).fillMaxHeight())
                        PhoneMockupHalf(isDark = true, modifier = Modifier.weight(1f).fillMaxHeight())
                    }
                }
            }
            Text(
                text = localizedSettingsText(scheme.label),
                style = MaterialTheme.typography.labelLarge.copy(fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium),
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

@Composable
private fun PhoneMockupHalf(isDark: Boolean, modifier: Modifier) {
    val bg = if (isDark) GoatTokens.DarkScreen else GoatTokens.LightScreen
    val card = if (isDark) GoatTokens.DarkCard else GoatTokens.LightCard
    val ink = if (isDark) GoatTokens.DarkPrimaryInk else GoatTokens.LightPrimaryInk
    Column(
        modifier = modifier.background(bg).padding(4.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Box(Modifier.fillMaxWidth(0.7f).height(4.dp).clip(RoundedCornerShape(2.dp)).background(ink.copy(alpha = 0.65f)))
        Box(Modifier.fillMaxWidth().height(18.dp).clip(RoundedCornerShape(4.dp)).background(card))
        Box(Modifier.fillMaxWidth().height(12.dp).clip(RoundedCornerShape(4.dp)).background(card))
    }
}

@Composable
internal fun ThemePaletteCard(
    option: SettingsAppearanceThemeOption,
    lightSelected: Boolean,
    darkSelected: Boolean,
    onSelectBoth: () -> Unit,
    onSelectLight: () -> Unit,
    onSelectDark: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val palette = SettingsThemePalette.entries.firstOrNull { it.id == option.id }
    val lightBg = palette?.let { Color(0xFF000000L or it.light.background) } ?: colors.card
    val lightAccent = palette?.let { Color(0xFF000000L or it.light.accent) } ?: colors.focus
    val darkBg = palette?.let { Color(0xFF000000L or it.dark.background) } ?: GoatTokens.DarkCard
    val darkAccent = palette?.let { Color(0xFF000000L or it.dark.accent) } ?: GoatTokens.DarkFocus
    val anySelected = lightSelected || darkSelected
    val shape = RoundedCornerShape(GoatRadius.InsetSection)

    Surface(
        color = if (anySelected) colors.secondarySurface else colors.card,
        shape = shape,
        modifier = modifier
            .border(if (anySelected) 2.dp else 1.dp, if (anySelected) colors.primary else colors.border, shape)
            .clickable(role = Role.Button, onClick = onSelectBoth),
    ) {
        Column(
            modifier = Modifier.fillMaxWidth().padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(10.dp, Alignment.CenterHorizontally),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                ThemePreviewOrb(
                    bg = lightBg,
                    accent = lightAccent,
                    selected = lightSelected,
                    isDarkOrb = false,
                    a11y = stringResource(R.string.b23_set_theme_light, option.label),
                    onClick = onSelectLight,
                )
                ThemePreviewOrb(
                    bg = darkBg,
                    accent = darkAccent,
                    selected = darkSelected,
                    isDarkOrb = true,
                    a11y = stringResource(R.string.b23_set_theme_dark, option.label),
                    onClick = onSelectDark,
                )
            }
            Text(
                text = option.label,
                style = MaterialTheme.typography.bodyMedium.copy(fontWeight = if (anySelected) FontWeight.SemiBold else FontWeight.Medium),
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

@Composable
private fun ThemePreviewOrb(
    bg: Color,
    accent: Color,
    selected: Boolean,
    isDarkOrb: Boolean,
    a11y: String,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier
            .size(44.dp)
            .clip(CircleShape)
            .background(bg)
            .border(
                width = if (selected) 2.dp else 1.dp,
                color = if (selected) colors.primary else colors.border,
                shape = CircleShape,
            )
            .semantics { contentDescription = a11y }
            .selectable(selected = selected, role = Role.RadioButton, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Box(Modifier.size(14.dp).clip(CircleShape).background(accent))
        Icon(
            imageVector = if (isDarkOrb) Icons.Outlined.DarkMode else Icons.Outlined.LightMode,
            contentDescription = null,
            tint = if (isDarkOrb) GoatTokens.DarkPrimaryInk else GoatTokens.LightPrimaryInk,
            modifier = Modifier
                .align(Alignment.BottomEnd)
                .padding(4.dp)
                .size(12.dp),
        )
    }
}

@Composable
internal fun TerminalAppearancePreview(fontSizePt: Double) {
    val colors = GoatTheme.colors
    val inks = terminalPreviewInks(colors)
    val sizeSp = fontSizePt.toFloat().sp
    Surface(
        color = colors.terminalCanvas,
        shape = RoundedCornerShape(12.dp),
        modifier = Modifier.fillMaxWidth().padding(14.dp),
    ) {
        Column(Modifier.fillMaxWidth().padding(12.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                "\u2192 goat git:(main) \u2717 vpr dev",
                style = GoatTokens.MonoStyle.copy(fontSize = sizeSp, lineHeight = (fontSizePt * 1.35).sp),
                color = inks.text,
            )
            Text(
                "VITE v7.1.1  ready in 214 ms",
                style = GoatTokens.MonoStyle.copy(fontSize = sizeSp, lineHeight = (fontSizePt * 1.35).sp),
                color = inks.success,
            )
            Text(
                "Local: http://127.0.0.1:5173/",
                style = GoatTokens.MonoStyle.copy(fontSize = sizeSp, lineHeight = (fontSizePt * 1.35).sp),
                color = inks.muted,
            )
            Text(
                "\u2713 85 passed (85)",
                style = GoatTokens.MonoStyle.copy(fontSize = sizeSp, lineHeight = (fontSizePt * 1.35).sp),
                color = inks.success,
            )
            Text(
                "READY watching for changes",
                style = GoatTokens.MonoStyle.copy(fontSize = sizeSp, lineHeight = (fontSizePt * 1.35).sp),
                color = inks.text,
            )
        }
    }
}

@Composable
internal fun CodeAppearancePreview(fontSizePt: Int, wordBreak: Boolean) {
    val colors = GoatTheme.colors
    val lines = listOf(
        "1" to "export function formatStatus(host: string, connected: boolean) {",
        "2" to "  return connected ? `\${host} ready` : `\${host} offline`;",
        "3" to "}",
    )
    val baseModifier = if (wordBreak) {
        Modifier.fillMaxWidth().padding(14.dp)
    } else {
        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(14.dp)
    }
    Column(modifier = baseModifier, verticalArrangement = Arrangement.spacedBy(3.dp)) {
        lines.forEach { (num, code) ->
            Row(horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.Top) {
                Text(
                    text = num,
                    style = GoatTokens.MonoStyle.copy(
                        fontSize = fontSizePt.sp,
                        lineHeight = (fontSizePt * 1.4f).sp,
                        fontFeatureSettings = GoatTokens.TabularFontFeature,
                    ),
                    color = colors.foregroundTertiary,
                    modifier = Modifier.width(18.dp),
                )
                Text(
                    text = code,
                    style = GoatTokens.MonoStyle.copy(
                        fontFamily = FontFamily.Monospace,
                        fontSize = fontSizePt.sp,
                        lineHeight = (fontSizePt * 1.4f).sp,
                    ),
                    color = colors.foreground,
                    softWrap = wordBreak,
                )
            }
        }
    }
}

@Composable
internal fun FontSizeSliderRow(
    label: String,
    value: Float,
    valueRange: ClosedFloatingPointRange<Float>,
    steps: Int,
    formattedValue: String,
    onValueChange: (Float) -> Unit,
) {
    val colors = GoatTheme.colors
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(label, style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
            Text(
                formattedValue,
                style = MaterialTheme.typography.bodyMedium.copy(fontFeatureSettings = GoatTokens.TabularFontFeature),
                color = colors.foregroundMuted,
            )
        }
        Slider(
            value = value,
            onValueChange = onValueChange,
            valueRange = valueRange,
            steps = steps.coerceAtLeast(0),
            colors = SliderDefaults.colors(
                thumbColor = colors.primary,
                activeTrackColor = colors.primary,
                inactiveTrackColor = colors.border,
            ),
        )
    }
}

@Composable
internal fun AppearanceToggleRow(
    label: String,
    subtitle: String?,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 56.dp)
            .toggleable(value = checked, role = Role.Switch, onValueChange = onCheckedChange)
            .padding(horizontal = 16.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(label, style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
            subtitle?.let { Text(localizedSettingsText(it), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted) }
        }
        SettingsSwitch(checked = checked, onCheckedChange = null)
    }
}

/** Red and green, or blue and orange, for removed and added lines; each choice shows its own colors. */
@Composable
internal fun DiffColorsRow(selected: GoatDiffColors, onSelect: (GoatDiffColors) -> Unit) {
    val colors = GoatTheme.colors
    Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(stringResource(R.string.b25_look_diff), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
            Text(stringResource(R.string.b25_look_diff_detail), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        }
        Row(Modifier.fillMaxWidth().selectableGroup(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            GoatDiffColors.entries.forEach { option ->
                val shown = remember(colors, option) { GoatAccessibilityColors(diffColors = option).applyTo(GoatThemePalettes.tokensFor(GoatThemePaletteId.STOCK, colors.isDark)) }
                val shape = RoundedCornerShape(GoatRadius.Segment)
                Column(
                    Modifier
                        .weight(1f)
                        .border(GoatLayout.BorderWidth, if (option == selected) colors.foreground else colors.border, shape)
                        .clip(shape)
                        .selectable(selected = option == selected, role = Role.RadioButton) { onSelect(option) }
                        .padding(10.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    DiffSample("+ a", shown.diffAddForeground, shown.diffAddSurface)
                    DiffSample("- b", shown.diffRemoveForeground, shown.diffRemoveSurface)
                    Text(
                        stringResource(if (option == GoatDiffColors.BLUE_ORANGE) R.string.b25_look_diff_blue_orange else R.string.b25_look_diff_red_green),
                        style = MaterialTheme.typography.labelLarge,
                        color = colors.foreground,
                    )
                }
            }
        }
    }
}

@Composable
private fun DiffSample(text: String, ink: Color, surface: Color) = Text(
    text,
    modifier = Modifier.fillMaxWidth().background(surface).padding(horizontal = 6.dp, vertical = 2.dp).clearAndSetSemantics {},
    style = GoatTokens.MonoStyle,
    color = ink,
)
