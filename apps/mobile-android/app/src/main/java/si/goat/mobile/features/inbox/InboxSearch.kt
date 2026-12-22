package si.goat.mobile.features.inbox

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatInboxActionCard
import si.goat.mobile.designsystem.components.GoatInboxNoMatches
import si.goat.mobile.designsystem.components.GoatWorkspaceSearchField
import si.goat.mobile.designsystem.theme.GoatTheme

/** True when [query] is in the thread's title, the request's text or the machine's name. A blank query matches all. */
internal fun inboxMatchesSearch(item: InboxQueueItem, query: String): Boolean {
    val needle = query.trim()
    if (needle.isEmpty()) return true
    val fields = listOf(item.threadTitle, item.title, item.detail, item.approvalReason, item.machineLabel) + item.questions.map { it.text }
    return fields.any { it?.contains(needle, ignoreCase = true) == true }
}

@Composable
internal fun InboxSearchField(query: String, onQueryChange: (String) -> Unit) {
    GoatWorkspaceSearchField(
        query = query,
        placeholder = stringResource(R.string.inbox_search_placeholder),
        clearContentDescription = stringResource(R.string.inbox_search_clear),
        onQueryChange = onQueryChange,
        onClear = { onQueryChange("") },
    )
}

/** The empty result of the filters, which names the search when one is typed. */
@Composable
internal fun InboxNoMatches(searching: Boolean) {
    if (!searching) return GoatInboxNoMatches()
    GoatInboxActionCard {
        Text(stringResource(R.string.inbox_queue_no_match), style = MaterialTheme.typography.titleMedium, color = GoatTheme.colors.foreground)
        Text(stringResource(R.string.inbox_search_no_match_detail), style = MaterialTheme.typography.bodyMedium, color = GoatTheme.colors.foregroundMuted)
    }
}
