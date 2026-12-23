package si.goat.mobile.features.settings.memory

import androidx.compose.foundation.BorderStroke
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
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.settings.SettingsMemoryItem
import si.goat.mobile.features.settings.localizedSettingsText

/** The kind of page, by its folder; the overview groups and filters by it. */
internal val SettingsMemoryItem.groupLabel: String
    get() = SettingsMemoryV2Parsers.groupLabelForPath(path.ifBlank { id })

/** Whose pages (every one, the shared ones, one bot's) and which kind of page the overview lists. An empty [kind] is all. */
@Composable
internal fun MemoryOverviewFilters(
    bots: List<Pair<String, String>>,
    kinds: List<String>,
    scope: String,
    kind: String,
    onScope: (String) -> Unit,
    onKind: (String) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        MemoryFilterChips(
            choices = listOf(
                MemoryScopes.ALL to localizedSettingsText("All"),
                MemoryScopes.SHARED to stringResource(R.string.b25_mem_scope_shared),
            ) + bots.map { (id, name) -> MemoryScopes.ofBot(id) to stringResource(R.string.b25_mem_scope_bot, name) },
            selected = scope,
            onSelect = onScope,
        )
        if (kinds.size > 1) {
            MemoryFilterChips(
                choices = listOf("" to stringResource(R.string.b25_mem_kind_all)) + kinds.map { it to localizedSettingsText(it) },
                selected = kind,
                onSelect = onKind,
            )
        }
    }
}

@Composable
internal fun MemoryV2OverviewSearchRow(
    query: String,
    searching: Boolean,
    fileCount: Int,
    onQueryChange: (String) -> Unit,
    onSearch: () -> Unit,
    onRefresh: () -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatRadius.InsetSection),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
    ) {
        Column(Modifier.fillMaxWidth().padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.SpaceBetween) {
                Text(
                    text = localizedSettingsText(if (fileCount == 1) "1 memory file" else "$fileCount memory files"),
                    style = MaterialTheme.typography.titleSmall,
                    color = colors.foreground,
                )
                IconButton(onClick = onRefresh, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                    Icon(Icons.Rounded.Refresh, contentDescription = localizedSettingsText("Refresh memory"), tint = colors.foregroundMuted)
                }
            }
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                OutlinedTextField(
                    value = query,
                    onValueChange = onQueryChange,
                    placeholder = { Text(localizedSettingsText("Search memory...")) },
                    singleLine = true,
                    modifier = Modifier.weight(1f),
                )
                OutlinedButton(
                    onClick = onSearch,
                    enabled = !searching && query.isNotBlank(),
                    modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                ) {
                    Icon(Icons.Rounded.Search, contentDescription = localizedSettingsText("Search memory"), modifier = Modifier.size(18.dp))
                }
            }
        }
    }
}

@Composable
internal fun MemoryV2FileGroupCard(
    title: String,
    items: List<SettingsMemoryItem>,
    disableForget: Boolean,
    onEdit: (SettingsMemoryItem) -> Unit,
    onForget: (SettingsMemoryItem) -> Unit,
) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(localizedSettingsText(title), style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted, modifier = Modifier.padding(horizontal = 4.dp))
        Surface(
            shape = RoundedCornerShape(GoatRadius.InsetSection),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        ) {
            Column {
                items.forEachIndexed { index, item ->
                    if (index > 0) HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = 56.dp)
                            .clickable { onEdit(item) }
                            .padding(start = 14.dp, end = 6.dp, top = 10.dp, bottom = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Icon(Icons.Outlined.Description, contentDescription = null, tint = colors.foregroundMuted, modifier = Modifier.size(18.dp))
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(item.text, style = MaterialTheme.typography.bodyLarge, color = colors.foreground, maxLines = 2, overflow = TextOverflow.Ellipsis)
                            val pathLabel = item.path.ifBlank { item.id }
                            if (pathLabel != item.text) {
                                Text(pathLabel, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            }
                        }
                        IconButton(onClick = { onEdit(item) }, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                            Icon(Icons.Outlined.Edit, contentDescription = stringResource(R.string.b23_mem_edit_file, item.path.ifBlank { item.id }), tint = colors.foregroundMuted)
                        }
                        IconButton(
                            onClick = { onForget(item) },
                            enabled = !item.forgetPending && !disableForget,
                            modifier = Modifier.size(GoatTokens.MinTouchTarget),
                        ) {
                            Icon(Icons.Outlined.DeleteOutline, contentDescription = localizedSettingsText("Forget ${item.path.ifBlank { item.id }}"), tint = colors.danger)
                        }
                    }
                }
            }
        }
    }
}
