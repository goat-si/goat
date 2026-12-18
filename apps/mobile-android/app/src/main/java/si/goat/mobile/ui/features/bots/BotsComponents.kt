package si.goat.mobile.ui.features.bots

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.PlayArrow
import androidx.compose.material.icons.outlined.Schedule
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.BotRunStatus
import si.goat.mobile.core.BotScheduleOutcome
import si.goat.mobile.core.BotScheduleSummary
import si.goat.mobile.core.BotSummary
import si.goat.mobile.ui.components.GoatSemanticBadge
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

@Composable
internal fun BotRosterCard(
    bot: BotSummary,
    onOpenThread: () -> Unit,
    onQuickPrompt: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val (statusColor, statusSurface, statusLabel) = when (bot.status) {
        BotRunStatus.RUNNING -> Triple(colors.statusOnline, colors.statusOnlineSurface, "Running")
        BotRunStatus.ONLINE -> Triple(colors.statusOnline, colors.statusOnlineSurface, "Online")
        BotRunStatus.NEEDS_ATTENTION -> Triple(colors.attention, colors.attentionSurface, "Needs you")
        BotRunStatus.IDLE -> Triple(colors.foregroundMuted, colors.groupedCard, "Idle")
        BotRunStatus.OFFLINE -> Triple(colors.foregroundTertiary, colors.groupedCard, "Offline")
    }

    Surface(
        onClick = onOpenThread,
        shape = RoundedCornerShape(GoatTokens.CardRadius),
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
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
                        painter = painterResource(R.drawable.ic_goat_bots),
                        contentDescription = null,
                        tint = colors.foreground,
                        modifier = Modifier.size(20.dp),
                    )
                }

                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(
                            text = bot.name,
                            style = MaterialTheme.typography.titleMedium,
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                        if (!bot.isOwnedByMe) {
                            GoatSemanticBadge(
                                label = "Shared",
                                containerColor = colors.groupedCard,
                                contentColor = colors.foregroundMuted,
                            )
                        }
                    }
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Box(
                            modifier = Modifier
                                .size(7.dp)
                                .clip(CircleShape)
                                .background(statusColor),
                        )
                        Text(
                            text = "${bot.environmentName} · ${bot.statusDetail}",
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }

                GoatSemanticBadge(
                    label = statusLabel,
                    containerColor = statusSurface,
                    contentColor = statusColor,
                )
            }

            if (bot.roleSummary.isNotBlank()) {
                Text(
                    text = bot.roleSummary,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.foregroundMuted,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }

            if (bot.schedules.isNotEmpty()) {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    bot.schedules.forEach { schedule ->
                        BotScheduleRow(schedule = schedule)
                    }
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = "${bot.defaultModelLabel} · ${bot.activeThreadCount} active",
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundTertiary,
                    modifier = Modifier.weight(1f),
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                OutlinedButton(
                    onClick = onQuickPrompt,
                    shape = RoundedCornerShape(12.dp),
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier.height(GoatTokens.MinTouchTarget),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.PlayArrow,
                        contentDescription = null,
                        tint = colors.foreground,
                        modifier = Modifier.size(16.dp),
                    )
                    Text(
                        text = "Quick prompt",
                        color = colors.foreground,
                        style = MaterialTheme.typography.labelMedium,
                        modifier = Modifier.padding(start = 4.dp),
                    )
                }
            }
        }
    }
}

@Composable
private fun BotScheduleRow(schedule: BotScheduleSummary) {
    val colors = GoatTheme.colors
    val (outcomeBg, outcomeFg, outcomeText) = when (schedule.lastOutcome) {
        BotScheduleOutcome.SUCCESS -> Triple(colors.statusOnlineSurface, colors.statusOnline, "OK")
        BotScheduleOutcome.RUNNING -> Triple(colors.statusOnlineSurface, colors.statusOnline, "Running")
        BotScheduleOutcome.FAILED -> Triple(colors.dangerSurface, colors.danger, "Failed")
        BotScheduleOutcome.PAUSED -> Triple(colors.groupedCard, colors.foregroundTertiary, "Paused")
    }

    Surface(
        shape = RoundedCornerShape(10.dp),
        color = colors.groupedCard,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Icon(
                imageVector = Icons.Outlined.Schedule,
                contentDescription = null,
                tint = colors.foregroundMuted,
                modifier = Modifier.size(15.dp),
            )
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = schedule.name,
                    style = MaterialTheme.typography.labelMedium,
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = "${schedule.cadenceLabel} · next ${schedule.nextRunLabel}",
                    style = GoatTokens.TabularNumericStyle,
                    color = colors.foregroundMuted,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            GoatSemanticBadge(
                label = outcomeText,
                containerColor = outcomeBg,
                contentColor = outcomeFg,
            )
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun BotQuickPromptSheet(
    bot: BotSummary,
    promptText: String,
    isLaunching: Boolean,
    errorMessage: String?,
    onPromptChange: (String) -> Unit,
    onLaunch: () -> Unit,
    onDismiss: () -> Unit,
) {
    val colors = GoatTheme.colors
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = colors.card,
        shape = RoundedCornerShape(topStart = GoatTokens.SheetRadius, topEnd = GoatTokens.SheetRadius),
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp)
                .padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text(
                text = "Quick prompt · ${bot.name}",
                style = MaterialTheme.typography.titleLarge,
                color = colors.foreground,
            )
            Text(
                text = "${bot.environmentName} · ${bot.defaultModelLabel}",
                style = MaterialTheme.typography.bodySmall,
                color = colors.foregroundMuted,
            )
            OutlinedTextField(
                value = promptText,
                onValueChange = onPromptChange,
                label = { Text("Task prompt") },
                placeholder = { Text("Describe what this bot should run") },
                minLines = 3,
                maxLines = 5,
                colors = OutlinedTextFieldDefaults.colors(
                    focusedBorderColor = colors.focus,
                    unfocusedBorderColor = colors.border,
                    focusedTextColor = colors.foreground,
                    unfocusedTextColor = colors.foreground,
                ),
                modifier = Modifier.fillMaxWidth(),
            )
            if (errorMessage != null) {
                Text(
                    text = errorMessage,
                    style = MaterialTheme.typography.bodySmall,
                    color = colors.danger,
                )
            }
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                OutlinedButton(
                    onClick = onDismiss,
                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                    border = BorderStroke(GoatTokens.BorderWidth, colors.border),
                    modifier = Modifier
                        .weight(1f)
                        .height(GoatTokens.MinTouchTarget),
                ) {
                    Text(text = "Cancel", color = colors.foreground)
                }
                Button(
                    onClick = onLaunch,
                    enabled = !isLaunching,
                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.primary,
                        contentColor = colors.onPrimary,
                    ),
                    modifier = Modifier
                        .weight(1f)
                        .height(GoatTokens.MinTouchTarget),
                ) {
                    Text(text = if (isLaunching) "Launching..." else "Launch run")
                }
            }
        }
    }
}
