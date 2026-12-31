package si.goat.mobile.features.threads.list

import si.goat.mobile.designsystem.components.clearFocusOnOutsideTouch
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.ExpandMore
import androidx.compose.material.icons.outlined.Terminal
import androidx.compose.material.icons.rounded.Cancel
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.onPlaced
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.DpOffset
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.transport.computeFleetCounts
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.LocalGoatNavigator
import si.goat.mobile.designsystem.components.GoatCompactChip
import si.goat.mobile.designsystem.components.GoatPillSpec
import si.goat.mobile.designsystem.components.GoatPickerSheetHeader
import si.goat.mobile.designsystem.components.GoatPickerSheetRow
import si.goat.mobile.designsystem.components.GoatWorkspaceSearchField
import si.goat.mobile.designsystem.components.fleet.FleetSwitcherSheet
import si.goat.mobile.designsystem.components.fleet.MachinePill
import si.goat.mobile.features.pairing.flow.openAddEnvironment
import si.goat.mobile.features.pairing.pairing.ConnectHubIntent
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens

/**
 * Threads filter row matching RN `ThreadListFilters` (features/home/ThreadListFilters.tsx:293-482):
 * shared [MachinePill], Terminals chip with count, project menu/sheet (>8 projects), and
 * "Reset thread filters" only when a machine or visible project is selected.
 */
