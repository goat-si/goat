package si.goat.mobile.features.inbox

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowLeft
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
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.designsystem.components.GoatHeaderCircleButton
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.prs.review.ReviewAndDecisionsViewModel
import si.goat.mobile.features.bots.RoutedMarkdown
import si.goat.mobile.designsystem.l10n.appCopy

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
    val state by viewModel.uiState.collectAsStateWithLifecycle()
    val history = state.history
    val colors = GoatTheme.colors
    Column(
        modifier = modifier
            .fillMaxSize()
            .background(colors.screen)
            .statusBarsPadding(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 56.dp)
                .padding(horizontal = 12.dp, vertical = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            GoatHeaderCircleButton(
                icon = Icons.AutoMirrored.Rounded.KeyboardArrowLeft,
                contentDescription = stringResource(R.string.review_decisions_back),
                onClick = onBack,
            )
            Text(
                stringResource(R.string.review_decisions_title),
                style = MaterialTheme.typography.titleLarge.copy(
                    fontSize = 18.sp,
                    fontWeight = FontWeight.SemiBold,
                ),
                color = colors.foreground,
                textAlign = TextAlign.Center,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier
                    .weight(1f)
                    .padding(horizontal = 8.dp)
                    .semantics { heading() },
            )
            EnvironmentFilter(history, viewModel::selectAllHistoryEnvironments, viewModel::toggleHistoryEnvironment)
        }
        Column(
            modifier = Modifier
                .fillMaxSize()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp)
                .padding(top = 12.dp, bottom = 36.dp),
            verticalArrangement = Arrangement.spacedBy(16.dp),
        ) content@{
            if (history.sections.isEmpty()) {
                if (history.environments.isEmpty()) {
                    Text(
                        stringResource(R.string.review_decisions_pair_prompt),
                        fontSize = 16.sp, color = colors.foregroundMuted,
                    )
                    HistoryButton(stringResource(R.string.review_decisions_pair_action), onClick = onPairMachine)
                } else {
                    Text(
                        stringResource(R.string.review_decisions_connect_prompt),
                        fontSize = 16.sp, color = colors.foregroundMuted,
                    )
                }
                return@content
            }
            Text(
                stringResource(R.string.review_decisions_intro),
                fontSize = 14.sp,
                lineHeight = 20.sp,
                color = colors.foregroundMuted,
            )
            HistoryButton(
                label = stringResource(
                    if (history.includeClosed) R.string.review_decisions_show_open_only
                    else R.string.review_decisions_show_answered_expired,
                ),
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
        GoatHeaderCircleButton(
            icon = Icons.Outlined.FilterList,
            contentDescription = stringResource(R.string.review_decisions_filter_a11y),
            onClick = { expanded = true },
        )
        DropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }, containerColor = colors.card) {
            EnvironmentItem(stringResource(R.string.review_decisions_all_connected), history.selectedIds == null) {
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
            style = MaterialTheme.typography.bodyMedium.copy(
                fontSize = 14.sp,
                fontWeight = FontWeight.Medium,
            ),
            color = colors.foregroundMuted,
            modifier = Modifier
                .padding(horizontal = 4.dp)
                .semantics { heading() },
        )
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .background(colors.card, RoundedCornerShape(GoatTokens.PairingCardRadius))
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            HistoryButton(label = stringResource(R.string.review_decisions_refresh), onClick = onRefresh, enabled = !section.loading)
            section.error?.let { HistoryAlert(it) }
            page?.unavailableHosts?.forEach { HistoryAlert("${it.host}: ${it.message}") }
            if (page == null) {
                if (section.loading) {
                    Column(
                        modifier = Modifier.padding(vertical = 4.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Box(
                            modifier = Modifier
                                .fillMaxWidth(0.4f)
                                .height(14.dp)
                                .clip(CircleShape)
                                .background(colors.secondarySurface),
                        )
                        Box(
                            modifier = Modifier
                                .fillMaxWidth(0.75f)
                                .height(12.dp)
                                .clip(CircleShape)
                                .background(colors.secondarySurface),
                        )
                        Text(
                            stringResource(R.string.review_decisions_loading), fontSize = 14.sp, color = colors.foregroundMuted,
                            modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
                        )
                    }
                }
            } else if (page.items.isEmpty()) {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        stringResource(
                            if (includeClosed) R.string.review_decisions_empty_all_title
                            else R.string.review_decisions_empty_open_title,
                        ),
                        fontSize = 16.sp,
                        fontWeight = FontWeight.Medium,
                        color = colors.foreground,
                    )
                    Text(
                        stringResource(
                            if (includeClosed) R.string.review_decisions_empty_all_body
                            else R.string.review_decisions_empty_open_body,
                        ),
                        fontSize = 14.sp,
                        color = colors.foregroundMuted,
                    )
                }
            } else {
                page.items.forEach { record ->
                    key(record.environmentId ?: section.environment.environmentId, record.host, record.id) {
                        Box(Modifier.fillMaxWidth().height(0.5.dp).background(colors.divider))
                        DecisionRow(record)
                    }
                }
            }
            if (page?.truncated == true) {
                Text(stringResource(R.string.review_decisions_some_hidden), fontSize = 14.sp, color = colors.foregroundMuted)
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
            contentDescription = stringResource(R.string.review_decisions_history_a11y),
            tint = colors.foreground,
        )
    }
}

