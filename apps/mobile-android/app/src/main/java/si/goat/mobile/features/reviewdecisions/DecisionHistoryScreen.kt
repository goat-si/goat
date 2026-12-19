package si.goat.mobile.features.reviewdecisions

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.automirrored.outlined.KeyboardArrowRight
import androidx.compose.material.icons.filled.FilterList
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.FilterList
import androidx.compose.material.icons.outlined.Schedule
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.ui.window.Dialog
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

private enum class FilterSubmenu { ROOT, ENVIRONMENTS, PROJECTS }

/**
 * Decision history screen for `SettingsDecisionInbox`.
 *
 * RN truth:
 * - apps/mobile/src/features/settings/SettingsDecisionInboxRouteScreen.tsx:61-245
 * - apps/mobile/src/features/settings/components/SettingsEnvironmentFilterHeader.tsx:128-229
 */
@Composable
fun DecisionHistoryScreen(
    viewModel: ReviewAndDecisionsViewModel,
    onBack: () -> Unit,
    onPairMachine: (() -> Unit)?,
    modifier: Modifier = Modifier,
) {
    DisposableEffect(viewModel) {
        viewModel.enterHistory()
        onDispose { viewModel.leaveHistory() }
    }
    val state by viewModel.uiState.collectAsState()
    val history = state.history
    val colors = GoatTheme.colors
    Column(modifier = modifier.fillMaxSize().background(colors.screen)) {
        Row(
            modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = onBack, modifier = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp)) {
                Icon(Icons.AutoMirrored.Outlined.ArrowBack, contentDescription = "Back", tint = colors.foreground)
            }
            Text(
                DecisionHistoryFormat.SCREEN_TITLE,
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
                modifier = Modifier.weight(1f).padding(start = 4.dp),
            )
            EnvironmentFilter(
                history = history,
                onSelectAll = viewModel::selectAllHistoryEnvironments,
                onToggleEnvironment = viewModel::toggleHistoryEnvironment,
                onSelectProject = viewModel::selectHistoryProject,
            )
        }
        Column(
            modifier = Modifier.fillMaxSize().verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp).padding(top = 16.dp, bottom = 36.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) content@{
            if (history.sections.isEmpty()) {
                if (history.environments.isEmpty()) {
                    Text(
                        "Pair a machine to see the decisions its agents ask for.",
                        fontSize = 16.sp, color = colors.foregroundMuted,
                    )
                    if (onPairMachine != null) {
                        HistoryButton("Pair a machine", onClick = onPairMachine)
                    }
                } else {
                    Text(
                        "Decisions show here when a paired machine is connected.",
                        fontSize = 16.sp, color = colors.foregroundMuted,
                    )
                }
                return@content
            }
            Text(DecisionHistoryFormat.INTRO, fontSize = 14.sp, color = colors.foregroundMuted)
            HistoryButton(
                label = DecisionHistoryFormat.toggleLabel(history.includeClosed),
                onClick = { viewModel.setIncludeClosed(!history.includeClosed) },
            )
            history.sections.forEach { section ->
                val id = section.environment.environmentId
                key(id) {
                    EnvironmentDecisions(section, history.includeClosed) { viewModel.refreshHistory(id) }
                }
            }
        }
    }
}

/**
 * Settings scope filter with Environments and Projects submenus and active icon state.
 * RN: apps/mobile/src/features/settings/components/SettingsEnvironmentFilterHeader.tsx:128-229.
 */