@Composable
internal fun ThreadsFilterRow(
    state: ThreadsUiState,
    onSelectMachine: (String?) -> Unit,
    onTogglePinMachine: (String) -> Unit,
    onSetFleetHub: ((String) -> Unit)?,
    onToggleTerminals: () -> Unit,
    onSelectProject: (String?) -> Unit,
    onResetFilters: () -> Unit,
    modifier: Modifier = Modifier,
    view: ThreadsViewChoices? = null,
) {
    val colors = GoatTheme.colors
    val navigator = LocalGoatNavigator.current
    val canOpenPairing = navigator.canOpen(GoatRouteName.SettingsEnvironmentNew)
    val fleetCounts = computeFleetCounts(state.fleetMachines)

    var fleetSheetOpen by rememberSaveable { mutableStateOf(false) }
    var projectSheetOpen by rememberSaveable { mutableStateOf(false) }
    var projectMenuOpen by remember { mutableStateOf(false) }
    var row by remember { mutableStateOf<LayoutCoordinates?>(null) }
    var projectChip by remember { mutableStateOf<LayoutCoordinates?>(null) }
    var projectMenuStart by remember { mutableStateOf(0.dp) }
    val density = LocalDensity.current

    val terminalsWord = stringResource(R.string.threads_terminals)
    val allProjectsLabel = stringResource(R.string.threads_all_projects)
    val noProjectLabel = stringResource(R.string.threads_no_project)
    val filterByProjectLabel = stringResource(R.string.threads_filter_by_project)
    val resetFiltersLabel = stringResource(R.string.threads_reset_filters)

    val selectedProject = state.selectedProject
    val projectChipLabel = selectedProject?.let {
        if (it.scratch) noProjectLabel else it.label
    } ?: allProjectsLabel

    BoxWithConstraints(modifier = modifier.fillMaxWidth().onPlaced { row = it }) {
        val shownView = view?.takeIf { !state.terminalsSelected && !state.isSearchOpen }
        val narrowStrip = maxWidth < 320.dp
        val stripStartPadding = if (narrowStrip) 12.dp else 16.dp
        val stripEndPadding = if (narrowStrip) 8.dp else 16.dp
        val trailingReserve = if (shownView != null) GoatTokens.MinTouchTarget + 4.dp else 0.dp
        val machinePillMaxWidth = (maxWidth - trailingReserve - stripStartPadding - stripEndPadding)
            .coerceIn(148.dp, 260.dp)
        // Stands beside the strip, so it stays in reach however far the filters scroll.
        if (shownView != null) ThreadsViewMenuButton(shownView, Modifier.align(Alignment.CenterEnd).padding(end = 4.dp))
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(end = trailingReserve)
                .horizontalScroll(rememberScrollState())
                .padding(start = stripStartPadding, end = stripEndPadding, top = 4.dp, bottom = 6.dp),
            horizontalArrangement = Arrangement.spacedBy(GoatPillSpec.StripGap),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (state.fleetMachines.isNotEmpty()) {
                MachinePill(
                    machineName = state.selectedMachineLabel,
                    onlineCount = fleetCounts.online,
                    totalCount = fleetCounts.total,
                    needsYouCount = fleetCounts.needsYou,
                    active = state.selectedMachineId != null,
                    compact = true,
                    maxWidth = machinePillMaxWidth,
                    onClick = { fleetSheetOpen = true },
                )
            } else if (canOpenPairing) {
                MachinePill(
                    machineName = null,
                    onlineCount = 0,
                    totalCount = 0,
                    needsYouCount = 0,
                    active = false,
                    compact = true,
                    maxWidth = machinePillMaxWidth,
                    onClick = { navigator.openAddEnvironment() },
                )
            }

            if (state.showsTerminalsChip) {
                // The chip keeps its place without a number: it also leads to the ended terminals and to a new one.
                val runningCount = state.runningTerminalsCount?.takeIf { it > 0 }
                val label = if (runningCount == null) terminalsWord else "$terminalsWord $runningCount"
                val a11y = if (runningCount == null) {
                    terminalsWord
                } else {
                    stringResource(R.string.threads_terminals_running_a11y, runningCount.toString())
                }
                GoatCompactChip(
                    label = label,
                    accessibilityLabel = a11y,
                    selected = state.terminalsSelected,
                    leadingIcon = Icons.Outlined.Terminal,
                    onClick = onToggleTerminals,
                )
            }

            if (state.showsProjectsControl) {
                if (usesProjectSheet(state.availableProjects.size)) {
                    GoatCompactChip(
                        label = projectChipLabel,
                        accessibilityLabel = filterByProjectLabel,
                        selected = selectedProject != null,
                        trailingIcon = Icons.Outlined.ExpandMore,
                        onClick = { projectSheetOpen = true },
                    )
                } else {
                    GoatCompactChip(
                        label = projectChipLabel,
                        accessibilityLabel = filterByProjectLabel,
                        selected = selectedProject != null,
                        trailingIcon = Icons.Outlined.ExpandMore,
                        onClick = {
                            // The strip scrolls, so the menu opens where its button is now.
                            projectMenuStart = with(density) { startIn(row, projectChip).toDp() }
                            projectMenuOpen = true
                        },
                        modifier = Modifier.onPlaced { projectChip = it },
                    )
                }
            }

            if (state.showsResetFilters) {
                Box(
                    modifier = Modifier
                        .size(GoatTokens.MinTouchTarget)
                        .semantics(mergeDescendants = true) { contentDescription = resetFiltersLabel }
                        .clickable(role = Role.Button, onClick = onResetFilters),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(
                        imageVector = Icons.Rounded.Cancel,
                        contentDescription = null,
                        tint = colors.foregroundMuted,
                        modifier = Modifier.size(18.dp),
                    )
                }
            }
        }

        // Mounted outside horizontalScroll so Popup positioning never enters a layout loop.
        DropdownMenu(
            expanded = projectMenuOpen && state.showsProjectsControl && !usesProjectSheet(state.availableProjects.size),
            onDismissRequest = { projectMenuOpen = false },
            offset = DpOffset(x = projectMenuStart, y = 0.dp),
            containerColor = colors.card,
        ) {
            DropdownMenuItem(
                text = { Text(allProjectsLabel, color = colors.foreground) },
                trailingIcon = if (state.selectedProjectKey == null) {
                    {
                        Icon(
                            imageVector = Icons.Outlined.Check,
                            contentDescription = null,
                            tint = colors.foreground,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                } else {
                    null
                },
                onClick = {
                    projectMenuOpen = false
                    onSelectProject(null)
                },
            )
            state.availableProjects.forEach { project ->
                val title = if (project.scratch) noProjectLabel else project.label
                val menuTitle = if (project.machines.isNullOrBlank()) {
                    title
                } else {
                    "$title · ${project.machines}"
                }
                val isSelected = selectedProject?.key == project.key
                DropdownMenuItem(
                    text = { Text(menuTitle, color = colors.foreground) },
                    trailingIcon = if (isSelected) {
                        {
                            Icon(
                                imageVector = Icons.Outlined.Check,
                                contentDescription = null,
                                tint = colors.foreground,
                                modifier = Modifier.size(18.dp),
                            )
                        }
                    } else {
                        null
                    },
                    onClick = {
                        projectMenuOpen = false
                        onSelectProject(project.key)
                    },
                )
            }
        }
    }

    if (fleetSheetOpen) {
        FleetSwitcherSheet(
            machines = state.fleetMachines,
            onClose = { fleetSheetOpen = false },
            onSelect = onSelectMachine,
            onPair = if (canOpenPairing) {
                { navigator.openAddEnvironment(ConnectHubIntent.ADD_SERVER) }
            } else {
                null
            },
            selectedId = state.selectedMachineId,
            pinnedIds = state.fleetPinnedIds,
            recentIds = state.fleetRecentIds,
            allowAllOption = true,
            hubId = state.fleetHubId,
            onTogglePin = onTogglePinMachine,
            onSetHub = onSetFleetHub,
        )
    }

    if (projectSheetOpen) {
        ThreadsProjectPickerSheet(
            projects = state.availableProjects,
            selectedProjectKey = state.selectedProjectKey,
            onClose = { projectSheetOpen = false },
            onSelectProject = onSelectProject,
        )
    }
}

/** Where [child] starts in [parent], in pixels. A part that is scrolled away on the left does not count. */
private fun startIn(parent: LayoutCoordinates?, child: LayoutCoordinates?): Float {
    if (parent?.isAttached != true || child?.isAttached != true) return 0f
    return parent.localPositionOf(child, Offset.Zero).x.coerceAtLeast(0f)
}

/**
 * Searchable Projects bottom sheet shown when more than 8 projects are available
 * (RN features/home/ThreadListFilters.tsx:40-291).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ThreadsProjectPickerSheet(
    projects: List<ThreadProjectOption>,
    selectedProjectKey: String?,
    onClose: () -> Unit,
    onSelectProject: (String?) -> Unit,
) {
    val colors = GoatTheme.colors
    var query by remember { mutableStateOf("") }
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)

    val allProjectsLabel = stringResource(R.string.threads_all_projects)
    val noProjectLabel = stringResource(R.string.threads_no_project)
    val normalized = query.trim().lowercase()

    fun titleOf(project: ThreadProjectOption): String =
        if (project.scratch) noProjectLabel else project.label

    val matchingProjects = if (normalized.isEmpty()) {
        projects
    } else {
        projects.filter { project ->
            titleOf(project).lowercase().contains(normalized) ||
                project.machines.orEmpty().lowercase().contains(normalized)
        }
    }

    fun close() {
        query = ""
        onClose()
    }

    ModalBottomSheet(
        onDismissRequest = ::close,
        modifier = Modifier.clearFocusOnOutsideTouch(),
        sheetState = sheetState,
        containerColor = colors.card,
        shape = RoundedCornerShape(topStart = GoatTokens.SheetRadius, topEnd = GoatTokens.SheetRadius),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .fillMaxHeight(0.85f)
                .navigationBarsPadding(),
        ) {
            GoatPickerSheetHeader(
                title = stringResource(R.string.threads_projects_title),
                count = projects.size,
                closeContentDescription = stringResource(R.string.action_close),
                onClose = ::close,
            )

            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp, vertical = 10.dp),
            ) {
                GoatWorkspaceSearchField(
                    query = query,
                    placeholder = stringResource(R.string.threads_search_projects),
                    clearContentDescription = stringResource(R.string.threads_clear_search),
                    onQueryChange = { query = it },
                    onClear = { query = "" },
                )
            }

            if (normalized.isNotEmpty() && matchingProjects.isEmpty()) {
                Column(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth()
                        .padding(horizontal = 32.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.Center,
                ) {
                    Text(
                        text = stringResource(R.string.threads_no_matching_projects),
                        style = MaterialTheme.typography.titleMedium,
                        color = colors.foreground,
                    )
                    Text(
                        text = stringResource(R.string.threads_try_different_search),
                        style = MaterialTheme.typography.bodyMedium,
                        color = colors.foregroundMuted,
                        textAlign = TextAlign.Center,
                        modifier = Modifier.padding(top = 4.dp),
                    )
                }
            } else {
                LazyColumn(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth(),
                ) {
                    if (normalized.isEmpty()) {
                        item(key = "project-all") {
                            GoatPickerSheetRow(
                                title = allProjectsLabel,
                                selected = selectedProjectKey == null,
                                onClick = {
                                    onSelectProject(null)
                                    close()
                                },
                            )
                        }
                    }
                    items(
                        items = matchingProjects,
                        key = { "project:${it.key}" },
                    ) { project ->
                        val isSelected = selectedProjectKey != null &&
                            normalizeProjectKey(selectedProjectKey) == project.key
                        GoatPickerSheetRow(
                            title = titleOf(project),
                            subtitle = project.machines,
                            selected = isSelected,
                            onClick = {
                                onSelectProject(project.key)
                                close()
                            },
                        )
                    }
                }
            }
        }
    }
}
