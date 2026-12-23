package si.goat.mobile.features.git

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/** Names the new GitHub repository of the thread's folder and publishes to it. */
@Composable
internal fun GitPublishDialog(
    uiState: GitPublishUiState,
    onRepository: (String) -> Unit,
    onPrivate: (Boolean) -> Unit,
    onPublish: () -> Unit,
    onOpen: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    val published = uiState.published
    AlertDialog(
        // Closing while the computer works would hide how it ended.
        onDismissRequest = { if (!uiState.isPublishing) onDismiss() },
        containerColor = colors.card,
        title = {
            Text(
                text = stringResource(if (published == null) R.string.b25_git_publish else R.string.b25_git_published),
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
            )
        },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                when {
                    published != null -> {
                        Note(published.repository)
                        if (!published.pushed) Note(stringResource(R.string.b25_git_published_no_commit))
                    }
                    uiState.isLoading -> Note(stringResource(R.string.b25_git_publish_checking))
                    uiState.account == null && uiState.error == null -> Note(stringResource(R.string.b25_git_publish_sign_in))
                    uiState.account != null -> PublishForm(uiState, uiState.account, onRepository, onPrivate)
                }
                uiState.error?.let {
                    Text(
                        text = it,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.danger,
                        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                    )
                }
            }
        },
        confirmButton = {
            if (published != null) {
                published.url?.let { url ->
                    TextButton(onClick = { onOpen(url) }) { Text(stringResource(R.string.b25_open_in_browser), color = colors.foreground) }
                }
            } else {
                TextButton(onClick = onPublish, enabled = uiState.canPublish) {
                    val label = when {
                        uiState.isPublishing -> R.string.b25_git_publishing
                        uiState.pending != null -> R.string.b25_git_publish_resume
                        else -> R.string.b25_git_publish_action
                    }
                    Text(stringResource(label), color = if (uiState.canPublish) colors.foreground else colors.foregroundTertiary)
                }
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss, enabled = !uiState.isPublishing) {
                Text(stringResource(R.string.fleet_close), color = colors.foregroundMuted)
            }
        },
    )
}

@Composable
private fun PublishForm(uiState: GitPublishUiState, account: String, onRepository: (String) -> Unit, onPrivate: (Boolean) -> Unit) {
    val colors = GoatTheme.colors
    val editable = !uiState.isPublishing && uiState.pending == null
    val label = stringResource(R.string.b25_git_publish_repository)
    Note(stringResource(R.string.b25_git_publish_account, account))
    GitSheetTextField(
        value = uiState.repository,
        onValueChange = onRepository,
        placeholder = "${account}/repository",
        accessibilityLabel = label,
        enabled = editable,
    )
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .toggleable(value = uiState.isPrivate, enabled = editable, role = Role.Switch, onValueChange = onPrivate),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Text(
            text = stringResource(R.string.b25_git_publish_private),
            style = MaterialTheme.typography.bodyLarge,
            color = colors.foreground,
            modifier = Modifier.weight(1f),
        )
        Switch(checked = uiState.isPrivate, onCheckedChange = null, enabled = editable)
    }
}

@Composable
private fun Note(text: String) = Text(text, style = MaterialTheme.typography.bodyMedium, color = GoatTheme.colors.foregroundMuted)