@Composable
private fun EnvironmentFilter(
    history: DecisionHistoryUiState,
    onSelectAll: () -> Unit,
    onToggleEnvironment: (String) -> Unit,
    onSelectProject: (String?) -> Unit,
) {
    val colors = GoatTheme.colors
    var openMenu by remember { mutableStateOf<FilterSubmenu?>(null) }
    val active = history.hasActiveFilter

    Box {
        IconButton(
            onClick = { openMenu = FilterSubmenu.ROOT },
            modifier = Modifier
                .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                .then(
                    if (active) Modifier.background(colors.primary.copy(alpha = 0.14f), CircleShape) else Modifier,
                )
                .semantics {
                    contentDescription = "Filter settings environments and projects"
                    selected = active
                    stateDescription = if (active) "Active filter" else "All environments and projects"
                },
        ) {
            Icon(
                imageVector = if (active) Icons.Filled.FilterList else Icons.Outlined.FilterList,
                contentDescription = null,
                tint = if (active) colors.primary else colors.foreground,
            )
        }
        if (openMenu != null) {
            Dialog(
                onDismissRequest = {
                    if (openMenu == FilterSubmenu.ROOT) openMenu = null else openMenu = FilterSubmenu.ROOT
                },
            ) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(colors.card, RoundedCornerShape(GoatTokens.CardRadius))
                        .border(1.dp, colors.border, RoundedCornerShape(GoatTokens.CardRadius))
                        .padding(vertical = 8.dp),
                ) {
                    when (openMenu) {
                        FilterSubmenu.ROOT -> {
                            Text(
                                text = "Settings scope",
                                style = MaterialTheme.typography.labelMedium,
                                color = colors.foregroundMuted,
                                modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                            )
                            SubmenuEntryRow(label = history.environmentSummary) {
                                openMenu = FilterSubmenu.ENVIRONMENTS
                            }
                            SubmenuEntryRow(label = history.selectedProjectLabel) {
                                openMenu = FilterSubmenu.PROJECTS
                            }
                        }
                        FilterSubmenu.ENVIRONMENTS -> {
                            SubmenuBackItem(title = history.environmentSummary) { openMenu = FilterSubmenu.ROOT }
                            FilterCheckItem("All connected environments", history.selectedIds == null) {
                                openMenu = null
                                onSelectAll()
                            }
                            history.environments.filter { it.connected }.forEach { machine ->
                                FilterCheckItem(
                                    label = machine.label,
                                    checked = history.selectedIds == null || machine.environmentId in history.selectedIds,
                                ) {
                                    openMenu = null
                                    onToggleEnvironment(machine.environmentId)
                                }
                            }
                        }
                        FilterSubmenu.PROJECTS -> {
                            SubmenuBackItem(title = history.selectedProjectLabel) { openMenu = FilterSubmenu.ROOT }
                            FilterCheckItem("All projects", history.selectedProjectKey == null) {
                                openMenu = null
                                onSelectProject(null)
                            }
                            history.selectableProjects.forEach { project ->
                                FilterCheckItem(
                                    label = DecisionHistoryFormat.projectMenuLabel(project),
                                    checked = history.selectedProjectKey == project.key,
                                ) {
                                    openMenu = null
                                    onSelectProject(project.key)
                                }
                            }
                        }
                        null -> Unit
                    }
                }
            }
        }
    }
}

@Composable
private fun SubmenuEntryRow(label: String, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .clickable(onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Text(label, fontSize = 15.sp, color = colors.foreground, modifier = Modifier.weight(1f))
        Icon(
            Icons.AutoMirrored.Outlined.KeyboardArrowRight,
            contentDescription = null,
            tint = colors.foregroundMuted,
        )
    }
}

@Composable
private fun SubmenuBackItem(title: String, onBack: () -> Unit) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .clickable(onClick = onBack)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Icon(Icons.AutoMirrored.Outlined.ArrowBack, contentDescription = "Back", tint = colors.foregroundMuted)
        Text(title, color = colors.foregroundMuted, style = MaterialTheme.typography.labelLarge)
    }
}

@Composable
private fun FilterCheckItem(label: String, checked: Boolean, onClick: () -> Unit) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .clickable(onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 12.dp)
            .semantics { selected = checked },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Text(label, fontSize = 15.sp, color = colors.foreground, modifier = Modifier.weight(1f))
        if (checked) {
            Icon(Icons.Outlined.Check, contentDescription = null, tint = colors.foreground)
        }
    }
}

