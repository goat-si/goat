package si.goat.mobile.features.bots.editor

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.bots.pool.BotPoolMachine
import si.goat.mobile.features.bots.pool.BotPoolRules

/** Where a bot starts its work. Used for a member in its chat and for the main bot in Settings. Null means that nothing is set. */
@Composable
internal fun WorkMachineEditor(selectedId: String?, machines: List<BotPoolMachine>, enabled: Boolean, onPick: (String?) -> Unit) {
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Text(stringResource(R.string.b26_machine_title), style = MaterialTheme.typography.titleSmall, color = GoatTheme.colors.foreground)
        Text(stringResource(R.string.b26_machine_hint), style = MaterialTheme.typography.bodySmall, color = GoatTheme.colors.foregroundMuted)
        Column(Modifier.selectableGroup()) {
            BotChoiceRow(stringResource(R.string.b26_machine_none), selectedId == null, enabled) { onPick(null) }
            machines.forEach { machine ->
                val label = if (machine.online) machine.name else stringResource(R.string.b26_machine_offline, machine.name)
                BotChoiceRow(label, selectedId == machine.nodeId, enabled && machine.online) { onPick(machine.nodeId) }
            }
            val missing = selectedId?.takeIf { id -> machines.none { it.nodeId == id } }
            if (missing != null) {
                BotChoiceRow(stringResource(R.string.b26_machine_removed, BotPoolRules.machineName(machines, missing)), selected = true, enabled = false) {}
            }
        }
    }
}

@Composable
internal fun BotChoiceRow(label: String, selected: Boolean, enabled: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    Row(
        Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget)
            .selectable(selected = selected, enabled = enabled, role = Role.RadioButton, onClick = onClick),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            label,
            style = MaterialTheme.typography.bodyMedium,
            color = if (selected || enabled) colors.foreground else colors.foregroundMuted,
            modifier = Modifier.weight(1f),
        )
        if (selected) Icon(Icons.Outlined.Check, contentDescription = null, tint = colors.foreground, modifier = Modifier.size(18.dp))
    }
}
