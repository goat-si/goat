package si.goat.mobile.features.settingssuite

import si.goat.mobile.core.pairing.ConnectHubIntent
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.automirrored.outlined.HelpOutline
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import si.goat.mobile.ui.components.GoatSearchField
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/**
 * RN-parity Settings list (route Settings). Entry contract: opened from the account avatar menu (RN
 * AccountMenuPopover: Account, Paired hosts, Pull requests, Media Studio, Usage, divider, Settings, Pair a machine)
 * and the rail, never from Library. Rows push their page route; a row whose screen is not registered is hidden.
 */
@Composable
fun SettingsHubScreen(viewModel: SettingsSuiteViewModel, actions: SettingsActions, modifier: Modifier = Modifier) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    LaunchedEffect(Unit) { if (state.loadState is SettingsSuiteLoadState.Idle) viewModel.load() }
    val colors = GoatTheme.colors
    var scopeOpen by remember { mutableStateOf(false) }
    val dock = LocalSettingsWorkspaceDock.current
    val showsBack = settingsHubShowsBack(dock)
    val bottomInsets = if (dock.visible) Modifier else Modifier.navigationBarsPadding()
    Column(modifier.fillMaxSize().windowInsetsPadding(WindowInsets.statusBars).then(bottomInsets).imePadding()) {
        Row(Modifier.fillMaxWidth().heightIn(min = GoatTokens.HeaderRowHeight).padding(start = if (showsBack) 0.dp else 16.dp), verticalAlignment = Alignment.CenterVertically) {
            if (showsBack) {
                IconButton(onClick = actions.back) {
                    Icon(Icons.AutoMirrored.Outlined.ArrowBack, contentDescription = "Back", tint = colors.foreground)
                }
            }
            Text("Settings", Modifier.weight(1f), style = MaterialTheme.typography.headlineSmall, color = colors.foreground)
            Box {
                IconButton(onClick = { scopeOpen = true }) { Icon(Icons.Outlined.FilterList, contentDescription = "Filter settings environments and projects") }
                val snapshot = (state.loadState as? SettingsSuiteLoadState.Loaded)?.snapshot
                DropdownMenu(expanded = scopeOpen, onDismissRequest = { scopeOpen = false }) {
                    Text(SettingsScopeFilter.MENU_TITLE, Modifier.padding(16.dp), style = MaterialTheme.typography.labelLarge)
                    if (snapshot != null) {
                        val ids = snapshot.environments.map { it.id }.toSet()
                        Text(SettingsScopeFilter.environmentsActionTitle(state.scope.selectedEnvironmentIds?.size, ids.size), Modifier.padding(horizontal = 16.dp), style = MaterialTheme.typography.labelLarge)
                        DropdownMenuItem(text = { Text("All environments") }, onClick = { viewModel.setScope(state.scope.copy(selectedEnvironmentIds = null)) })
                        snapshot.environments.forEach { env ->
                            val selected = state.scope.selectedEnvironmentIds ?: ids
                            DropdownMenuItem(text = { Text((if (env.id in selected) "✓ " else "") + env.label) }, onClick = {
                                val next = if (env.id in selected) selected - env.id else selected + env.id
                                viewModel.setScope(SettingsScopeFilter.select(state.scope, next, ids))
                            })
                        }
                        Text(SettingsScopeFilter.projectTitle(state.scope.selectedProjectKey, snapshot.projectGroups), Modifier.padding(16.dp), style = MaterialTheme.typography.labelLarge)
                        DropdownMenuItem(text = { Text("All projects") }, onClick = { viewModel.setScope(state.scope.copy(selectedProjectKey = null)); scopeOpen = false })
                        snapshot.projectGroups.forEach { project -> DropdownMenuItem(text = { Text(SettingsScopeFilter.projectTitle(project.key, snapshot.projectGroups)) }, onClick = { viewModel.setScope(state.scope.copy(selectedProjectKey = project.key)); scopeOpen = false }) }
                    }
                }
            }
        }
        GoatSearchField(state.query, "Search settings", viewModel::setQuery, Modifier.fillMaxWidth().padding(horizontal = 16.dp))
        when (val load = state.loadState) {
            SettingsSuiteLoadState.Idle, SettingsSuiteLoadState.Loading -> Column(Modifier.padding(16.dp)) { CircularProgressIndicator(); Text("Loading settings", style = MaterialTheme.typography.bodyMedium) }
            is SettingsSuiteLoadState.Failed -> Column(Modifier.padding(16.dp)) { Text("Could not load settings", style = MaterialTheme.typography.titleMedium); Text(load.message, style = MaterialTheme.typography.bodyMedium); TextButton(onClick = { viewModel.load() }) { Text("Retry") } }
            is SettingsSuiteLoadState.Loaded -> {
                val snapshot = load.snapshot
                val visibility = SettingsSurface.resolve(snapshot.environments, state.scope, snapshot.hasCloudConfig, snapshot.goatConnectEnabled, snapshot.legacyPrimarySelection)
                val computerUse = SettingsChecklist.computerUseSignal(snapshot)
                val steps = SettingsChecklist.steps(visibility, computerUse?.platform)
                fun completed(step: SettingsChecklistStep): Boolean = when (step) {
                    SettingsChecklistStep.PAIR_MACHINE -> snapshot.environments.isNotEmpty()
                    SettingsChecklistStep.VERIFY_CONNECTION -> snapshot.environments.any { it.connected }
                    SettingsChecklistStep.NOTIFICATIONS -> snapshot.notifications.permission == SettingsNotificationPermission.ENABLED
                    SettingsChecklistStep.ACCOUNT -> snapshot.account.signedIn
                    SettingsChecklistStep.PROVIDERS -> snapshot.providers.any { it.signedIn }
                    SettingsChecklistStep.COMPUTER_USE -> SettingsChecklist.computerUseCompleted(computerUse)
                }
                // The checklist draws, and counts, only steps whose screen is registered (N5-303, N6-303).
                val shownSteps = openableChecklistSteps(steps, computerUse?.id, actions)
                LazyColumn(contentPadding = PaddingValues(start = 16.dp, top = 16.dp, end = 16.dp, bottom = 16.dp + dock.bottomClearance), verticalArrangement = Arrangement.spacedBy(16.dp)) {
                    if (SettingsChecklist.visibleWhenQuery(state.query) && shownSteps.isNotEmpty()) item {
                        var reviewOpen by remember { mutableStateOf(false) }
                        val doneCount = shownSteps.count { completed(it.first) }
                        val isCollapsed = SettingsChecklist.isCollapsed(
                            dismissed = snapshot.checklist.dismissed,
                            done = doneCount,
                            total = shownSteps.size,
                            reviewOpen = reviewOpen,
                        )
                        val recoveryCopy = SettingsChecklist.recoveryMessage(snapshot.checklist.recoveryAction)
                        Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
                            Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                                    Column(Modifier.weight(1f)) {
                                        Text(SettingsChecklist.HEADER, style = MaterialTheme.typography.titleMedium, color = colors.foreground)
                                        Text(SettingsChecklist.progress(doneCount, shownSteps.size), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                                    }
                                    TextButton(onClick = {
                                        val collapseNext = !isCollapsed
                                        reviewOpen = !collapseNext
                                        viewModel.setChecklistDismissed(collapseNext)
                                    }) {
                                        Text(if (isCollapsed) SettingsChecklist.SHOW else SettingsChecklist.HIDE)
                                    }
                                }
                                if (!isCollapsed) {
                                    if (recoveryCopy != null) {
                                        Surface(color = colors.groupedCard, shape = RoundedCornerShape(16.dp)) {
                                            Column(Modifier.fillMaxWidth().padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                                Text(recoveryCopy, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                                                TextButton(onClick = viewModel::resetChecklistProgress) {
                                                    Text(SettingsChecklist.RESET)
                                                }
                                            }
                                        }
                                    }
                                    shownSteps.forEachIndexed { index, (step, stepTarget) ->
                                        if (index > 0) HorizontalDivider(color = colors.divider)
                                        val skipped = step.id in snapshot.checklist.skippedStepIds ||
                                            (step == SettingsChecklistStep.NOTIFICATIONS && snapshot.notifications.permission == SettingsNotificationPermission.DISABLED)
                                        Column(Modifier.fillMaxWidth().clickable { actions.open(stepTarget) }.padding(vertical = 8.dp)) {
                                            Text(step.title, style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                                            Text(step.description, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                                            Text(SettingsChecklist.status(completed(step), skipped = skipped).label, style = MaterialTheme.typography.labelMedium, color = colors.foregroundMuted)
                                        }
                                    }
                                }
                            }
                        }
                    }
                    // Rows whose page is not registered are hidden, and a section left empty goes with them (N8-203).
                    val sections = visibleHubSections(state.hubSections, actions)
                    if (sections.isEmpty()) item { Column { Text(SettingsSearch.EMPTY_TITLE, style = MaterialTheme.typography.titleMedium); Text(SettingsSearch.emptyDetail(state.query), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted) } }
                    sections.forEach { (section, rows) -> item {
                        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            section.title?.let { Text(it, style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted) }
                            Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) { Column {
                                rows.forEachIndexed { index, (row, target) ->
                                    if (index > 0) HorizontalDivider(color = colors.divider)
                                    SettingsHubRowItem(row) { actions.open(target) }
                                }
                            } }
                        }
                    } }
                }
            }
        }
    }
}

