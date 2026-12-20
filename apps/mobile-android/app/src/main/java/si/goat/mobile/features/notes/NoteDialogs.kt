package si.goat.mobile.features.notes

import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.core.NoteDocumentItem
import si.goat.mobile.core.NoteOutboxRow
import si.goat.mobile.ui.theme.GoatTheme

@Composable
internal fun NoteScreenDialogs(
    showUnsavedDialog: Boolean,
    showDiscardDialog: Boolean,
    showDeleteDialog: Boolean,
    row: NoteOutboxRow?,
    note: NoteDocumentItem?,
    onDismissUnsaved: () -> Unit,
    onDiscardUnsaved: () -> Unit,
    onDismissDiscardDraft: () -> Unit,
    onConfirmDiscardDraft: (Long) -> Unit,
    onDismissDelete: () -> Unit,
    onConfirmDelete: (NoteDocumentItem) -> Unit,
) {
    if (showUnsavedDialog) {
        NoteUnsavedDialog(
            onKeepEditing = onDismissUnsaved,
            onDiscard = onDiscardUnsaved,
        )
    }
    if (showDiscardDialog && row != null) {
        val targetVersion = row.localUpdatedAt
        NoteDiscardDraftDialog(
            onCancel = onDismissDiscardDraft,
            onDiscard = { onConfirmDiscardDraft(targetVersion) },
        )
    }
    if (showDeleteDialog && note != null) {
        NoteDeleteDialog(
            title = note.title,
            onCancel = onDismissDelete,
            onDelete = { onConfirmDelete(note) },
        )
    }
}

@Composable
internal fun NoteUnsavedDialog(
    onKeepEditing: () -> Unit,
    onDiscard: () -> Unit,
) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onKeepEditing,
        title = { Text(stringResource(R.string.a8_notes_unsaved_title)) },
        text = { Text(stringResource(R.string.a8_notes_unsaved_message)) },
        confirmButton = {
            TextButton(onClick = onDiscard) {
                Text(stringResource(R.string.a8_notes_discard_edits), color = colors.danger)
            }
        },
        dismissButton = {
            TextButton(onClick = onKeepEditing) { Text(stringResource(R.string.a8_notes_keep_editing)) }
        },
    )
}

@Composable
internal fun NoteDiscardDraftDialog(
    onCancel: () -> Unit,
    onDiscard: () -> Unit,
) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onCancel,
        title = { Text(stringResource(R.string.a8_notes_discard_saved_edits_title)) },
        text = { Text(stringResource(R.string.a8_notes_discard_saved_edits_message)) },
        confirmButton = {
            TextButton(onClick = onDiscard) {
                Text(stringResource(R.string.a8_notes_discard), color = colors.danger)
            }
        },
        dismissButton = {
            TextButton(onClick = onCancel) { Text(stringResource(R.string.a8_notes_cancel)) }
        },
    )
}

@Composable
internal fun NoteDeleteDialog(
    title: String,
    onCancel: () -> Unit,
    onDelete: () -> Unit,
) {
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onCancel,
        title = { Text(stringResource(R.string.a8_notes_delete_note_title)) },
        text = { Text(stringResource(R.string.a8_notes_delete_note_message, title)) },
        confirmButton = {
            TextButton(onClick = onDelete) {
                Text(stringResource(R.string.a8_notes_delete), color = colors.danger)
            }
        },
        dismissButton = {
            TextButton(onClick = onCancel) { Text(stringResource(R.string.a8_notes_cancel)) }
        },
    )
}
