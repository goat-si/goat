package si.goat.mobile.features.settings.memory

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.Edit
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatLayout
import si.goat.mobile.designsystem.theme.GoatRadius
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.designsystem.theme.GoatType
import si.goat.mobile.features.settings.SettingsConfirmation
import si.goat.mobile.features.settings.SettingsEnvironment
import si.goat.mobile.features.settings.SettingsMemoryItem
import si.goat.mobile.features.settings.SettingsRoute
import si.goat.mobile.features.settings.localizedSettingsText
import si.goat.mobile.features.settings.snapshotFor
import si.goat.mobile.features.settings.SettingsSuiteSnapshot
import si.goat.mobile.features.settings.SettingsSuiteViewModel
import si.goat.mobile.features.settings.pages.SettingsControlIds
import si.goat.mobile.features.settings.pages.SettingsMutation
import si.goat.mobile.features.settings.pages.SettingsSwitch

/**
 * Full RN-parity Settings > Memory V2 screen (`S4-02`, mirroring
 * `apps/mobile/src/features/settings/MemoryV2Screen.tsx` & `SettingsMemoryRouteScreen.tsx`):
 * Machine chooser, segmented `Overview | History | Configure`, Search, inline File Editor
 * (`memory_read_file` / `memory_write_file` with `baseRevision`), Forget with queued Undo,
 * History runs (`memory_list_history_runs`), and Configure controls.
 */
