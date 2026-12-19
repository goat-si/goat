package si.goat.mobile.features.cloudprojects

import androidx.compose.foundation.layout.heightIn
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.ui.theme.GoatTheme

/**
 * Mount at the navigation root. apps/mobile/src/Stack.tsx:548-562 and
 * apps/mobile/src/features/sharing/IncomingShareProvider.tsx:78-91,105-119.
 * The draft reads pendingShare directly while open and consumes it after saving.
 */
@Composable
fun IncomingShareHandoff(
    viewModel: CloudAndProjectsViewModel,
    draftOpen: Boolean,
    onNewTaskDraft: (IncomingShareDraft) -> Unit,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { viewModel.loadShares() }
    LaunchedEffect(viewModel, draftOpen, state.pendingShare?.id) {
        viewModel.handOffShare(draftOpen, onNewTaskDraft)
    }
    IncomingShareUnavailableAlert(
        visible = state.shareUnavailableAlert,
        onDismiss = viewModel::dismissShareUnavailable,
    )
    val message = state.shareImportError ?: return
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = viewModel::dismissShareError,
        containerColor = colors.card,
        title = {
            Text("Could not import shared content", color = colors.foreground, style = MaterialTheme.typography.titleMedium)
        },
        text = { Text(message, color = colors.foreground, style = MaterialTheme.typography.bodyMedium) },
        dismissButton = {
            TextButton(onClick = viewModel::dismissShareError, modifier = Modifier.heightIn(min = 48.dp)) {
                Text("Dismiss", color = colors.foregroundMuted, style = MaterialTheme.typography.labelMedium)
            }
        },
        confirmButton = {
            TextButton(onClick = viewModel::retryShareImport, modifier = Modifier.heightIn(min = 48.dp)) {
                Text("Retry", color = colors.foreground, style = MaterialTheme.typography.labelMedium)
            }
        },
    )
}

/**
 * Alert shown when a share vanishes from the inbox while a new-task draft is open (lane A9 hook).
 * RN truth: `apps/mobile/src/features/threads/NewTaskDraftScreen.tsx:516-525`.
 */
@Composable
fun IncomingShareUnavailableAlert(
    visible: Boolean,
    onDismiss: () -> Unit,
) {
    if (!visible) return
    val colors = GoatTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        title = {
            Text(
                IncomingShareModel.UNAVAILABLE_TITLE,
                color = colors.foreground,
                style = MaterialTheme.typography.titleMedium,
            )
        },
        text = {
            Text(
                IncomingShareModel.UNAVAILABLE_MESSAGE,
                color = colors.foreground,
                style = MaterialTheme.typography.bodyMedium,
            )
        },
        confirmButton = {
            TextButton(
                onClick = onDismiss,
                modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = "OK" },
            ) {
                Text("OK", color = colors.foreground, style = MaterialTheme.typography.labelMedium)
            }
        },
    )
}
