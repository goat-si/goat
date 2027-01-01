package si.goat.mobile.features.settings.memory

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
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
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatDiscardDialog
import si.goat.mobile.designsystem.components.rememberDiscardGuard
import si.goat.mobile.designsystem.components.uniqueListKeys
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

    LaunchedEffect(activeEnvId, activeEnv?.connected, state.memoryV2Tab, state.memoryV2HistoryFilter) {
        if (activeEnvId != null && activeEnv?.connected == true && state.memoryV2Tab == SettingsMemoryV2Tab.HISTORY) {
            viewModel.loadMemoryHistory(activeEnvId, state.memoryV2HistoryFilter)
        }
    }

    var searchQuery by remember(activeEnvId) { mutableStateOf("") }
    var scopeFilter by rememberSaveable(activeEnvId) { mutableStateOf(MemoryScopes.ALL) }
    var kindFilter by rememberSaveable(activeEnvId) { mutableStateOf("") }
    val memoryStatuses by SettingsMemoryStatusStore.statuses.collectAsStateWithLifecycle()

    // One file is open at a time, so its Cancel, Back, another file and another computer all put its text away.
    val openFile = state.memoryV2Editor
    val discard = rememberDiscardGuard(
        isDirty = openFile?.dirty == true,
        isBusy = openFile?.saving == true,
        isOpen = openFile != null,
        onClose = { viewModel.closeMemoryV2Editor() },
    )
    val closeEditor: (then: () -> Unit) -> Unit = { then ->
        if (state.memoryV2Editor?.saving != true && !discard.holds(then)) {
            discard.close()
            then()
        }
    }
    val openMemory: (String, String) -> Unit = { env, path -> closeEditor { viewModel.openMemoryV2Editor(env, path) } }
    BackHandler(enabled = openFile?.dirty == true) { closeEditor {} }
    GoatDiscardDialog(discard)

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
                    onSelect = { envId -> closeEditor { viewModel.selectMemoryV2Environment(envId) } },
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
                    actions = MemoryEditorActions(
                        change = viewModel::updateMemoryV2DraftContent,
                        save = viewModel::saveMemoryV2Draft,
                        dismissShrink = viewModel::dismissMemoryShrink,
                        loadTheirs = viewModel::loadTheirMemory,
                        keepMine = viewModel::keepMyMemory,
                        close = { closeEditor {} },
                        forget = { viewModel.request(SettingsConfirmation.ForgetMemory(draft.path, permanent = true, environmentId = draft.environmentId)) },
                    ),
                )
            }
        }

        when (state.memoryV2Tab) {
            SettingsMemoryV2Tab.OVERVIEW -> {
                val allItems = snapshot.memory.filter { it.environmentId == activeEnvId }
                val scopedItems = MemoryScopes.filter(allItems, scopeFilter)
                val kinds = scopedItems.map { it.groupLabel }.distinct()
                // A kind the chosen scope does not have falls back to every kind.
                val envItems = if (kindFilter in kinds) scopedItems.filter { it.groupLabel == kindFilter } else scopedItems
                item(key = "overview-search") {
                    MemoryV2OverviewSearchRow(
                        query = searchQuery,
                        searching = state.memoryV2Searching,
                        fileCount = allItems.size,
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
                    // A computer that names no lines can find one file more than once.
                    val hitKeys = state.memoryV2SearchHits.uniqueListKeys { "hit:${it.path}:${it.line ?: 0}" }
                    itemsIndexed(state.memoryV2SearchHits, key = { index, _ -> hitKeys[index] }) { _, hit ->
                        Surface(
                            shape = RoundedCornerShape(14.dp),
                            color = colors.card,
                            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                            modifier = Modifier
                                .fillMaxWidth()
                                .clickable { openMemory(activeEnvId, hit.path) },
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
                item(key = "new-page") {
                    MemoryNewPageCard(
                        hasUserMd = allItems.any { it.path == MemoryNewPages.USER_MD },
                        // A new page opens in the editor, so unsaved text there comes first.
                        enabled = !state.isMutating && state.memoryV2Editor?.dirty != true,
                        onCreate = { page -> viewModel.createMemoryPage(activeEnvId, page) },
                    )
                }
                if (allItems.isNotEmpty()) {
                    item(key = "overview-filters") {
                        MemoryOverviewFilters(
                            bots = MemoryScopes.botsIn(allItems).map { id -> id to (snapshot.goatBot.members.firstOrNull { it.id == id }?.name ?: id) },
                            kinds = kinds,
                            scope = scopeFilter,
                            kind = kindFilter.takeIf { it in kinds }.orEmpty(),
                            onScope = { scopeFilter = it },
                            onKind = { kindFilter = it },
                        )
                    }
                }
                if (allItems.isNotEmpty() && envItems.isEmpty()) {
                    item(key = "overview-filter-empty") {
                        Text(stringResource(R.string.b25_mem_none_in_filter), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
                    }
                } else if (envItems.isEmpty()) {
                    item(key = "overview-empty") {
                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(localizedSettingsText("No memories found"), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                            Text(activeEnv.label, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                        }
                    }
                } else {
                    val grouped = envItems.groupBy { it.groupLabel }
                    val disableForget = state.memoryUndo?.queued == true
                    grouped.forEach { (groupLabel, groupItems) ->
                        item(key = "group:$groupLabel") {
                            MemoryV2FileGroupCard(
                                title = groupLabel,
                                items = groupItems,
                                disableForget = disableForget,
                                onEdit = { item -> openMemory(activeEnvId, item.path.ifBlank { item.id }) },
                                onForget = { item -> viewModel.request(SettingsConfirmation.ForgetMemory(item.id, item.imported, environmentId = activeEnvId)) },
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
                    if (state.memoryV2HistoryLoaded) item(key = "history-empty") {
                        // A filter that hides every run does not mean that there are none.
                        val unfiltered = state.memoryV2HistoryFilter == SettingsMemoryV2HistoryFilter.ALL
                        Surface(
                            shape = RoundedCornerShape(GoatRadius.InsetSection),
                            color = colors.card,
                            border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                        ) {
                            Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                                Text(localizedSettingsText(if (unfiltered) "No memory history yet" else "No results"), style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                                if (unfiltered) Text(localizedSettingsText("Edits, extractions, and dreaming runs on ${activeEnv.label} will appear here."), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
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
                    items(state.memoryV2HistoryRuns, key = { "run:${it.runId}" }) { run ->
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

/** How long daily notes stay. Each choice is written out in full in every language. */
@Composable
internal fun MemoryRetentionChoice(current: SettingsMemoryV2Retention?, onSelect: (SettingsMemoryV2Retention) -> Unit) {
    val colors = GoatTheme.colors
    Row(Modifier.fillMaxWidth().height(IntrinsicSize.Min), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        SettingsMemoryV2Retention.entries.forEach { option ->
            val selected = option == current
            OutlinedButton(
                onClick = { onSelect(option) },
                shape = CircleShape,
                border = BorderStroke(GoatTokens.BorderWidth, if (selected) colors.foreground else colors.border),
                modifier = Modifier
                    .weight(1f)
                    .fillMaxHeight()
                    .heightIn(min = GoatTokens.MinTouchTarget),
                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 6.dp),
            ) {
                Text(
                    localizedSettingsText(option.label),
                    color = if (selected) colors.foreground else colors.foregroundMuted,
                    fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Normal,
                    textAlign = TextAlign.Center,
                    // "Ne jamais supprimer" takes two. On one line only its first words were left.
                    maxLines = 2,
                )
            }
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
            MemoryRetentionChoice(config.retention) { onPatchConfig(SettingsMemoryV2ConfigPatch(retention = it)) }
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