@Composable
internal fun SettingsMemoryV2Screen(
    viewModel: SettingsSuiteViewModel,
    routeEnvironmentId: String?,
    modifier: Modifier = Modifier,
) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val snapshot = state.snapshotFor(SettingsRoute.MEMORY) ?: return
    val colors = GoatTheme.colors
    val activeEnvId = state.memoryV2EnvironmentId
        ?: routeEnvironmentId
        ?: snapshot.environments.firstOrNull { it.connected }?.id
    val activeEnv = snapshot.environments.firstOrNull { it.id == activeEnvId }

    LaunchedEffect(activeEnvId, activeEnv?.connected) {
        if (activeEnvId != null && activeEnv?.connected == true) {
            viewModel.loadMemoryFiles(activeEnvId)
        }
    }

    LaunchedEffect(activeEnvId, state.memoryV2Tab, state.memoryV2HistoryFilter) {
        if (activeEnvId != null && activeEnv?.connected == true && state.memoryV2Tab == SettingsMemoryV2Tab.HISTORY) {
            viewModel.loadMemoryHistory(activeEnvId, state.memoryV2HistoryFilter)
        }
    }

    var searchQuery by remember(activeEnvId) { mutableStateOf("") }
    val memoryStatuses by SettingsMemoryStatusStore.statuses.collectAsStateWithLifecycle()

    LazyColumn(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen),
        contentPadding = PaddingValues(horizontal = 20.dp, vertical = 14.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        // Machine chooser strip (always available when >= 1 machine is paired)
        if (snapshot.environments.isNotEmpty()) {
            item(key = "machine-chooser") {
                MemoryMachineChooser(
                    environments = snapshot.environments,
                    selectedId = activeEnvId,
                    onSelect = { envId -> viewModel.selectMemoryV2Environment(envId) },
                )
            }
        }

        // Interrupted undo recovery notice
        state.interruptedMemoryUndo?.let { notice ->
            item(key = "interrupted-undo") {
                Surface(
                    shape = RoundedCornerShape(GoatRadius.InsetSection),
                    color = colors.card,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                ) {
                    Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(localizedSettingsText(SettingsMemoryPresentation.INTERRUPTED_TITLE), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                        Text(localizedSettingsText(SettingsMemoryPresentation.interruptedMessage(notice)), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                        TextButton(onClick = { viewModel.apply(SettingsMutation.Act(SettingsMemoryPresentation.DISMISS_INTERRUPTED_ID)) }) {
                            Text(localizedSettingsText(SettingsMemoryPresentation.DISMISS_LABEL), color = colors.foreground)
                        }
                    }
                }
            }
        }

        // Active undo banner
        val undo = state.memoryUndo
        if (undo != null && (activeEnvId == null || undo.environmentId == activeEnvId)) {
            item(key = "active-undo") {
                Surface(
                    shape = RoundedCornerShape(GoatRadius.InsetSection),
                    color = colors.card,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                ) {
                    Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(localizedSettingsText(SettingsMemoryPresentation.undoBannerTitle(undo)), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                        if (undo.failed) {
                            Text(localizedSettingsText(SettingsMemoryPresentation.RESTORE_FAILED_LINE), style = MaterialTheme.typography.bodySmall, color = colors.danger)
                        }
                        SettingsMemoryPresentation.undoFooter(undo)?.let { footer ->
                            Text(localizedSettingsText(footer), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                        }
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            OutlinedButton(
                                onClick = { viewModel.apply(SettingsMutation.Act(SettingsMemoryPresentation.UNDO_ACTION_ID)) },
                                modifier = Modifier.heightIn(min = GoatTokens.MinTouchTarget),
                            ) {
                                Text(localizedSettingsText(SettingsMemoryPresentation.undoPrimaryLabel(undo)), color = colors.foreground)
                            }
                            if (undo.queued && undo.failed) {
                                TextButton(onClick = { viewModel.apply(SettingsMutation.Act(SettingsMemoryPresentation.UNDO_CANCEL_ID)) }) {
                                    Text(localizedSettingsText(SettingsMemoryPresentation.CANCEL_LABEL), color = colors.foregroundMuted)
                                }
                            }
                        }
                    }
                }
            }
        }

        if (activeEnvId == null || activeEnv == null) {
            item(key = "no-machine") {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        localizedSettingsText("Choose the environment whose memory you want to manage."),
                        style = MaterialTheme.typography.titleMedium,
                        color = colors.foreground,
                    )
                    Text(
                        localizedSettingsText("Missing an environment? Connect it or update its server to use Memory."),
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.foregroundMuted,
                    )
                }
            }
            return@LazyColumn
        }

        if (!activeEnv.connected) {
            item(key = "offline-machine") {
                Surface(
                    shape = RoundedCornerShape(GoatRadius.InsetSection),
                    color = colors.card,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                ) {
                    Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        Text(localizedSettingsText("Reconnect this environment to manage its memory."), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                        Text(activeEnv.label, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                    }
                }
            }
            return@LazyColumn
        }

        // Segmented control: Overview | History | Configure
        item(key = "v2-tabs") {
            MemoryV2SegmentedTabs(
                selected = state.memoryV2Tab,
                onSelect = viewModel::selectMemoryV2Tab,
            )
        }

        // Inline Memory File Editor (when a file is open for editing)
        state.memoryV2Editor?.let { draft ->
            item(key = "memory-editor:${draft.path}") {
                MemoryV2InlineEditor(
                    draft = draft,
                    onContentChange = viewModel::updateMemoryV2DraftContent,
                    onSave = viewModel::saveMemoryV2Draft,
                    onClose = viewModel::closeMemoryV2Editor,
                    onForget = { viewModel.request(SettingsConfirmation.ForgetMemory(draft.path, permanent = true, environmentId = draft.environmentId)) },
                )
            }
        }

        when (state.memoryV2Tab) {
            SettingsMemoryV2Tab.OVERVIEW -> {
                val envItems = snapshot.memory.filter { it.environmentId == activeEnvId }
                item(key = "overview-search") {
                    MemoryV2OverviewSearchRow(
                        query = searchQuery,
                        searching = state.memoryV2Searching,
                        fileCount = envItems.size,
                        onQueryChange = { q -> searchQuery = q },
                        onSearch = { viewModel.searchMemoryV2(activeEnvId, searchQuery) },
                        onRefresh = { viewModel.loadMemoryFiles(activeEnvId) },
                    )
                }
                if (state.memoryV2SearchedQuery == searchQuery.trim() && !state.memoryV2Searching) {
                    item(key = "search-outcome") { MemorySearchOutcome(state.memoryV2SearchHits) }
                }
                if (state.memoryV2SearchHits.isNotEmpty() && searchQuery.isNotBlank()) {
                    item(key = "search-hits-header") {
                        Text(localizedSettingsText("Search matches"), style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted)
                    }
                    items(state.memoryV2SearchHits, key = { "hit:${it.path}:${it.line ?: 0}" }) { hit ->
                        Surface(
                            shape = RoundedCornerShape(14.dp),
                            color = colors.card,
                            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                            modifier = Modifier
                                .fillMaxWidth()
                                .clickable { viewModel.openMemoryV2Editor(activeEnvId, hit.path) },
                        ) {
                            Column(Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                Text(hit.path, style = MaterialTheme.typography.titleSmall, color = colors.foreground)
                                if (hit.excerpt.isNotBlank()) {
                                    Text(hit.excerpt, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted, maxLines = 3, overflow = TextOverflow.Ellipsis)
                                }
                            }
                        }
                    }
                }
                if (envItems.isEmpty()) {
                    item(key = "overview-empty") {
                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(localizedSettingsText("No memories found"), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                            Text(activeEnv.label, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                        }
                    }
                } else {
                    val grouped = envItems.groupBy { SettingsMemoryV2Parsers.groupLabelForPath(it.path.ifBlank { it.id }) }
                    val disableForget = state.memoryUndo?.queued == true
                    grouped.forEach { (groupLabel, groupItems) ->
                        item(key = "group:$groupLabel") {
                            MemoryV2FileGroupCard(
                                title = groupLabel,
                                items = groupItems,
                                disableForget = disableForget,
                                onEdit = { item -> viewModel.openMemoryV2Editor(activeEnvId, item.path.ifBlank { item.id }) },
                                onForget = { item -> viewModel.request(SettingsConfirmation.ForgetMemory(item.id, item.imported)) },
                            )
                        }
                    }
                }
                snapshot.memoryFactsByEnvironment[activeEnvId]?.let { facts ->
                    item(key = "prompt-and-sources") { MemoryPromptAndSources(facts) }
                }
            }

            SettingsMemoryV2Tab.HISTORY -> {
                item(key = "history-filters") {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        SettingsMemoryV2HistoryFilter.entries.forEach { filter ->
                            val selected = filter == state.memoryV2HistoryFilter
                            Surface(
                                shape = CircleShape,
                                color = if (selected) colors.foreground else colors.secondarySurface,
                                modifier = Modifier
                                    .heightIn(min = 40.dp)
                                    .clip(CircleShape)
                                    .clickable {
                                        viewModel.selectMemoryV2HistoryFilter(filter)
                                    },
                            ) {
                                Box(Modifier.padding(horizontal = 14.dp, vertical = 8.dp), contentAlignment = Alignment.Center) {
                                    Text(
                                        localizedSettingsText(filter.label),
                                        style = MaterialTheme.typography.labelLarge,
                                        color = if (selected) colors.screen else colors.foreground,
                                    )
                                }
                            }
                        }
                    }
                }
                if (state.memoryV2HistoryLoading) {
                    item(key = "history-loading") {
                        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                            CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = colors.foreground)
                            Text(localizedSettingsText("Loading memory history..."), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                        }
                    }
                } else if (state.memoryV2HistoryRuns.isEmpty()) {
                    item(key = "history-empty") {
                        Surface(
                            shape = RoundedCornerShape(GoatRadius.InsetSection),
                            color = colors.card,
                            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        ) {
                            Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                Text(localizedSettingsText("No memory history yet"), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                                Text(localizedSettingsText("Edits, extractions, and dreaming runs on ${activeEnv.label} will appear here."), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                            }
                        }
                    }
                } else {
                    // The host refuses `memory_revert_run` from a phone (phone_policy.rs MemoryRevertRun).
                    if (state.memoryV2HistoryRuns.any { it.revertible && it.revertedBy == null }) {
                        item(key = "history-revert-desktop-only") {
                            Text(localizedSettingsText("To revert a run, use GOAT Desktop."), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                        }
                    }
                    items(state.memoryV2HistoryRuns, key = { it.runId }) { run ->
                        Surface(
                            shape = RoundedCornerShape(GoatRadius.InsetSection),
                            color = colors.card,
                            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        ) {
                            Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                Text(if (run.summary == "Memory updated") localizedSettingsText(run.summary) else run.summary, style = MaterialTheme.typography.titleSmall, color = colors.foreground)
                                val meta = listOfNotNull(
                                    if (run.kind == "edit") stringResource(R.string.b23_mem_kind_edit) else localizedSettingsText(run.kind.replaceFirstChar { it.uppercase() }),
                                    run.deviceLabel.takeIf { it.isNotBlank() },
                                    run.at.takeIf { it.isNotBlank() },
                                ).joinToString(" · ")
                                Text(meta, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                                MemoryHistoryRunFiles(run)
                            }
                        }
                    }
                }
            }

            SettingsMemoryV2Tab.CONFIGURE -> {
                val resolvedConfig = state.effectiveMemoryV2Config(activeEnvId)
                memoryStatuses.of(snapshot.memoryFactsByEnvironment[activeEnvId]?.statusSubId)?.let { status ->
                    item(key = "dream-and-sync") { MemoryDreamAndSync(status) }
                }
                item(key = "configure-panel") {
                    MemoryV2ConfigureSection(
                        snapshot = snapshot,
                        config = resolvedConfig,
                        environmentId = activeEnvId,
                        saving = state.isMutating,
                        onPatchConfig = { patch -> viewModel.updateMemoryV2Config(activeEnvId, patch) },
                        onToggleBotIsolation = { botId, excluded ->
                            viewModel.apply(SettingsMutation.Toggle(SettingsControlIds.GOAT_BOT_MEMORY_ISOLATE_PREFIX + botId, excluded))
                        },
                    )
                }
            }
        }
    }
}

