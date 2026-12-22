package si.goat.mobile.features.threads.detail

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatSwitch
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.threads.ComposerModelBlock
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerModelTrait
import si.goat.mobile.features.threads.ComposerOptionValue
import si.goat.mobile.features.threads.ComposerSelection

/** The model's own options, one row each: a switch such as Thinking, or a menu of values such as the context window. */
@Composable
internal fun PickerTraitRows(
    traits: List<ComposerModelTrait>,
    draft: ComposerSelection,
    onTrait: (ComposerModelTrait, ComposerOptionValue) -> Unit,
) {
    if (traits.isEmpty()) return
    Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp)) {
        traits.forEach { trait ->
            val value = trait.valueIn(draft.optionSelections)
            if (trait.isSwitch) {
                TraitRow(trait.label) {
                    GoatSwitch(
                        checked = (value as? ComposerOptionValue.Flag)?.value == true,
                        onCheckedChange = { onTrait(trait, ComposerOptionValue.Flag(it)) },
                        contentDescription = trait.label,
                    )
                }
            } else {
                TraitMenuRow(trait, (value as? ComposerOptionValue.Text)?.value) { onTrait(trait, ComposerOptionValue.Text(it)) }
            }
        }
    }
}

@Composable
private fun TraitMenuRow(trait: ComposerModelTrait, selected: String?, onChoose: (String) -> Unit) {
    val colors = GoatTheme.colors
    var expanded by remember { mutableStateOf(false) }
    val current = trait.choices.firstOrNull { it.value == selected }?.label.orEmpty()
    TraitRow(
        trait.label,
        Modifier.clickable(role = Role.Button) { expanded = true }.semantics(mergeDescendants = true) { stateDescription = current },
    ) {
        Box {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(current, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted, maxLines = 1)
                Icon(Icons.Rounded.ExpandMore, contentDescription = null, tint = colors.foregroundTertiary, modifier = Modifier.size(16.dp))
            }
            PickerDropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
                trait.choices.forEach { choice ->
                    PickerCheckMenuItem(label = choice.label, selected = choice.value == selected, onClick = { expanded = false; onChoose(choice.value) })
                }
            }
        }
    }
}

@Composable
private fun TraitRow(label: String, modifier: Modifier = Modifier, control: @Composable () -> Unit) {
    Row(
        modifier = modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(
            label, style = MaterialTheme.typography.bodyMedium, color = GoatTheme.colors.foreground,
            maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
        )
        control()
    }
}

/** What to do on the computer before this model can run, or null. */
@Composable
internal fun modelBlockText(option: ComposerModelOption): String? = when (option.details.block) {
    ComposerModelBlock.SIGNED_OUT -> stringResource(R.string.b24m_model_signed_out, option.provider)
    ComposerModelBlock.NOT_INSTALLED -> stringResource(R.string.b24m_model_not_installed, option.provider)
    null -> null
}
