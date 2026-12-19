package si.goat.mobile.features.artifacts

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.Schedule
import androidx.compose.material.icons.rounded.Star
import androidx.compose.material.icons.rounded.Wifi
import androidx.compose.material.icons.rounded.WifiOff
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.ArtifactRecord
import si.goat.mobile.core.GoatRichContentHost
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * Embedded Artifacts list browser mirroring RN `ArtifactsBrowser` (ArtifactsBrowser.tsx:194-820) for
 * mounting inside Library's scrolling Artifacts segment (renders as a non-scrolling [Column]).
 */
@Composable
fun ArtifactsBrowser(
    host: GoatRichContentHost,
    environmentId: String,
    machineLabel: String,
    connected: Boolean,
    connecting: Boolean,
    searchQuery: String,
    refreshKey: Int,
    onOpenArtifact: (ArtifactRecord) -> Unit,
    modifier: Modifier = Modifier,
    onOpenActions: ((ArtifactRecord) -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    val cacheState = rememberArtifactCache(host, environmentId)

    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        when (cacheState) {
            ArtifactCacheState.Denied -> {
                Text(
                    text = stringResource(R.string.artifacts_load_failed),
                    style = MaterialTheme.typography.bodyMedium,
                    color = colors.foregroundMuted,
                )
            }
            ArtifactCacheState.Loading -> {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(vertical = 20.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    CircularProgressIndicator(
                        color = colors.foreground,
                        strokeWidth = 2.dp,
                        modifier = Modifier.size(24.dp),
                    )
                }
            }
            is ArtifactCacheState.Ready -> {
                ScopedArtifactsList(
                    host = host,
                    environmentId = environmentId,
                    machineLabel = machineLabel,
                    connected = connected,
                    connecting = connecting,
                    searchQuery = searchQuery,
                    refreshKey = refreshKey,
                    cache = cacheState.cache,
                    onOpenArtifact = onOpenArtifact,
                    onOpenActions = onOpenActions,
                )
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ScopedArtifactsList(
    host: GoatRichContentHost,
    environmentId: String,
    machineLabel: String,
    connected: Boolean,
    connecting: Boolean,
    searchQuery: String,
    refreshKey: Int,
    cache: ArtifactCache,
    onOpenArtifact: (ArtifactRecord) -> Unit,
    onOpenActions: ((ArtifactRecord) -> Unit)?,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val strings = remember(context) { ResourcesArtifactStrings(context.resources) }
    val scope = rememberCoroutineScope()
    val controller = remember(host, environmentId, cache, strings) {
        ArtifactsController(
            host = host,
            environmentId = environmentId,
            cache = cache,
            scope = scope,
            strings = strings,
            hasInitialArtifact = false,
        )
    }

    DisposableEffect(controller) {
        onDispose { controller.dispose() }
    }

    LaunchedEffect(controller, connected, refreshKey) {
        controller.refreshList(connected = connected)
    }

    val state by controller.uiState.collectAsState()
    val list = state.list

    when {
        list is ArtifactListState.Loading -> {
            ArtifactStatusCard(text = stringResource(R.string.artifacts_loading))
        }
        list is ArtifactListState.Error && !connected && connecting -> {
            ArtifactStatusCard(text = stringResource(R.string.artifacts_waiting_for_connection))
        }
        list is ArtifactListState.Error -> {
            Surface(
                shape = RoundedCornerShape(GoatTokens.ExpandedCardRadius),
                color = colors.card,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(
                    modifier = Modifier.padding(20.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    Text(
                        text = if (connected) {
                            stringResource(R.string.artifacts_load_failed)
                        } else {
                            stringResource(R.string.artifacts_connect_to_browse, machineLabel)
                        },
                        style = MaterialTheme.typography.titleMedium,
                        color = colors.foreground,
                    )
                    Text(
                        text = when {
                            list.message.isNotEmpty() -> list.message
                            connected -> stringResource(R.string.artifacts_try_again_moment)
                            else -> stringResource(R.string.artifacts_offline_hint)
                        },
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                    )
                    if (connected) {
                        val retryLoadingA11y = stringResource(R.string.artifacts_retry_loading_a11y)
                        Button(
                            onClick = { controller.loadList(connected = true) },
                            shape = RoundedCornerShape(999.dp),
                            colors = ButtonDefaults.buttonColors(
                                containerColor = colors.primary,
                                contentColor = colors.onPrimary,
                            ),
                            modifier = Modifier
                                .heightIn(min = GoatTokens.MinTouchTarget)
                                .semantics { contentDescription = retryLoadingA11y },
                        ) {
                            Text(text = stringResource(R.string.action_retry), style = MaterialTheme.typography.labelLarge)
                        }
                    }
                }
            }
        }
        list is ArtifactListState.Ready -> {
            val groups = remember(list.records, state.pinnedIds, searchQuery, state.kindFilter) {
                groupArtifacts(
                    records = list.records,
                    pinnedIds = state.pinnedIds,
                    query = searchQuery,
                    kind = state.kindFilter,
                )
            }

            Column(
                modifier = Modifier.fillMaxWidth(),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                ArtifactSourceBadge(source = list.source)

                FlowRow(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    for ((value, labelRes) in ARTIFACT_KIND_FILTERS) {
                        val isSelected = state.kindFilter == value
                        ArtifactKindChip(
                            label = stringResource(labelRes),
                            selected = isSelected,
                            onClick = { controller.setKindFilter(value) },
                        )
                    }
                }

                if (groups.pinned.isEmpty() && groups.recent.isEmpty()) {
                    Surface(
                        shape = RoundedCornerShape(GoatTokens.ExpandedCardRadius),
                        color = colors.card,
                        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Column(
                            modifier = Modifier.padding(20.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Text(
                                text = if (searchQuery.trim().isNotEmpty() || state.kindFilter != "all") {
                                    stringResource(R.string.artifacts_empty_matching)
                                } else {
                                    stringResource(R.string.artifacts_empty)
                                },
                                style = MaterialTheme.typography.titleMedium,
                                color = colors.foreground,
                            )
                            Text(
                                text = stringResource(R.string.artifacts_empty_detail, machineLabel),
                                style = MaterialTheme.typography.bodyMedium,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                }

                if (groups.pinned.isNotEmpty()) {
                    ArtifactGroupSection(
                        title = stringResource(R.string.threads_pinned),
                        records = groups.pinned,
                        source = list.source,
                        strings = strings,
                        onOpenArtifact = onOpenArtifact,
                        onOpenActions = onOpenActions,
                    )
                }

                if (groups.recent.isNotEmpty()) {
                    ArtifactGroupSection(
                        title = stringResource(R.string.artifacts_section_recent),
                        records = groups.recent,
                        source = list.source,
                        strings = strings,
                        onOpenArtifact = onOpenArtifact,
                        onOpenActions = onOpenActions,
                    )
                }
            }
        }
    }
}

@Composable
private fun ArtifactStatusCard(text: String) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatTokens.ExpandedCardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier.padding(20.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            CircularProgressIndicator(
                color = colors.foreground,
                strokeWidth = 2.dp,
                modifier = Modifier.size(18.dp),
            )
            Text(
                text = text,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foregroundMuted,
            )
        }
    }
}

@Composable
private fun ArtifactKindChip(
    label: String,
    selected: Boolean,
    onClick: () -> Unit,
) {
    val colors = GoatTheme.colors
    Box(
        modifier = Modifier
            .heightIn(min = GoatTokens.MinTouchTarget)
            .semantics { this.selected = selected }
            .clickable(role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Surface(
            shape = RoundedCornerShape(999.dp),
            color = if (selected) colors.primary else colors.card,
            border = if (selected) null else BorderStroke(GoatTokens.BorderWidth, colors.border),
        ) {
            Text(
                text = label,
                style = MaterialTheme.typography.bodyMedium,
                color = if (selected) colors.onPrimary else colors.foreground,
                maxLines = 1,
                modifier = Modifier.padding(horizontal = 14.dp, vertical = 8.dp),
            )
        }
    }
}

@Composable
private fun ArtifactGroupSection(
    title: String,
    records: List<ArtifactRecord>,
    source: ArtifactSource,
    strings: ArtifactStrings,
    onOpenArtifact: (ArtifactRecord) -> Unit,
    onOpenActions: ((ArtifactRecord) -> Unit)?,
) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            text = title,
            style = MaterialTheme.typography.labelLarge,
            color = colors.foregroundMuted,
        )
        for (record in records) {
            ArtifactRow(
                record = record,
                source = source,
                strings = strings,
                onOpen = { onOpenArtifact(record) },
                onActions = onOpenActions?.let { handler -> { handler(record) } },
            )
        }
    }
}

@Composable
private fun ArtifactRow(
    record: ArtifactRecord,
    source: ArtifactSource,
    strings: ArtifactStrings,
    onOpen: () -> Unit,
    onActions: (() -> Unit)?,
) {
    val colors = GoatTheme.colors
    val openA11y = stringResource(R.string.action_open_named, record.title)
    Surface(
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Row(
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = GoatTokens.MinTouchTarget)
                    .semantics { contentDescription = openA11y }
                    .clickable(role = Role.Button, onClick = onOpen)
                    .padding(horizontal = 14.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Box(
                    modifier = Modifier
                        .size(40.dp)
                        .clip(RoundedCornerShape(12.dp))
                        .background(colors.groupedCard),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = artifactIcon(record.kind),
                        contentDescription = null,
                        tint = colors.foreground,
                        modifier = Modifier.size(18.dp),
                    )
                }
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Text(
                        text = record.title,
                        style = MaterialTheme.typography.titleMedium,
                        color = colors.foreground,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                    Text(
                        text = artifactRowSubtitle(record, source, strings),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                if (record.starred) {
                    Icon(
                        imageVector = Icons.Rounded.Star,
                        contentDescription = stringResource(R.string.artifacts_starred),
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(16.dp),
                    )
                }
                Icon(
                    imageVector = Icons.Rounded.ChevronRight,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(18.dp),
                )
            }
            if (onActions != null) {
                IconButton(
                    onClick = onActions,
                    modifier = Modifier.size(GoatTokens.MinTouchTarget),
                ) {
                    Icon(
                        imageVector = Icons.Rounded.MoreHoriz,
                        contentDescription = stringResource(R.string.action_more_options),
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(20.dp),
                    )
                }
            }
        }
    }
}

/** RN `SourceBadge` (ArtifactsBrowser.tsx:118-138). */
@Composable
internal fun ArtifactSourceBadge(
    source: ArtifactSource,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val strings = remember(context) { ResourcesArtifactStrings(context.resources) }
    val label = remember(source, strings) { artifactSourceBadgeLabel(source, strings) }
    val icon = when (source) {
        ArtifactSource.Live -> Icons.Rounded.Wifi
        is ArtifactSource.Cached -> Icons.Rounded.Schedule
        ArtifactSource.Unavailable -> Icons.Rounded.WifiOff
    }
    Surface(
        shape = RoundedCornerShape(999.dp),
        color = colors.groupedCard,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.semantics { contentDescription = label },
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(12.dp),
            )
            Text(
                text = label,
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
    }
}

/** RN `ArtifactSourceText` (ArtifactsBrowser.tsx:152-168): language pill, line numbers, selectable mono text. */
@Composable
internal fun ArtifactSourceText(
    text: String,
    kind: String,
    title: String,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val context = LocalContext.current
    val strings = remember(context) { ResourcesArtifactStrings(context.resources) }
    val language = remember(kind, title) { artifactLanguage(kind, title) }
    val badgeLabel = remember(language, kind, strings) { if (language == kind) kindLabel(kind, strings) else language }
    val lineNumbers = remember(text) { artifactLineNumbers(text) }

    Column(
        modifier = modifier.fillMaxWidth(),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Surface(
            shape = RoundedCornerShape(999.dp),
            color = colors.groupedCard,
        ) {
            Text(
                text = badgeLabel,
                style = MaterialTheme.typography.labelMedium,
                color = colors.foregroundMuted,
                modifier = Modifier.padding(horizontal = 12.dp, vertical = 4.dp),
            )
        }
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(16.dp),
        ) {
            Text(
                text = lineNumbers,
                style = GoatTokens.MonoStyle,
                color = colors.foregroundMuted,
                modifier = Modifier.clearAndSetSemantics {},
            )
            SelectionContainer {
                Text(
                    text = text,
                    style = GoatTokens.MonoStyle,
                    color = colors.foreground,
                )
            }
        }
    }
}