/** apps/mobile/src/features/settings/SettingsDecisionInboxRouteScreen.tsx:138-245. */
@Composable
private fun EnvironmentDecisions(section: DecisionHistorySection, includeClosed: Boolean, onRefresh: () -> Unit) {
    val colors = GoatTheme.colors
    val page = section.page
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            section.environment.label,
            style = MaterialTheme.typography.titleMedium,
            color = colors.foreground,
            modifier = Modifier.semantics { heading() },
        )
        Column(
            modifier = Modifier.fillMaxWidth().background(colors.card, RoundedCornerShape(GoatTokens.CardRadius))
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            HistoryButton(label = "Refresh", onClick = onRefresh, enabled = !section.loading)
            section.error?.let { HistoryAlert(it) }
            page?.unavailableHosts?.forEach { HistoryAlert("${it.host}: ${it.message}") }
            if (page == null) {
                if (section.error != null) {
                    if (section.error != DecisionHistoryFormat.LOAD_ERROR_FALLBACK) {
                        Text(
                            DecisionHistoryFormat.LOAD_ERROR_FALLBACK,
                            fontSize = 16.sp,
                            color = colors.foregroundMuted,
                        )
                    }
                } else if (section.loading) {
                    Text(
                        "Loading decisions…", fontSize = 14.sp, color = colors.foregroundMuted,
                        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                    )
                }
            } else if (page.items.isEmpty()) {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(DecisionHistoryFormat.emptyTitle(includeClosed), fontSize = 16.sp, color = colors.foreground)
                    Text(DecisionHistoryFormat.emptyBody(includeClosed), fontSize = 14.sp, color = colors.foregroundMuted)
                }
            } else {
                page.items.forEach { record ->
                    key(record.environmentId ?: section.environment.environmentId, record.host, record.id) {
                        DecisionRow(record)
                    }
                }
            }
            if (page?.truncated == true) {
                Text("Some decisions are not shown.", fontSize = 14.sp, color = colors.foregroundMuted)
            }
        }
    }
}

@Composable
private fun HistoryAlert(message: String) {
    Text(
        message, fontSize = 14.sp, color = GoatTheme.colors.danger,
        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Assertive },
    )
}

/**
 * Inbox header clock button mounted by lane A2, gated on `navigator.canOpen(GoatRouteName.SettingsDecisionInbox)`.
 * RN: apps/mobile/src/features/workspace/InboxTabScreen.tsx:385.
 */
@Composable
fun DecisionHistoryClockButton(onClick: () -> Unit, modifier: Modifier = Modifier) {
    val colors = GoatTheme.colors
    IconButton(onClick = onClick, modifier = modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp)) {
        Icon(
            imageVector = Icons.Outlined.Schedule,
            contentDescription = DecisionHistoryFormat.CLOCK_ACCESSIBILITY_LABEL,
            tint = colors.foreground,
        )
    }
}

@Composable
private fun HistoryButton(label: String, onClick: () -> Unit, enabled: Boolean = true) {
    val colors = GoatTheme.colors
    Button(
        onClick = onClick,
        enabled = enabled,
        modifier = Modifier.heightIn(min = 48.dp).semantics { contentDescription = label },
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        colors = ButtonDefaults.buttonColors(
            containerColor = colors.secondarySurface,
            contentColor = colors.foreground,
            disabledContainerColor = colors.secondarySurface,
            disabledContentColor = colors.foregroundMuted,
        ),
    ) {
        Text(label, fontSize = 14.sp)
    }
}

@Composable
private fun DecisionRow(record: DecisionRecord) {
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier.fillMaxWidth().padding(top = 8.dp).semantics { contentDescription = record.title },
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Text(record.title, fontSize = 18.sp, color = colors.foreground)
        if (!record.context.isNullOrBlank()) {
            Text(record.context, fontSize = 14.sp, color = colors.foregroundMuted)
        }
        Text(DecisionHistoryFormat.metaLine(record), fontSize = 14.sp, color = colors.foregroundMuted)
        if (record.pendingQuestions.isNotEmpty()) {
            record.pendingQuestions.forEach { question ->
                Text(question.text, fontSize = 15.sp, color = colors.foreground)
                question.options.forEach { option ->
                    val line = if (option.description.isNullOrBlank()) option.label else "${option.label}: ${option.description}"
                    Text(line, fontSize = 14.sp, color = colors.foregroundMuted)
                }
            }
        } else {
            DecisionHistoryFormat.optionLines(record).forEach { line ->
                Text(line, fontSize = 14.sp, color = colors.foregroundMuted)
            }
        }
        DecisionHistoryFormat.answerLine(record)?.let { answer ->
            Text(answer, fontSize = 15.sp, color = colors.foreground)
        }
        DecisionHistoryFormat.expiresLine(record)?.let { expires ->
            Text(expires, fontSize = 14.sp, color = colors.foregroundMuted)
        }
    }
}
