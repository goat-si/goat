package si.goat.mobile.features.reviewdecisions

import androidx.compose.foundation.background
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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.Check
import androidx.compose.material.icons.outlined.FilterList
import androidx.compose.material.icons.outlined.Schedule
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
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
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

/** apps/mobile/src/features/settings/SettingsDecisionInboxRouteScreen.tsx:61-117. */
@Composable
fun DecisionHistoryScreen(
    viewModel: ReviewAndDecisionsViewModel,
    onBack: () -> Unit,
    onPairMachine: () -> Unit,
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
            EnvironmentFilter(history, viewModel::selectAllHistoryEnvironments, viewModel::toggleHistoryEnvironment)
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
                    HistoryButton("Pair a machine", onClick = onPairMachine)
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

/** apps/mobile/src/features/settings/components/SettingsEnvironmentFilterHeader.tsx:130-172,193-221. */
@Composable
private fun EnvironmentFilter(
    history: DecisionHistoryUiState,
    onSelectAll: () -> Unit,
    onToggle: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    var expanded by remember { mutableStateOf(false) }
    Box {
        IconButton(onClick = { expanded = true }) {
            Icon(
                Icons.Outlined.FilterList,
                contentDescription = "Filter settings environments and projects",
                tint = colors.foreground,
            )
        }
        DropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }, containerColor = colors.card) {
            EnvironmentItem("All connected environments", history.selectedIds == null) {
                expanded = false
                onSelectAll()
            }
            history.environments.filter { it.connected }.forEach { machine ->
                EnvironmentItem(machine.label, history.selectedIds?.contains(machine.environmentId) != false) {
                    expanded = false
                    onToggle(machine.environmentId)
                }
            }
        }
    }
}

@Composable
private fun EnvironmentItem(label: String, checked: Boolean, onClick: () -> Unit) {
    DropdownMenuItem(
        text = { Text(label, color = GoatTheme.colors.foreground) },
        trailingIcon = {
            if (checked) Icon(Icons.Outlined.Check, contentDescription = null, tint = GoatTheme.colors.foreground)
        },
        modifier = Modifier.semantics { selected = checked },
        onClick = onClick,
    )
}

/** apps/mobile/src/features/settings/SettingsDecisionInboxRouteScreen.tsx:138-244. */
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
                if (section.loading) {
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
