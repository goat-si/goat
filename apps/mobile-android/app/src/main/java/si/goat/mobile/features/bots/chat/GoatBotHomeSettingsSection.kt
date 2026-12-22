package si.goat.mobile.features.bots.chat

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.Chat
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.Book
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.Memory
import androidx.compose.material.icons.outlined.Tune
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.designsystem.theme.GoatTheme
import si.goat.mobile.designsystem.theme.GoatTokens
import si.goat.mobile.features.bots.rememberBotText
import si.goat.mobile.features.bots.work.BotHomeWorkSection
import java.util.Locale

/**
 * Bot Home Settings & Connected Computers summary cards matching RN `MobileBotWork.tsx` /
 * `MobileBotStatusCard.tsx` / `mobileBotComputerItems.tsx`: surfaces model, instructions/purpose,
 * memory/notes count, and connected computers with real icons and zero dead controls.
 */
@Composable
internal fun GoatBotHomeSettingsAndComputers(
    snapshot: GoatBotFullSnapshot?,
    botName: String,
    onOpenSettings: (() -> Unit)?,
    onOpenLibrary: () -> Unit,
    onPairComputer: (() -> Unit)?,
    onManageComputers: (() -> Unit)?,
    onOpenChannels: (() -> Unit)? = null,
) {
    if (snapshot == null) return
    val colors = GoatTheme.colors
    val modelLabel = snapshot.selectedModel?.modelLabel?.takeIf { it.isNotBlank() }
        ?: snapshot.selectedModel?.modelId?.takeIf { it.isNotBlank() }
    val purpose = snapshot.botPurpose?.trim()?.takeIf { it.isNotEmpty() }
    val notesCount = snapshot.memoryNotes.size
    val filesCount = snapshot.libraryFiles.size
    val hasProfileInfo = onOpenChannels != null || modelLabel != null || purpose != null || onOpenSettings != null || notesCount > 0 || filesCount > 0

    Column(verticalArrangement = Arrangement.spacedBy(16.dp)) {
        if (hasProfileInfo) {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    text = stringResource(R.string.bot_home_settings_heading),
                    style = MaterialTheme.typography.titleMedium,
                    color = colors.foreground,
                    modifier = Modifier.semantics { heading() },
                )
                Surface(
                    modifier = Modifier.fillMaxWidth(),
                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                    color = colors.groupedCard,
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    tonalElevation = 0.dp,
                    shadowElevation = 0.dp,
                ) {
                    Column(modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp)) {
                        var rowCount = 0
                        if (modelLabel != null) {
                            BotHomeInfoRow(
                                icon = Icons.Outlined.Memory,
                                title = stringResource(R.string.bot_home_model_label),
                                value = modelLabel,
                                onClick = onOpenSettings,
                            )
                            rowCount++
                        }
                        if (purpose != null) {
                            if (rowCount > 0) HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                            BotHomeInfoRow(
                                icon = Icons.Outlined.Tune,
                                title = stringResource(R.string.bot_home_instructions_label),
                                subtitle = purpose,
                                onClick = onOpenSettings,
                            )
                            rowCount++
                        }
                        if (rowCount > 0) HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                        BotHomeInfoRow(
                            icon = Icons.Outlined.Book,
                            title = stringResource(R.string.bot_home_memory_notes_label),
                            value = if (notesCount > 0 || filesCount > 0) {
                                stringResource(R.string.bot_home_notes_files_count, notesCount, filesCount)
                            } else {
                                stringResource(R.string.bot_home_open_library)
                            },
                            onClick = onOpenLibrary,
                        )
                        if (onOpenChannels != null) {
                            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                            BotHomeInfoRow(
                                icon = Icons.AutoMirrored.Outlined.Chat,
                                title = rememberBotText().of("Channels", "채널"),
                                value = rememberGoatBotChannelsStatus(snapshot),
                                onClick = onOpenChannels,
                            )
                        }
                        if (onOpenSettings != null) {
                            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                            BotHomeInfoRow(
                                icon = Icons.Outlined.Tune,
                                title = if (snapshot.isMember) {
                                    stringResource(R.string.bot_home_edit_bot)
                                } else {
                                    stringResource(R.string.bot_home_open_bot_settings, botName)
                                },
                                onClick = onOpenSettings,
                            )
                        }
                    }
                }
            }
        }

        BotHomeWorkSection()

        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text(
                text = stringResource(R.string.bot_home_connected_computers),
                style = MaterialTheme.typography.titleMedium,
                color = colors.foreground,
                modifier = Modifier.semantics { heading() },
            )
            Surface(
                modifier = Modifier.fillMaxWidth(),
                shape = RoundedCornerShape(GoatTokens.CardRadius),
                color = colors.groupedCard,
                border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                tonalElevation = 0.dp,
                shadowElevation = 0.dp,
            ) {
                Column(modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp)) {
                    val statusText = if (snapshot.isOnline) {
                        stringResource(R.string.bot_home_computer_online)
                    } else {
                        stringResource(R.string.bot_home_computer_offline)
                    }
                    val countSuffix = snapshot.computersCount?.takeIf { it > 1 }?.let { count ->
                        " · " + pluralStringResource(R.plurals.bot_home_computers_total, count, count)
                    }.orEmpty()
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = GoatTokens.MinTouchTarget)
                            .then(
                                if (onManageComputers != null) {
                                    Modifier.clickable(role = Role.Button, onClick = onManageComputers)
                                } else {
                                    Modifier
                                },
                            )
                            .padding(vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Computer,
                            contentDescription = null,
                            tint = colors.foregroundMuted,
                            modifier = Modifier.size(18.dp),
                        )
                        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(
                                text = snapshot.machineName.ifBlank { stringResource(R.string.bot_roster_its_computer) },
                                style = MaterialTheme.typography.bodyMedium,
                                fontWeight = FontWeight.Medium,
                                color = colors.foreground,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                Box(
                                    modifier = Modifier
                                        .size(7.dp)
                                        .clip(CircleShape)
                                        .background(if (snapshot.isOnline) colors.statusOnline else colors.foregroundMuted),
                                )
                                Text(
                                    text = statusText + countSuffix,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = colors.foregroundMuted,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                        }
                        if (onManageComputers != null) {
                            Icon(
                                imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                                contentDescription = null,
                                tint = colors.foregroundMuted,
                                modifier = Modifier.size(18.dp),
                            )
                        }
                    }
                    if (onPairComputer != null) {
                        HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                        BotHomeInfoRow(
                            icon = Icons.Outlined.Computer,
                            title = stringResource(R.string.bot_home_pair_computer),
                            onClick = onPairComputer,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun BotHomeInfoRow(
    icon: ImageVector,
    title: String,
    value: String? = null,
    subtitle: String? = null,
    onClick: (() -> Unit)? = null,
) {
    val colors = GoatTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = GoatTokens.MinTouchTarget)
            .then(if (onClick != null) Modifier.clickable(role = Role.Button, onClick = onClick) else Modifier)
            .padding(vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = colors.foregroundMuted,
            modifier = Modifier.size(18.dp),
        )
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                text = title,
                style = MaterialTheme.typography.bodyMedium,
                color = colors.foreground,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
            if (!subtitle.isNullOrBlank()) {
                Text(
                    text = subtitle,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
        if (!value.isNullOrBlank()) {
            Text(
                text = value,
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        if (onClick != null) {
            Icon(
                imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(18.dp),
            )
        }
    }
}

/**
 * Labeled recent-run indicator strip matching RN `MobileRoutineRunStrip.tsx`:
 * explicit localized `"Recent runs"` / `"최근 실행"` label, distinct geometric shapes
 * (filled circle for confirmed completed, amber diamond for unconfirmed, red square for failed,
 * muted bar for no-update, hollow diamond for in-flight — ZERO letter boxes like S/D/T),
 * and tap-to-inspect detail caption.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun GoatBotRoutineRecentRunsStrip(
    routineId: String,
    runs: List<GoatBotRoutineRecentRun>,
    nowMillis: Long,
) {
    if (runs.isEmpty()) return
    val colors = GoatTheme.colors
    val shown = remember(runs) { runs.take(7).asReversed() }
    var selectedId by remember(routineId) { mutableStateOf<String?>(null) }
    val selected = shown.firstOrNull { it.firingId == selectedId }

    Column(
        modifier = Modifier
            .fillMaxWidth()
            .padding(top = 4.dp)
            .testTag("routine-recent-runs-$routineId"),
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Text(
                text = stringResource(R.string.bot_routine_recent_runs),
                style = MaterialTheme.typography.labelMedium,
                color = colors.foregroundMuted,
            )
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(4.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                shown.forEach { run ->
                    val outcome = GoatBotRoutineFormat.resolveRecentRunOutcome(run)
                    val isSelected = run.firingId == selectedId
                    val outcomeWord = localizedRoutineOutcomeLabel(outcome, quiet = run.quiet && outcome == GoatBotRoutineRunOutcome.COMPLETED)
                    Box(
                        modifier = Modifier
                            .size(GoatTokens.MinTouchTarget)
                            .clip(CircleShape)
                            .background(if (isSelected) colors.card else colors.groupedCard.copy(alpha = 0f))
                            .clickable(role = Role.Button) {
                                selectedId = if (isSelected) null else run.firingId
                            }
                            .semantics { contentDescription = outcomeWord },
                        contentAlignment = Alignment.Center,
                    ) {
                        RoutineRunDotGlyph(outcome = outcome, quiet = run.quiet)
                    }
                }
            }
        }
        if (selected != null) {
            val outcome = GoatBotRoutineFormat.resolveRecentRunOutcome(selected)
            val word = localizedRoutineOutcomeLabel(outcome, quiet = selected.quiet && outcome == GoatBotRoutineRunOutcome.COMPLETED)
            val ago = selected.requestedAtMillis?.let { localizedRoutineAgoText(it, nowMillis) }
            val detail = buildList {
                add(word)
                if (!ago.isNullOrBlank()) add(ago)
                selected.error?.lineSequence()?.firstOrNull()?.trim()?.takeIf { it.isNotEmpty() }?.let(::add)
            }.joinToString(" · ")
            Text(
                text = detail,
                style = MaterialTheme.typography.bodySmall,
                color = when (outcome) {
                    GoatBotRoutineRunOutcome.FAILED -> colors.danger
                    GoatBotRoutineRunOutcome.UNCONFIRMED -> colors.warning
                    else -> colors.foregroundMuted
                },
            )
        }
    }
}

@Composable
private fun RoutineRunDotGlyph(outcome: GoatBotRoutineRunOutcome, quiet: Boolean) {
    val colors = GoatTheme.colors
    when {
        quiet && outcome == GoatBotRoutineRunOutcome.COMPLETED -> Box(
            modifier = Modifier
                .width(10.dp)
                .height(3.dp)
                .clip(RoundedCornerShape(2.dp))
                .background(colors.foregroundMuted),
        )
        outcome == GoatBotRoutineRunOutcome.COMPLETED -> Box(
            modifier = Modifier
                .size(9.dp)
                .clip(CircleShape)
                .background(colors.foreground),
        )
        outcome == GoatBotRoutineRunOutcome.FAILED -> Box(
            modifier = Modifier
                .size(9.dp)
                .clip(RoundedCornerShape(2.dp))
                .background(colors.danger),
        )
        outcome == GoatBotRoutineRunOutcome.UNCONFIRMED -> Box(
            modifier = Modifier
                .size(8.dp)
                .rotate(45f)
                .clip(RoundedCornerShape(1.5.dp))
                .background(colors.warning),
        )
        outcome == GoatBotRoutineRunOutcome.RUNNING -> Box(
            modifier = Modifier
                .size(8.dp)
                .rotate(45f)
                .border(1.5.dp, colors.focus, RoundedCornerShape(1.5.dp)),
        )
        else -> Box(
            modifier = Modifier
                .size(9.dp)
                .border(1.5.dp, colors.foregroundMuted, RoundedCornerShape(2.dp)),
        )
    }
}

@Composable
internal fun localizedRoutineOutcomeLabel(outcome: GoatBotRoutineRunOutcome, quiet: Boolean = false): String = when {
    quiet && outcome == GoatBotRoutineRunOutcome.COMPLETED -> stringResource(R.string.bot_routine_status_no_update)
    outcome == GoatBotRoutineRunOutcome.COMPLETED -> stringResource(R.string.bot_routine_status_completed)
    outcome == GoatBotRoutineRunOutcome.UNCONFIRMED -> stringResource(R.string.bot_routine_status_unconfirmed)
    outcome == GoatBotRoutineRunOutcome.FAILED -> stringResource(R.string.bot_routine_status_failed)
    outcome == GoatBotRoutineRunOutcome.RUNNING -> stringResource(R.string.bot_routine_status_running)
    else -> stringResource(R.string.bot_routine_status_never)
}
