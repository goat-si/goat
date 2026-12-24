package si.goat.mobile.features.prs.list

import androidx.compose.ui.res.stringResource
import si.goat.mobile.R

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ExpandLess
import androidx.compose.material.icons.rounded.ExpandMore
import androidx.compose.material.icons.rounded.Warning
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.prs.data.PullRequestAction
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.l10n.appCopy

internal data class SavedViewNameDialogState(
    val editing: PullRequestSavedView?,
    val initialValue: String,
)

internal data class PendingRowStateAction(
    val item: EnvironmentPullRequestListEntry,
    val action: PullRequestAction,
    val label: String,
)

/** Expandable partial-error row (`PullRequestsScreen.tsx:62-84`). */
@Composable
internal fun PullRequestListErrorsBanner(messages: List<String>) {
    val tr = appCopy()
    var expanded by remember { mutableStateOf(false) }
    val title = if (messages.size == 1) tr("1 error loading pull requests") else tr("${messages.size} errors loading pull requests")
    val colors = GoatTheme.colors
    val toggleVerb = stringResource(if (expanded) R.string.settings_suite_hide else R.string.settings_suite_show)
    val stateDesc = stringResource(if (expanded) R.string.settings_suite_expanded else R.string.settings_suite_collapsed)
    Surface(
        color = colors.card,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 6.dp),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .semantics(mergeDescendants = true) {
                        contentDescription = "$title. $toggleVerb"
                        stateDescription = stateDesc
                    }
                    .clickable(role = Role.Button) { expanded = !expanded }
                    .padding(horizontal = 16.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Icon(
                    imageVector = Icons.Rounded.Warning,
                    contentDescription = null,
                    tint = colors.warning,
                    modifier = Modifier.size(18.dp),
                )
                Text(
                    text = title,
                    style = MaterialTheme.typography.labelLarge,
                    color = colors.foreground,
                    modifier = Modifier.weight(1f),
                )
                Icon(
                    imageVector = if (expanded) Icons.Rounded.ExpandLess else Icons.Rounded.ExpandMore,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(18.dp),
                )
            }
            if (expanded) {
                Text(
                    text = messages.joinToString("\n") { tr.message(it) },
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    modifier = Modifier.padding(start = 16.dp, end = 16.dp, bottom = 12.dp),
                )
            }
        }
    }
}

/** Pagination footer matching `PullRequestsScreen.tsx:373-399`. */
@Composable
internal fun PullRequestListPaginationFooter(
    loadingMore: Boolean,
    loadMoreError: String?,
    hasMore: Boolean,
    onLoadMore: (retry: Boolean) -> Unit,
) {
    val tr = appCopy()
    Column(
        modifier = Modifier.fillMaxWidth().padding(horizontal = 24.dp, vertical = 16.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        when {
            loadingMore -> {
                CircularProgressIndicator(
                    color = GoatTheme.colors.foreground,
                    strokeWidth = 2.dp,
                    modifier = Modifier
                        .size(22.dp)
                        .semantics { contentDescription = tr("Loading more pull requests") },
                )
            }
            loadMoreError != null -> {
                Text(
                    text = tr.message(loadMoreError),
                    style = MaterialTheme.typography.bodySmall,
                    color = GoatTheme.colors.foregroundMuted,
                )
                TextButton(
                    onClick = { onLoadMore(true) },
                    modifier = Modifier.semantics { contentDescription = tr("Retry loading more pull requests") },
                ) {
                    Text(stringResource(R.string.action_try_again), style = MaterialTheme.typography.labelLarge, color = GoatTheme.colors.foreground)
                }
            }
            hasMore -> {
                TextButton(
                    onClick = { onLoadMore(false) },
                    modifier = Modifier.semantics { contentDescription = tr("Load more pull requests") },
                ) {
                    Text(stringResource(R.string.threads_load_more), style = MaterialTheme.typography.labelLarge, color = GoatTheme.colors.foreground)
                }
            }
        }
    }
}

internal fun copyPullRequestUrl(context: Context, url: String) {
    val manager = context.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return
    manager.setPrimaryClip(ClipData.newPlainText("Pull request link", url))
}

internal fun sharePullRequestUrl(context: Context, url: String, title: String) {
    val send = Intent(Intent.ACTION_SEND).apply {
        type = "text/plain"
        putExtra(Intent.EXTRA_SUBJECT, title)
        putExtra(Intent.EXTRA_TEXT, url)
    }
    val chooser = Intent.createChooser(send, title).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    runCatching { context.startActivity(chooser) }
}

internal fun openExternalPullRequestUrl(context: Context, url: String) {
    val uri = runCatching { Uri.parse(url) }.getOrNull() ?: return
    val intent = Intent(Intent.ACTION_VIEW, uri).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    runCatching { context.startActivity(intent) }
}
