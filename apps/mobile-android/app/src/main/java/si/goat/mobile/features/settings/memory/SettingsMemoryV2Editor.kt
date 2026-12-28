package si.goat.mobile.features.settings.memory

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatSecondaryButton
import si.goat.mobile.designsystem.components.GoatSelectionContainer
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.localizedSettingsText

/** What a person can do in the open memory file. */
internal class MemoryEditorActions(
    val change: (String) -> Unit,
    val save: (allowShrink: Boolean) -> Unit,
    val dismissShrink: () -> Unit,
    val loadTheirs: () -> Unit,
    val keepMine: () -> Unit,
    val close: () -> Unit,
    val forget: () -> Unit,
)

@Composable
internal fun MemoryV2InlineEditor(draft: SettingsMemoryV2FileDraft, actions: MemoryEditorActions) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatRadius.InsetSection),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
    ) {
        Column(Modifier.fillMaxWidth().padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text(localizedSettingsText("Memory Editor"), style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted)
                    Text(draft.path, style = MaterialTheme.typography.titleMedium, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                IconButton(onClick = actions.close, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                    Icon(Icons.Rounded.Close, contentDescription = localizedSettingsText("Close editor"), tint = colors.foregroundMuted)
                }
            }
            OutlinedTextField(
                value = draft.content,
                onValueChange = actions.change,
                minLines = 6,
                maxLines = 16,
                textStyle = GoatTokens.MonoStyle,
                modifier = Modifier.fillMaxWidth(),
            )
            draft.error?.let { err ->
                Text(localizedSettingsText(err), style = MaterialTheme.typography.bodySmall, color = colors.danger)
            }
            draft.conflict?.let { MemoryConflictNotice(it, draft.saving, actions) }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End, verticalAlignment = Alignment.CenterVertically) {
                TextButton(onClick = actions.close, enabled = !draft.saving) {
                    Text(localizedSettingsText("Cancel"), color = colors.foregroundMuted)
                }
                Button(
                    onClick = { actions.save(false) },
                    enabled = draft.canSave,
                    colors = ButtonDefaults.buttonColors(containerColor = colors.foreground, contentColor = colors.screen),
                ) {
                    Text(localizedSettingsText(if (draft.saving) "Saving..." else "Save"))
                }
            }
            MemoryFileHistoryAndForget(draft, actions.forget)
        }
    }
    if (draft.confirmsShrink) {
        AlertDialog(
            onDismissRequest = actions.dismissShrink,
            title = { Text(stringResource(R.string.b25_mem_shrink_title)) },
            text = { Text(stringResource(R.string.b25_mem_shrink_body)) },
            confirmButton = {
                TextButton(onClick = { actions.save(true) }) { Text(stringResource(R.string.b25_mem_save_anyway), color = colors.danger) }
            },
            dismissButton = {
                TextButton(onClick = actions.dismissShrink) { Text(stringResource(R.string.b25_mem_keep_editing), color = colors.foreground) }
            },
            containerColor = colors.card,
        )
    }
}

@Composable
private fun MemoryConflictNotice(theirs: MemoryConflict, saving: Boolean, actions: MemoryEditorActions) {
    val colors = GoatTheme.colors
    var shown by rememberSaveable(theirs.revision) { mutableStateOf(false) }
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            stringResource(if (theirs.removed) R.string.b25_mem_conflict_removed else R.string.b25_mem_conflict_changed),
            modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            style = MaterialTheme.typography.bodyMedium,
            color = colors.foreground,
        )
        if (!theirs.removed) {
            GoatSecondaryButton(
                text = stringResource(if (shown) R.string.b25_mem_conflict_hide else R.string.b25_mem_conflict_show),
                onClick = { shown = !shown },
            )
            if (shown) {
                Surface(color = colors.groupedCard, shape = RoundedCornerShape(GoatRadius.Segment)) {
                    GoatSelectionContainer(Modifier.fillMaxWidth().heightIn(max = 180.dp).verticalScroll(rememberScrollState()).padding(10.dp)) {
                        Text(theirs.content, style = GoatTokens.MonoStyle, color = colors.foregroundMuted)
                    }
                }
            }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (!theirs.removed) {
                GoatSecondaryButton(text = stringResource(R.string.b25_mem_load_theirs), onClick = actions.loadTheirs, enabled = !saving)
            }
            GoatSecondaryButton(text = stringResource(R.string.b25_mem_keep_mine), onClick = actions.keepMine, enabled = !saving)
        }
    }
}
