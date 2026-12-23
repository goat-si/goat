package si.goat.mobile.features.devtools.files

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatFeedbackBanner
import si.goat.mobile.designsystem.components.GoatHairline
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** The open text file as an editor, in place of the browser until it is saved or closed. */
@Composable
internal fun FileEditorPane(editing: FileEditState, editor: FileEditor, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    BackHandler(onBack = editor::requestClose)
    Column(modifier.fillMaxSize().background(colors.screen).statusBarsPadding().navigationBarsPadding().imePadding()) {
        Row(
            modifier = Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = editor::requestClose, enabled = !editing.isSaving) {
                Icon(Icons.Rounded.Close, contentDescription = stringResource(R.string.b25_files_close_editor), tint = colors.foreground)
            }
            Column(Modifier.weight(1f).padding(horizontal = 4.dp)) {
                Text(
                    text = editing.original.path.substringAfterLast('/'),
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.semantics { heading() },
                )
                if (editing.isDirty) {
                    Text(stringResource(R.string.b25_files_unsaved), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                }
            }
            if (editing.isSaving) {
                CircularProgressIndicator(color = colors.foreground, strokeWidth = 2.dp, modifier = Modifier.padding(end = 16.dp).size(20.dp))
            } else {
                TextButton(onClick = editor::save, enabled = editing.isDirty) {
                    Text(stringResource(R.string.b25_save), color = if (editing.isDirty) colors.foreground else colors.foregroundTertiary)
                }
            }
        }
        GoatHairline()
        editing.error?.let {
            GoatFeedbackBanner(message = it, isDanger = true, modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp))
        }
        val label = stringResource(R.string.b25_files_contents_of, editing.original.path)
        BasicTextField(
            value = editing.draft,
            onValueChange = editor::update,
            enabled = !editing.isSaving,
            textStyle = GoatTokens.MonoStyle.copy(color = colors.foreground),
            cursorBrush = SolidColor(colors.focus),
            keyboardOptions = KeyboardOptions(
                capitalization = KeyboardCapitalization.None,
                autoCorrectEnabled = false,
                keyboardType = KeyboardType.Text,
            ),
            modifier = Modifier.weight(1f).fillMaxWidth().semantics { contentDescription = label },
            decorationBox = { field -> Box(Modifier.padding(16.dp)) { field() } },
        )
    }
    if (editing.confirmsDiscard) {
        EditorQuestion(
            title = stringResource(R.string.b25_files_discard_title),
            message = stringResource(R.string.b25_files_discard_message),
            dismiss = stringResource(R.string.b25_files_keep_editing) to editor::keepEditing,
            confirm = stringResource(R.string.b25_files_discard) to editor::discard,
        )
    }
    editing.conflict?.let { ConflictQuestion(it, editor) }
}

@Composable
private fun ConflictQuestion(conflict: FileSaveConflict, editor: FileEditor) {
    val keep = stringResource(R.string.b25_files_keep_editing) to editor::keepEditing
    when {
        conflict is FileSaveConflict.Changed && conflict.latest != null -> EditorQuestion(
            title = stringResource(R.string.b25_files_changed_title),
            message = stringResource(R.string.b25_files_changed_message),
            dismiss = keep,
            confirm = stringResource(R.string.b25_files_overwrite) to editor::overwrite,
            other = stringResource(R.string.b25_files_use_latest) to editor::useLatest,
        )
        conflict is FileSaveConflict.Changed -> EditorQuestion(
            title = stringResource(R.string.b25_files_changed_title),
            message = stringResource(R.string.b25_files_changed_locked),
            dismiss = keep,
        )
        else -> EditorQuestion(
            title = stringResource(R.string.b25_files_deleted_title),
            message = stringResource(R.string.b25_files_deleted_message),
            dismiss = keep,
            confirm = stringResource(R.string.b25_files_create_again) to editor::overwrite,
        )
    }
}

@Composable
private fun EditorQuestion(
    title: String,
    message: String,
    dismiss: Pair<String, () -> Unit>,
    confirm: Pair<String, () -> Unit>? = null,
    other: Pair<String, () -> Unit>? = null,
) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = dismiss.second,
        containerColor = colors.card,
        title = { Text(title, style = MaterialTheme.typography.titleMedium, color = colors.foreground) },
        text = { Text(message, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted) },
        confirmButton = {
            // One column, so three long translated labels never squeeze each other.
            Column(horizontalAlignment = Alignment.End) {
                other?.let { (label, action) -> TextButton(onClick = action) { Text(label, color = colors.foreground) } }
                confirm?.let { (label, action) -> TextButton(onClick = action) { Text(label, color = colors.danger) } }
                TextButton(onClick = dismiss.second) { Text(dismiss.first, color = colors.foregroundMuted) }
            }
        },
    )
}