@Composable
private fun SettingsHubRowItem(row: SettingsHubRow, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    val description = listOfNotNull(row.label, row.value).joinToString(", ")
    Row(Modifier.fillMaxWidth().heightIn(min = GoatTokens.MinTouchTarget).alpha(if (row.disabled) 0.45f else 1f).clickable(enabled = !row.disabled, onClick = onClick).semantics(mergeDescendants = true) { contentDescription = description }.padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
        Icon(settingsIcon(row.route), contentDescription = null, tint = colors.foregroundMuted)
        Spacer(Modifier.width(12.dp))
        if (row.valuePosition == SettingsHubValuePosition.BELOW && row.value != null) {
            // The value reads as a sentence under the label (N8-208), not a clipped trailing value.
            Column(Modifier.weight(1f).padding(vertical = 10.dp)) {
                Text(row.label, style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
                Text(row.value, style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted)
            }
        } else {
            Text(row.label, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
            row.value?.let { Text(it, Modifier.widthIn(max = 140.dp), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis) }
        }
        Icon(Icons.AutoMirrored.Outlined.KeyboardArrowRight, contentDescription = null, tint = colors.foregroundMuted)
    }
}

private fun settingsIcon(route: SettingsRoute?): ImageVector = when (route) {
    SettingsRoute.ACCOUNT -> Icons.Outlined.PersonOutline
    SettingsRoute.PAIRED_HOSTS, SettingsRoute.HUB_DEVICES -> Icons.Outlined.Computer
    SettingsRoute.NOTIFICATIONS -> Icons.Outlined.NotificationsNone
    SettingsRoute.APPEARANCE -> Icons.Outlined.Palette
    SettingsRoute.LANGUAGE -> Icons.Outlined.Language
    SettingsRoute.MICROPHONE -> Icons.Outlined.MicNone
    SettingsRoute.NAVIGATION_TABS -> Icons.Outlined.Menu
    SettingsRoute.GOAT_BOT, SettingsRoute.CHANNELS -> Icons.Outlined.ChatBubbleOutline
    SettingsRoute.CONNECTORS -> Icons.Outlined.GridView
    SettingsRoute.DECISION_INBOX -> Icons.AutoMirrored.Outlined.HelpOutline
    SettingsRoute.SCHEDULED_TASKS -> Icons.Outlined.Schedule
    SettingsRoute.PROJECT_OVERVIEW, SettingsRoute.PROJECT_GROUPING, SettingsRoute.ARCHIVED_THREADS -> Icons.Outlined.Folder
    SettingsRoute.THREAD_BEHAVIOR, SettingsRoute.FOLLOW_UPS -> Icons.Outlined.Forum
    SettingsRoute.MEMORY -> Icons.Outlined.Book
    SettingsRoute.PROVIDER_ACCOUNTS -> Icons.Outlined.Key
    SettingsRoute.NEW_THREADS -> Icons.Outlined.AddComment
    SettingsRoute.SOURCE_CONTROL -> Icons.Outlined.AccountTree
    SettingsRoute.AGENT_BEHAVIOR -> Icons.Outlined.Tune
    SettingsRoute.MAINTENANCE -> Icons.Outlined.Build
    SettingsRoute.ABOUT -> Icons.Outlined.Info
    else -> Icons.Outlined.Settings
}

/** The hub sections drawn: each row whose page can open, and only sections that keep a row (N8-203). */
internal fun visibleHubSections(
    sections: List<SettingsHubSectionRows>,
    actions: SettingsActions,
): List<Pair<SettingsHubSection, List<Pair<SettingsHubRow, SettingsTarget>>>> = sections.mapNotNull { section ->
    val rows = section.rows.mapNotNull { row -> hubTarget(row)?.takeIf(actions.canOpen)?.let { row to it } }
    if (rows.isEmpty()) null else section.section to rows
}

/** Where a hub row leads: its page (Memory rows carry their host), or the external guide of the GOAT Connect row. */
internal fun hubTarget(row: SettingsHubRow): SettingsTarget? = when {
    row.externalUrl != null -> SettingsTarget.Url(row.externalUrl)
    row.route == SettingsRoute.MEMORY && row.id.startsWith(MEMORY_ROW_PREFIX) ->
        SettingsTarget.Page(SettingsRoute.MEMORY, row.id.removePrefix(MEMORY_ROW_PREFIX))
    row.route != null -> SettingsTarget.Page(row.route)
    else -> null
}

/**
 * The checklist steps drawn, each with its target. A step whose screen is not registered stays hidden instead
 * of drawing a row that does nothing (N5-303; RN MobileSetupChecklistSection.tsx:188-216, 294-295).
 */
internal fun openableChecklistSteps(
    steps: List<SettingsChecklistStep>,
    connectedEnvironmentId: String?,
    actions: SettingsActions,
): List<Pair<SettingsChecklistStep, SettingsTarget>> = steps.mapNotNull { step ->
    val target = checklistTarget(step, connectedEnvironmentId)
    if (actions.canOpen(target)) step to target else null
}

/** Where a checklist step leads (MobileSetupChecklistSection.tsx:188-216). */
internal fun checklistTarget(
    step: SettingsChecklistStep,
    connectedEnvironmentId: String? = null,
): SettingsTarget = when (step) {
    SettingsChecklistStep.PAIR_MACHINE -> SettingsTarget.PairMachine(ConnectHubIntent.HUB)
    SettingsChecklistStep.COMPUTER_USE ->
        if (!connectedEnvironmentId.isNullOrBlank()) {
            SettingsTarget.EnvironmentDetail(connectedEnvironmentId)
        } else {
            SettingsTarget.Page(SettingsRoute.PAIRED_HOSTS)
        }
    else -> SettingsChecklist.routeFor(step)?.let { SettingsTarget.Page(it) } ?: SettingsTarget.PairMachine(ConnectHubIntent.HUB)
}

private const val MEMORY_ROW_PREFIX = "memory-"
