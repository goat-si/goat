package si.goat.mobile.features.notes

import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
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
        title = { Text("Unsaved note") },
        text = { Text("Save your edits on this phone before leaving, or discard them.") },
        confirmButton = {
            TextButton(onClick = onDiscard) { Text("Discard edits", color = colors.danger) }
        },
        dismissButton = {
            TextButton(onClick = onKeepEditing) { Text("Keep editing") }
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
        title = { Text("Discard saved edits?") },
        text = {
            Text("This removes this phone's draft. It does not delete a note already saved on the hub.")
        },
        confirmButton = {
            TextButton(onClick = onDiscard) { Text("Discard", color = colors.danger) }
        },
        dismissButton = {
            TextButton(onClick = onCancel) { Text("Cancel") }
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
        title = { Text("Delete note?") },
        text = { Text("“$title” will be removed from Notes on the hub.") },
        confirmButton = {
            TextButton(onClick = onDelete) { Text("Delete", color = colors.danger) }
        },
        dismissButton = {
            TextButton(onClick = onCancel) { Text("Cancel") }
        },
    )
}