@Composable
private fun HistoryButton(label: String, onClick: () -> Unit, enabled: Boolean = true) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Button(
        onClick = onClick,
        enabled = enabled,
        modifier = Modifier
            .heightIn(min = 48.dp)
            .semantics { contentDescription = label },
        shape = CircleShape,
        contentPadding = PaddingValues(horizontal = 18.dp, vertical = 10.dp),
        colors = ButtonDefaults.buttonColors(
            containerColor = colors.secondarySurface,
            contentColor = colors.foreground,
            disabledContainerColor = colors.secondarySurface,
            disabledContentColor = colors.foregroundMuted,
        ),
        elevation = ButtonDefaults.buttonElevation(defaultElevation = 0.dp, pressedElevation = 0.dp),
    ) {
        Text(tr.phrase(label), fontSize = 14.sp, fontWeight = FontWeight.Medium)
    }
}

@Composable
private fun DecisionRow(record: DecisionRecord) {
    val tr = appCopy()
    val colors = GoatTheme.colors
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .semantics { contentDescription = record.title },
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Text(
            record.title,
            fontSize = 17.sp,
            lineHeight = 23.sp,
            fontWeight = FontWeight.SemiBold,
            color = colors.foreground,
        )
        if (!record.context.isNullOrBlank()) {
            RoutedMarkdown(record.context, record.environmentId)
        }
        Text(DecisionHistoryFormat.metaLine(record).split(" · ").joinToString(" · ") { tr.phrase(it) }, fontSize = 14.sp, color = colors.foregroundMuted)
        if (record.pendingQuestions.isNotEmpty()) {
            record.pendingQuestions.forEach { question ->
                Spacer(Modifier.height(4.dp))
                Text(question.text, fontSize = 15.sp, lineHeight = 21.sp, color = colors.foreground)
                question.options.forEach { option ->
                    val line = if (option.description.isNullOrBlank()) option.label else "${option.label}: ${option.description}"
                    Text(line, fontSize = 14.sp, lineHeight = 20.sp, color = colors.foregroundMuted)
                }
            }
        } else {
            DecisionHistoryFormat.optionLines(record).forEach { line ->
                Text(line, fontSize = 14.sp, lineHeight = 20.sp, color = colors.foregroundMuted)
            }
        }
        DecisionHistoryFormat.answerLine(record)?.let { answer ->
            Text(tr(answer), fontSize = 15.sp, color = colors.foreground)
        }
        DecisionHistoryFormat.expiresLine(record)?.let { expires ->
            Text(tr(expires), fontSize = 14.sp, color = colors.foregroundMuted)
        }
    }
}
