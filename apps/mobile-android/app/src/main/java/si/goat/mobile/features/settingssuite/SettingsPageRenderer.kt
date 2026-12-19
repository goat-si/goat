package si.goat.mobile.features.settingssuite

import androidx.compose.foundation.clickable
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Remove
import androidx.compose.material3.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
internal fun SettingsPageContent(page: SettingsPage, viewModel: SettingsSuiteViewModel, onOpenExternalUrl: (String) -> Unit = {}, onOpenDiagnostics: () -> Unit = {}, onPairMachine: () -> Unit = {}) {
    val colors = GoatTheme.colors
    LazyColumn(contentPadding = PaddingValues(16.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
        if (page.sections.isEmpty()) item {
            Column { page.emptyTitle?.let { Text(it, style = MaterialTheme.typography.titleMedium, color = colors.foreground) }; page.emptyDetail?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted) } }
        }
        page.sections.forEach { section -> item {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                section.title?.let { Text(it, style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted) }
                Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
                    Column { section.controls.forEachIndexed { index, control ->
                        if (index > 0) HorizontalDivider(color = colors.divider)
                        SettingsControlRow(control, viewModel, onOpenExternalUrl, onOpenDiagnostics, onPairMachine)
                    } }
                }
                section.footer?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted) }
            }
        } }
    }
}

@Composable
private fun SettingsControlRow(control: SettingsControl, vm: SettingsSuiteViewModel, url: (String) -> Unit, diagnostics: () -> Unit, pair: () -> Unit) {
    val colors = GoatTheme.colors
    val row = Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget)
    when (control) {
        is SettingsControl.Toggle -> Row(row.toggleable(control.checked, enabled = control.enabled, role = Role.Switch) { vm.apply(SettingsMutation.Toggle(control.id, it)) }.padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
            ControlLabel(control.label, control.subtitle, Modifier.weight(1f)); Switch(checked = control.checked, onCheckedChange = null, enabled = control.enabled)
        }
        is SettingsControl.Choice -> Column {
            ControlLabel(control.label, control.subtitle, Modifier.padding(16.dp))
            control.options.forEachIndexed { index, option -> Row(row.selectable(index == control.selectedIndex, role = Role.RadioButton) { vm.apply(SettingsMutation.Choose(control.id, index)) }.padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
                RadioButton(selected = index == control.selectedIndex, onClick = null); Text(option, Modifier.padding(start = 12.dp), color = colors.foreground)
            } }
        }
        is SettingsControl.Action -> Row(row.alpha(if (control.enabled) 1f else 0.45f).clickable(enabled = control.enabled) {
            when (val effect = control.effect) {
                SettingsActionEffect.Mutate -> vm.apply(SettingsMutation.Act(control.id))
                is SettingsActionEffect.Confirm -> vm.request(effect.confirmation)
                is SettingsActionEffect.Navigate -> vm.open(effect.route)
                is SettingsActionEffect.External -> when { effect.key == "about.diagnostics" -> diagnostics(); effect.key == "pair.machine" -> pair(); effect.key.startsWith("url:") -> url(effect.key.removePrefix("url:")) }
            }
        }.padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) { ControlLabel(control.label, control.subtitle, Modifier.weight(1f), control.destructive) }
        is SettingsControl.Info -> Row(row.padding(16.dp), verticalAlignment = Alignment.CenterVertically) { ControlLabel(control.label, null, Modifier.weight(1f)); Text(control.value, color = colors.foregroundMuted) }
        is SettingsControl.Navigate -> Row(row.clickable { vm.open(control.route) }.padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
            ControlLabel(control.label, control.value, Modifier.weight(1f)); Icon(Icons.AutoMirrored.Rounded.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundMuted)
        }
        is SettingsControl.Stepper -> Row(row.padding(start = 16.dp), verticalAlignment = Alignment.CenterVertically) {
            ControlLabel(control.label, null, Modifier.weight(1f))
            IconButton(onClick = { vm.apply(SettingsMutation.Step(control.id, control.value - 1)) }, enabled = control.value > control.range.first) { Icon(Icons.Rounded.Remove, contentDescription = "Decrease ${control.label}") }
            Text(control.value.toString(), color = colors.foreground)
            IconButton(onClick = { vm.apply(SettingsMutation.Step(control.id, control.value + 1)) }, enabled = control.value < control.range.last) { Icon(Icons.Rounded.Add, contentDescription = "Increase ${control.label}") }
        }
    }
}

@Composable
private fun ControlLabel(label: String, subtitle: String?, modifier: Modifier = Modifier, destructive: Boolean = false) {
    val colors = GoatTheme.colors
    Column(modifier.padding(vertical = 10.dp)) {
        Text(label, style = MaterialTheme.typography.bodyLarge, color = if (destructive) colors.danger else colors.foreground)
        subtitle?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted) }
    }
}
