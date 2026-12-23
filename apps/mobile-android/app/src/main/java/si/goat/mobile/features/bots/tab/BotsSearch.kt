package si.goat.mobile.features.bots.tab

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatWorkspaceSearchField
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.RosterSections

/** A roster this small is read faster than it is searched. */
internal const val BOT_SEARCH_MIN_BOTS = 2

/** The bots whose name or last line has [query] in it, as one list. Hidden bots are found too (BotSidebar.tsx visibleRows). */
internal fun botSearchSections(entries: List<BotRosterEntry>, query: String): RosterSections {
    val needle = query.trim()
    val found = entries.filter { it.name.contains(needle, ignoreCase = true) || it.latestAnswer?.contains(needle, ignoreCase = true) == true }
    return RosterSections(
        defaultPinnedIds = emptyList(), pinned = emptyList(), unpinned = found, visibleUnpinned = found,
        hiddenCount = 0, canPinMore = false, collapsible = false,
    )
}

@Composable
internal fun BotsSearchField(query: String, onQueryChange: (String) -> Unit, modifier: Modifier = Modifier) {
    val label = stringResource(R.string.b25_bots_search)
    GoatWorkspaceSearchField(
        query = query,
        placeholder = label,
        clearContentDescription = stringResource(R.string.b25_bots_search_clear),
        onQueryChange = onQueryChange,
        onClear = { onQueryChange("") },
        modifier = modifier.semantics(mergeDescendants = true) { contentDescription = label },
    )
}

@Composable
internal fun BotsNoMatches(modifier: Modifier = Modifier) {
    Text(stringResource(R.string.b25_bots_search_none), modifier, color = GoatTheme.colors.foregroundMuted, style = MaterialTheme.typography.bodyMedium)
}
