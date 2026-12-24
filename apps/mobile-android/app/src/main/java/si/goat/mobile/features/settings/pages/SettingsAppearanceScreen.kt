package si.goat.mobile.features.settings.pages

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import java.util.Locale
import kotlin.math.roundToInt
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.settings.SettingsColorScheme
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.snapshotFor
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.localizedSettingsText

/**
 * Dedicated Appearance screen matching RN SettingsAppearanceRouteScreen.tsx and
 * ThemeAppearanceSection / TextAppearanceSection / TerminalAppearanceSection / CodeAppearanceSection.
 */
@Composable
internal fun SettingsAppearanceScreen(
    viewModel: SettingsSuiteViewModel,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val snapshot = state.snapshotFor(SettingsRoute.APPEARANCE)?.withAppTheme(state.appTheme) ?: return
    val prefs = snapshot.appearance
    val colors = GoatTheme.colors
    val themeOptions = SettingsAppearanceModel.availableThemeOptions(snapshot.dynamicColorAvailable)

    LazyColumn(
        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 16.dp),
        verticalArrangement = Arrangement.spacedBy(24.dp),
    ) {
        item(key = "color-scheme") {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                AppearanceSectionHeading("Color scheme")
                Row(
                    modifier = Modifier.fillMaxWidth().selectableGroup(),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    SettingsColorScheme.entries.forEachIndexed { index, scheme ->
                        ColorSchemeModeCard(
                            scheme = scheme,
                            selected = prefs.colorScheme == scheme,
                            onClick = { viewModel.apply(SettingsMutation.Choose(SettingsControlIds.APPEARANCE_SCHEME, index)) },
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
            }
        }

        item(key = "themes") {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                AppearanceSectionHeading("Themes")
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    themeOptions.chunked(2).forEach { rowOptions ->
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            rowOptions.forEach { option ->
                                val idx = themeOptions.indexOf(option)
                                ThemePaletteCard(
                                    option = option,
                                    lightSelected = prefs.lightThemeId == option.id,
                                    darkSelected = prefs.darkThemeId == option.id,
                                    onSelectBoth = {
                                        viewModel.apply(SettingsMutation.Choose(SettingsControlIds.APPEARANCE_BOTH_THEMES, idx))
                                    },
                                    onSelectLight = {
                                        viewModel.apply(SettingsMutation.Choose(SettingsControlIds.APPEARANCE_LIGHT_THEME, idx))
                                    },
                                    onSelectDark = {
                                        viewModel.apply(SettingsMutation.Choose(SettingsControlIds.APPEARANCE_DARK_THEME, idx))
                                    },
                                    modifier = Modifier.weight(1f),
                                )
                            }
                            if (rowOptions.size == 1) {
                                Spacer(Modifier.weight(1f))
                            }
                        }
                    }
                }
            }
        }

        item(key = "computer-theme") {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                AppearanceSectionHeading(SettingsAppearanceModel.SECTION_COMPUTER_THEME)
                Surface(color = colors.card, shape = RoundedCornerShape(GoatRadius.InsetSection), modifier = Modifier.fillMaxWidth()) {
                    AppearanceToggleRow(
                        label = stringResource(R.string.settings_suite_sync_computer_theme),
                        subtitle = "Use custom colors and layout set on your connected computer.",
                        checked = prefs.syncComputerTheme,
                        onCheckedChange = { viewModel.apply(SettingsMutation.Toggle(SettingsControlIds.APPEARANCE_SYNC_COMPUTER, it)) },
                    )
                }
            }
        }

        if (prefs.hostThemeCustomized) {
            item(key = "agent-theme") {
                val resetShape = RoundedCornerShape(12.dp)
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    AppearanceSectionHeading(SettingsAppearanceModel.SECTION_AGENT_THEME)
                    Surface(
                        color = colors.card,
                        shape = resetShape,
                        modifier = Modifier
                            .fillMaxWidth()
                            .border(GoatLayout.BorderWidth, colors.border, resetShape)
                            .clickable(role = Role.Button) {
                                viewModel.apply(SettingsMutation.Act(SettingsControlIds.APPEARANCE_AGENT_RESET))
                            },
                    ) {
                        Column(Modifier.padding(horizontal = 16.dp, vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(
                                localizedSettingsText(SettingsAppearanceModel.AGENT_RESET_LABEL),
                                style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.Medium),
                                color = colors.foreground,
                            )
                            Text(
                                localizedSettingsText(SettingsAppearanceModel.AGENT_RESET_SUBTITLE),
                                style = MaterialTheme.typography.bodySmall,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                }
            }
        }

        item(key = "accessibility-colors") {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                AppearanceSectionHeading(SettingsAppearanceModel.SECTION_ACCESSIBILITY)
                Surface(color = colors.card, shape = RoundedCornerShape(GoatRadius.InsetSection), modifier = Modifier.fillMaxWidth()) {
                    Column {
                        AppearanceToggleRow(
                            label = stringResource(R.string.b25_look_contrast),
                            subtitle = SettingsAppearanceModel.HIGH_CONTRAST_DETAIL,
                            checked = prefs.highContrast,
                            onCheckedChange = { viewModel.apply(SettingsMutation.Toggle(SettingsControlIds.APPEARANCE_HIGH_CONTRAST, it)) },
                        )
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                        DiffColorsRow(prefs.diffColors) { viewModel.apply(SettingsMutation.Choose(SettingsControlIds.APPEARANCE_DIFF_COLORS, it.ordinal)) }
                    }
                }
            }
        }

        item(key = "text-appearance") {
            val textPt = prefs.textSizePt.coerceIn(
                SettingsAppearanceModel.TEXT_SIZE_RANGE.first,
                SettingsAppearanceModel.TEXT_SIZE_RANGE.last,
            )
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                AppearanceSectionHeading(SettingsAppearanceModel.SECTION_TEXT)
                Surface(color = colors.card, shape = RoundedCornerShape(GoatRadius.InsetSection), modifier = Modifier.fillMaxWidth()) {
                    Column {
                        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(
                                text = localizedSettingsText("The quick brown fox jumps over the lazy dog."),
                                style = MaterialTheme.typography.bodyLarge.copy(fontSize = textPt.sp, lineHeight = (textPt * 1.35f).sp),
                                color = colors.foreground,
                            )
                            Text(
                                text = localizedSettingsText("Messages, labels, and headings scale with this size."),
                                style = MaterialTheme.typography.bodySmall.copy(fontSize = (textPt - 2).coerceAtLeast(12).sp),
                                color = colors.foregroundMuted,
                            )
                        }
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                        FontSizeSliderRow(
                            label = stringResource(R.string.settings_suite_text_size),
                            value = textPt.toFloat(),
                            valueRange = SettingsAppearanceModel.TEXT_SIZE_RANGE.first.toFloat()..SettingsAppearanceModel.TEXT_SIZE_RANGE.last.toFloat(),
                            steps = SettingsAppearanceModel.TEXT_SIZE_RANGE.last - SettingsAppearanceModel.TEXT_SIZE_RANGE.first - 1,
                            formattedValue = "$textPt pt",
                            onValueChange = { raw ->
                                val next = raw.roundToInt().coerceIn(SettingsAppearanceModel.TEXT_SIZE_RANGE)
                                if (next != textPt) {
                                    viewModel.apply(SettingsMutation.Step(SettingsControlIds.APPEARANCE_TEXT_SIZE, next))
                                }
                            },
                        )
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                        AppearanceToggleRow(
                            label = stringResource(R.string.settings_suite_render_math),
                            subtitle = null,
                            checked = prefs.renderMath,
                            onCheckedChange = { viewModel.apply(SettingsMutation.Toggle(SettingsControlIds.APPEARANCE_RENDER_MATH, it)) },
                        )
                    }
                }
            }
        }

        item(key = "terminal-appearance") {
            val effectiveTerminalPt = if (prefs.terminalCustomFont) {
                prefs.terminalFontPt.coerceIn(
                    SettingsAppearanceModel.TERMINAL_SIZE_RANGE.first.toDouble(),
                    SettingsAppearanceModel.TERMINAL_SIZE_RANGE.last.toDouble(),
                )
            } else {
                10.5
            }
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                AppearanceSectionHeading(SettingsAppearanceModel.SECTION_TERMINAL)
                Surface(color = colors.card, shape = RoundedCornerShape(GoatRadius.InsetSection), modifier = Modifier.fillMaxWidth()) {
                    Column {
                        TerminalAppearancePreview(fontSizePt = effectiveTerminalPt)
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                        AppearanceToggleRow(
                            label = stringResource(R.string.settings_suite_custom_font_size),
                            subtitle = null,
                            checked = prefs.terminalCustomFont,
                            onCheckedChange = { viewModel.apply(SettingsMutation.Toggle(SettingsControlIds.APPEARANCE_TERMINAL_CUSTOM, it)) },
                        )
                        if (prefs.terminalCustomFont) {
                            HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                            FontSizeSliderRow(
                                label = stringResource(R.string.settings_suite_font_size),
                                value = effectiveTerminalPt.toFloat(),
                                valueRange = 6.0f..14.0f,
                                steps = 15,
                                formattedValue = String.format(Locale.US, "%.1f pt", effectiveTerminalPt),
                                onValueChange = { raw ->
                                    val half = (raw * 2f).roundToInt().coerceIn(12, 28)
                                    val next = half / 2.0
                                    if (next != effectiveTerminalPt) {
                                        viewModel.apply(SettingsMutation.Step(SettingsControlIds.APPEARANCE_TERMINAL_SIZE_HALF, half))
                                    }
                                },
                            )
                        }
                    }
                }
            }
        }

        item(key = "code-appearance") {
            val effectiveCodePt = if (prefs.codeCustomFont) {
                prefs.codeFontPt.coerceIn(
                    SettingsAppearanceModel.CODE_SIZE_RANGE.first,
                    SettingsAppearanceModel.CODE_SIZE_RANGE.last,
                )
            } else {
                12
            }
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                AppearanceSectionHeading(SettingsAppearanceModel.SECTION_CODE_DIFFS)
                Surface(color = colors.card, shape = RoundedCornerShape(GoatRadius.InsetSection), modifier = Modifier.fillMaxWidth()) {
                    Column {
                        CodeAppearancePreview(fontSizePt = effectiveCodePt, wordBreak = prefs.codeWordBreak)
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                        AppearanceToggleRow(
                            label = stringResource(R.string.settings_suite_custom_font_size),
                            subtitle = null,
                            checked = prefs.codeCustomFont,
                            onCheckedChange = { viewModel.apply(SettingsMutation.Toggle(SettingsControlIds.APPEARANCE_CODE_CUSTOM, it)) },
                        )
                        if (prefs.codeCustomFont) {
                            HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                            FontSizeSliderRow(
                                label = stringResource(R.string.settings_suite_font_size),
                                value = effectiveCodePt.toFloat(),
                                valueRange = SettingsAppearanceModel.CODE_SIZE_RANGE.first.toFloat()..SettingsAppearanceModel.CODE_SIZE_RANGE.last.toFloat(),
                                steps = SettingsAppearanceModel.CODE_SIZE_RANGE.last - SettingsAppearanceModel.CODE_SIZE_RANGE.first - 1,
                                formattedValue = "$effectiveCodePt pt",
                                onValueChange = { raw ->
                                    val next = raw.roundToInt().coerceIn(SettingsAppearanceModel.CODE_SIZE_RANGE)
                                    if (next != effectiveCodePt) {
                                        viewModel.apply(SettingsMutation.Step(SettingsControlIds.APPEARANCE_CODE_SIZE, next))
                                    }
                                },
                            )
                        }
                        HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                        AppearanceToggleRow(
                            label = stringResource(R.string.settings_suite_word_break),
                            subtitle = null,
                            checked = prefs.codeWordBreak,
                            onCheckedChange = { viewModel.apply(SettingsMutation.Toggle(SettingsControlIds.APPEARANCE_WORD_BREAK, it)) },
                        )
                    }
                }
            }
        }
    }
}