@Composable
private fun MemoryMachineChooser(
    environments: List<SettingsEnvironment>,
    selectedId: String?,
    onSelect: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text(localizedSettingsText("Machine"), style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted)
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState()),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            environments.forEach { env ->
                val selected = env.id == selectedId
                Surface(
                    shape = CircleShape,
                    color = if (selected) colors.foreground else colors.card,
                    border = BorderStroke(GoatTokens.BorderWidth, if (selected) colors.foreground else colors.border),
                    modifier = Modifier
                        .heightIn(min = 40.dp)
                        .clip(CircleShape)
                        .clickable { onSelect(env.id) },
                ) {
                    Box(Modifier.padding(horizontal = 14.dp, vertical = 8.dp), contentAlignment = Alignment.Center) {
                        Text(
                            text = if (env.connected) env.label else localizedSettingsText("${env.label} (Offline)"),
                            style = MaterialTheme.typography.labelLarge,
                            color = if (selected) colors.screen else colors.foreground,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun MemoryV2SegmentedTabs(
    selected: SettingsMemoryV2Tab,
    onSelect: (SettingsMemoryV2Tab) -> Unit,
) {
    val colors = GoatTheme.colors
    val trackColor = if (colors.isDark) colors.card else colors.groupedCard
    val activeFill = if (colors.isDark) colors.groupedCard else colors.card
    Surface(
        shape = CircleShape,
        color = trackColor,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .selectableGroup(),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            SettingsMemoryV2Tab.entries.forEach { tab ->
                val isSelected = tab == selected
                Box(
                    contentAlignment = Alignment.Center,
                    modifier = Modifier
                        .weight(1f)
                        .heightIn(min = GoatLayout.MinTouchTarget)
                        .clip(CircleShape)
                        .selectable(selected = isSelected, role = Role.Tab) { onSelect(tab) }
                        .padding(3.dp),
                ) {
                    Box(
                        contentAlignment = Alignment.Center,
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = 42.dp)
                            .clip(CircleShape)
                            .background(if (isSelected) activeFill else Color.Transparent, CircleShape)
                            .then(
                                if (isSelected) Modifier.border(GoatLayout.HairlineWidth, colors.border, CircleShape)
                                else Modifier,
                            )
                            .padding(horizontal = 8.dp, vertical = 6.dp),
                    ) {
                        Text(
                            // The shared "Overview" text is the project page's title, so this tab has its own.
                            text = if (tab == SettingsMemoryV2Tab.OVERVIEW) stringResource(R.string.b23_mem_tab_overview) else localizedSettingsText(tab.label),
                            style = GoatType.Segment.copy(fontWeight = if (isSelected) FontWeight.SemiBold else FontWeight.Medium),
                            color = if (isSelected) colors.foreground else colors.foregroundMuted,
                            maxLines = 1,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun MemoryV2OverviewSearchRow(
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
private fun MemoryV2FileGroupCard(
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

@Composable
private fun MemoryV2InlineEditor(
    draft: SettingsMemoryV2FileDraft,
    onContentChange: (String) -> Unit,
    onSave: () -> Unit,
    onClose: () -> Unit,
    onForget: () -> Unit,
) {
    val colors = GoatTheme.colors
    Surface(
        shape = RoundedCornerShape(GoatRadius.InsetSection),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
    ) {
        Column(Modifier.fillMaxWidth().padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Text(localizedSettingsText("Memory Editor"), style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted)
                    Text(draft.path, style = MaterialTheme.typography.titleMedium, color = colors.foreground, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
                IconButton(onClick = onClose, modifier = Modifier.size(GoatTokens.MinTouchTarget)) {
                    Icon(Icons.Rounded.Close, contentDescription = localizedSettingsText("Close editor"), tint = colors.foregroundMuted)
                }
            }
            OutlinedTextField(
                value = draft.content,
                onValueChange = onContentChange,
                minLines = 6,
                maxLines = 16,
                textStyle = GoatTokens.MonoStyle,
                modifier = Modifier.fillMaxWidth(),
            )
            draft.error?.let { err ->
                Text(localizedSettingsText(err), style = MaterialTheme.typography.bodySmall, color = colors.danger)
            }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.End, verticalAlignment = Alignment.CenterVertically) {
                TextButton(onClick = onClose, enabled = !draft.saving) {
                    Text(localizedSettingsText("Cancel"), color = colors.foregroundMuted)
                }
                Button(
                    onClick = onSave,
                    enabled = draft.dirty && !draft.saving,
                    colors = ButtonDefaults.buttonColors(containerColor = colors.foreground, contentColor = colors.screen),
                ) {
                    Text(localizedSettingsText(if (draft.saving) "Saving..." else "Save"))
                }
            }
            MemoryFileHistoryAndForget(draft, onForget)
        }
    }
}

@Composable
private fun MemoryV2ConfigureSection(
    snapshot: SettingsSuiteSnapshot,
    config: SettingsMemoryV2Config,
    environmentId: String,
    saving: Boolean,
    onPatchConfig: (SettingsMemoryV2ConfigPatch) -> Unit,
    onToggleBotIsolation: (String, Boolean) -> Unit,
) {
    val colors = GoatTheme.colors
    Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
        Surface(
            shape = RoundedCornerShape(GoatRadius.InsetSection),
            color = colors.card,
            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        ) {
            Column {
                ConfigureToggleRow(
                    title = localizedSettingsText("Memory enabled"),
                    subtitle = localizedSettingsText("Allow agents on this machine to read and update memory."),
                    checked = config.memoryEnabled,
                    onCheckedChange = { onPatchConfig(SettingsMemoryV2ConfigPatch(memoryEnabled = it)) },
                )
                HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                ConfigureToggleRow(
                    title = localizedSettingsText("Dreaming"),
                    subtitle = localizedSettingsText("Periodically consolidate recent episodic notes into durable facts."),
                    checked = config.dreamEnabled,
                    onCheckedChange = { onPatchConfig(SettingsMemoryV2ConfigPatch(dreamEnabled = it)) },
                )
                HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                ConfigureToggleRow(
                    title = localizedSettingsText("Require approval for core changes"),
                    subtitle = localizedSettingsText("Ask before Dreaming edits core memory files."),
                    checked = config.dreamRequireL1Approval,
                    onCheckedChange = { onPatchConfig(SettingsMemoryV2ConfigPatch(dreamRequireL1Approval = it)) },
                )
            }
        }

        MemoryDreamProviderAccessSection(
            entries = config.dreamAuthorizedProviders,
            ready = snapshot.providers.filter { it.environmentId == environmentId },
            enabled = !saving,
            onChange = { onPatchConfig(SettingsMemoryV2ConfigPatch(memoryDreamAuthorizedProviders = it)) },
        )

        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Text(localizedSettingsText("Episodic retention"), style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted, modifier = Modifier.padding(horizontal = 4.dp))
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                SettingsMemoryV2Retention.entries.forEach { option ->
                    val selected = option == config.retention
                    OutlinedButton(
                        onClick = { onPatchConfig(SettingsMemoryV2ConfigPatch(retention = option)) },
                        shape = CircleShape,
                        border = BorderStroke(GoatTokens.BorderWidth, if (selected) colors.foreground else colors.border),
                        modifier = Modifier
                            .weight(1f)
                            .heightIn(min = GoatTokens.MinTouchTarget),
                    ) {
                        Text(
                            localizedSettingsText(option.label),
                            color = if (selected) colors.foreground else colors.foregroundMuted,
                            fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                            maxLines = 1,
                        )
                    }
                }
            }
        }

        if (snapshot.goatBot.members.isNotEmpty()) {
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                Text(localizedSettingsText("Bot memory isolation"), style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted, modifier = Modifier.padding(horizontal = 4.dp))
                Surface(
                    shape = RoundedCornerShape(GoatRadius.InsetSection),
                    color = colors.card,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                ) {
                    Column {
                        snapshot.goatBot.members.forEachIndexed { index, member ->
                            if (index > 0) HorizontalDivider(thickness = GoatLayout.HairlineWidth, color = colors.divider)
                            ConfigureToggleRow(
                                title = member.name,
                                subtitle = localizedSettingsText("Exclude shared memory from this bot"),
                                checked = member.excludeSharedMemory,
                                onCheckedChange = { onToggleBotIsolation(member.id, it) },
                            )
                        }
                    }
                }
            }
        }
    }
}

/** One switch for the whole row, so TalkBack reads the name with its state and a tap anywhere works. */
@Composable
internal fun ConfigureToggleRow(
    title: String,
    subtitle: String,
    checked: Boolean,
    enabled: Boolean = true,
    onCheckedChange: (Boolean) -> Unit,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 56.dp)
            .toggleable(value = checked, enabled = enabled, role = Role.Switch, onValueChange = onCheckedChange)
            .padding(horizontal = 16.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
            Text(subtitle, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
        }
        SettingsSwitch(checked = checked, onCheckedChange = null, enabled = enabled)
    }
}
