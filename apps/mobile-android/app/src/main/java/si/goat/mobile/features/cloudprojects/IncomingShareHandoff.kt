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
