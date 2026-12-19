package si.goat.mobile.features.settingssuite

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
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

/** RN-parity Settings list. Entry contract: opened from the account avatar menu (RN AccountMenuPopover: Account, Paired hosts, Pull requests, Media Studio, Usage, divider, Settings, Pair a machine), never from Library. */
@Composable
fun SettingsHubScreen(viewModel: SettingsSuiteViewModel, modifier: Modifier = Modifier, onOpenExternalUrl: (String) -> Unit = {}, onOpenDiagnostics: () -> Unit = {}, onPairMachine: () -> Unit = {}) {
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    LaunchedEffect(Unit) { if (state.loadState is SettingsSuiteLoadState.Idle) viewModel.load() }
    if (state.backStack.isNotEmpty()) {
        SettingsSubScreen(viewModel, state.backStack.last(), modifier, onOpenExternalUrl, onOpenDiagnostics, onPairMachine)
        return
    }
    val colors = GoatTheme.colors
    var scopeOpen by remember { mutableStateOf(false) }
    Column(modifier.fillMaxSize().windowInsetsPadding(WindowInsets.statusBars).navigationBarsPadding().imePadding()) {
        Row(Modifier.fillMaxWidth().padding(start = 16.dp), verticalAlignment = Alignment.CenterVertically) {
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
                LazyColumn(contentPadding = PaddingValues(16.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
                    if (SettingsChecklist.visibleWhenQuery(state.query) && steps.isNotEmpty()) item {
                        var expanded by remember { mutableStateOf(false) }
                        Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) {
                            Column(Modifier.fillMaxWidth().padding(16.dp)) {
                                Text(SettingsChecklist.HEADER, style = MaterialTheme.typography.titleMedium)
                                Text(SettingsChecklist.progress(steps.count(::completed), steps.size), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                                if (expanded) steps.forEach { step ->
                                    Column(Modifier.fillMaxWidth().clickable { SettingsChecklist.routeFor(step)?.let(viewModel::open) ?: onPairMachine() }.padding(vertical = 8.dp)) {
                                        Text(step.title, style = MaterialTheme.typography.bodyLarge)
                                        Text(step.description, style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted)
                                        Text(SettingsChecklist.status(completed(step), skipped = false).label, style = MaterialTheme.typography.labelMedium)
                                    }
                                }
                                TextButton(onClick = { expanded = !expanded }) { Text(if (expanded) SettingsChecklist.HIDE else SettingsChecklist.SHOW) }
                            }
                        }
                    }
                    if (state.hubSections.isEmpty()) item { Column { Text(SettingsSearch.EMPTY_TITLE, style = MaterialTheme.typography.titleMedium); Text(SettingsSearch.emptyDetail(state.query), style = MaterialTheme.typography.bodySmall, color = colors.foregroundMuted) } }
                    state.hubSections.forEach { section -> item {
                        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            section.section.title?.let { Text(it, style = MaterialTheme.typography.labelLarge, color = colors.foregroundMuted) }
                            Surface(color = colors.card, shape = RoundedCornerShape(GoatTokens.SheetRadius)) { Column {
                                section.rows.forEachIndexed { index, row ->
                                    if (index > 0) HorizontalDivider(color = colors.divider)
                                    SettingsHubRowItem(row) { row.externalUrl?.let(onOpenExternalUrl) ?: row.route?.let(viewModel::open) }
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
        Text(row.label, Modifier.weight(1f), style = MaterialTheme.typography.bodyLarge, color = colors.foreground)
        row.value?.let { Text(it, Modifier.widthIn(max = 140.dp), style = MaterialTheme.typography.bodyMedium, color = colors.foregroundMuted, maxLines = 1, overflow = TextOverflow.Ellipsis) }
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
