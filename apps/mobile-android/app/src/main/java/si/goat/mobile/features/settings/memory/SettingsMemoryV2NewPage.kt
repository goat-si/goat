package si.goat.mobile.features.settings.memory

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatPrimaryButton
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.components.GoatTextField
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.localizedSettingsText

/** One row of choices; the marked one is the filter in use. */
@Composable
internal fun MemoryFilterChips(choices: List<Pair<String, String>>, selected: String, onSelect: (String) -> Unit) {
    val colors = GoatTheme.colors
    Row(
        Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).selectableGroup(),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        choices.forEach { (id, label) ->
            val on = id == selected
            Box(
                Modifier
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .selectable(selected = on, role = Role.RadioButton) { onSelect(id) },
                contentAlignment = Alignment.Center,
            ) {
                Surface(
                    shape = CircleShape,
                    color = if (on) colors.foreground else colors.secondarySurface,
                    modifier = Modifier.clip(CircleShape),
                ) {
                    Text(
                        label,
                        modifier = Modifier.padding(horizontal = 14.dp, vertical = 8.dp),
                        style = MaterialTheme.typography.labelLarge,
                        color = if (on) colors.screen else colors.foreground,
                    )
                }
            }
        }
    }
}

/** Starts USER.md, which the computer reads in every conversation, or a page in one of the memory folders. */
@Composable
internal fun MemoryNewPageCard(hasUserMd: Boolean, enabled: Boolean, onCreate: (NewMemoryPage) -> Unit) {
    val colors = GoatTheme.colors
    val userTitle = stringResource(R.string.b25_mem_user_title)
    var open by rememberSaveable { mutableStateOf(false) }
    var folder by rememberSaveable { mutableStateOf(MemoryPageFolder.PROJECTS) }
    var name by rememberSaveable { mutableStateOf("") }
    var choosing by remember { mutableStateOf(false) }
    if (!open) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (!hasUserMd) {
                GoatSecondaryButton(
                    text = stringResource(R.string.b25_mem_create_user),
                    onClick = { onCreate(MemoryNewPages.userMd(userTitle)) },
                    enabled = enabled,
                )
            }
            GoatSecondaryButton(text = stringResource(R.string.b25_mem_new_page), onClick = { open = true }, enabled = enabled)
        }
        return
    }
    val page = remember(folder, name) { MemoryNewPages.page(folder, name) }
    Surface(
        shape = RoundedCornerShape(GoatRadius.InsetSection),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
    ) {
        Column(Modifier.fillMaxWidth().padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text(stringResource(R.string.b25_mem_new_page), style = MaterialTheme.typography.titleSmall, color = colors.foreground)
            Box {
                Row(
                    Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget).clickable(role = Role.DropdownList) { choosing = true },
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween,
                ) {
                    Text(stringResource(R.string.b25_mem_new_page_folder), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                    Text(stringResource(folder.label), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
                }
                DropdownMenu(expanded = choosing, onDismissRequest = { choosing = false }, containerColor = colors.card) {
                    MemoryPageFolder.entries.forEach { choice ->
                        DropdownMenuItem(
                            text = { Text(stringResource(choice.label), color = colors.foreground) },
                            onClick = {
                                folder = choice
                                choosing = false
                            },
                        )
                    }
                }
            }
            GoatTextField(
                value = name,
                onValueChange = { name = it },
                placeholder = stringResource(R.string.b25_mem_new_page_name),
                modifier = Modifier.fillMaxWidth(),
            )
            page?.let { Text(it.path, style = GoatTokens.MonoStyle, color = colors.foregroundMuted) }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End)) {
                GoatSecondaryButton(text = localizedSettingsText("Cancel"), onClick = { open = false })
                GoatPrimaryButton(
                    text = stringResource(R.string.b25_mem_new_page_create),
                    onClick = {
                        page?.let(onCreate)
                        name = ""
                        open = false
                    },
                    enabled = enabled && page != null,
                )
            }
        }
    }
}
