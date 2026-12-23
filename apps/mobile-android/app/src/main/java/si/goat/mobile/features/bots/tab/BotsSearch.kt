package si.goat.mobile.features.bots.tab

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.RosterSections
import si.goat.mobile.features.threads.list.ThreadsInlineSearchRow

/** The bots whose name or last line has [query] in it, as one list. Hidden bots are found too (BotSidebar.tsx visibleRows). */
internal fun botSearchSections(entries: List<BotRosterEntry>, query: String): RosterSections {
    val needle = query.trim()
    val found = entries.filter { it.name.contains(needle, ignoreCase = true) || it.latestAnswer?.contains(needle, ignoreCase = true) == true }
    return RosterSections(
        defaultPinnedIds = emptyList(), pinned = emptyList(), unpinned = found, visibleUnpinned = found,
        hiddenCount = 0, canPinMore = false, collapsible = false,
    )
}

/** The search row the header opens: the Threads row with this tab's words. */
@Composable
internal fun BotsInlineSearchRow(state: BotsTabState) = ThreadsInlineSearchRow(
    query = state.query, onQueryChange = { state.query = it }, onClear = { state.query = "" }, onCancelSearch = state::cancelSearch,
    placeholder = stringResource(R.string.b25_bots_search), clearLabel = stringResource(R.string.b25_bots_search_clear),
)

@Composable
internal fun BotsNoMatches(modifier: Modifier = Modifier) {
    Text(stringResource(R.string.b25_bots_search_none), modifier, color = GoatTheme.colors.foregroundMuted, style = MaterialTheme.typography.bodyMedium)
}
