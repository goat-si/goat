package si.goat.mobile.features.bots.tab

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import si.goat.mobile.R
import si.goat.mobile.features.bots.botRosterExcerpt
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.features.bots.RosterSections
import si.goat.mobile.features.threads.list.ThreadsInlineSearchRow

/** A roster this small is read faster than it is searched. */
internal const val BOT_SEARCH_MIN_BOTS = 2

/** The bots whose name or last line has [query] in it, as one list in the tab's order. Hidden bots are found too (BotSidebar.tsx visibleRows). */
internal fun botSearchSections(tab: RosterSections, query: String): RosterSections {
    val needle = query.trim()
    val found = (tab.pinned + tab.unpinned + tab.hidden)
        .filter { it.name.contains(needle, ignoreCase = true) || botRosterExcerpt(it.latestAnswer)?.contains(needle, ignoreCase = true) == true }
    return RosterSections(
        defaultPinnedIds = emptyList(), pinned = emptyList(), unpinned = found, visibleUnpinned = found,
        hiddenCount = 0, canPinMore = false, collapsible = false,
    )
}

/** What the header's search button does, or null while the roster is too small to search. An open search can always be closed. */
@Composable
internal fun botsSearchToggle(coreClient: GoatCoreClient, state: BotsTabState): (() -> Unit)? {
    val rosterClient = coreClient as? GoatBotRosterClient ?: return null
    val isLongEnough by remember(rosterClient) {
        rosterClient.botRoster.map { it.entries.size >= BOT_SEARCH_MIN_BOTS }.distinctUntilChanged()
    }.collectAsStateWithLifecycle(initialValue = rosterClient.botRoster.value.entries.size >= BOT_SEARCH_MIN_BOTS)
    return when {
        state.searchOpen -> state::cancelSearch
        isLongEnough -> state::openSearch
        else -> null
    }
}

/** The field under the header, the same one as in Threads. */
@Composable
internal fun BotsInlineSearchRow(state: BotsTabState) {
    val label = stringResource(R.string.b25_bots_search)
    ThreadsInlineSearchRow(
        query = state.query,
        onQueryChange = { state.query = it },
        onClear = { state.query = "" },
        onCancelSearch = state::cancelSearch,
        modifier = Modifier.semantics(mergeDescendants = true) { contentDescription = label },
        placeholder = label,
        clearLabel = stringResource(R.string.b25_bots_search_clear),
    )
}

@Composable
internal fun BotsNoMatches(modifier: Modifier = Modifier) {
    Text(stringResource(R.string.b25_bots_search_none), modifier, color = GoatTheme.colors.foregroundMuted, style = MaterialTheme.typography.bodyMedium)
}
