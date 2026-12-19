package si.goat.mobile.ui.features.bots

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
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
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.R
import si.goat.mobile.core.BotRunStatus
import si.goat.mobile.core.BotScheduleOutcome
import si.goat.mobile.core.BotScheduleSummary
import si.goat.mobile.core.BotSummary
import si.goat.mobile.ui.components.GoatSemanticBadge
import si.goat.mobile.ui.theme.GoatColorTokens
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens

internal data class BotBadgePresentation(
    val label: String,
    val containerColor: Color,
    val contentColor: Color,
    val dotColor: Color? = null,
)

/**
 * Pure presentation mapping for bot run status (`PHIL-02` Default Is Silent, `PHIL-03` Tactile
 * Monochrome):
 * - Default/settled states (`ONLINE`, `IDLE`) stay silent (no badge or status dot).
 * - `RUNNING` uses monochrome neutral ink (never chromatic green).
 * - `NEEDS_ATTENTION` surfaces the live `attention` signal; `OFFLINE` surfaces a quiet monochrome exception.
 */
internal fun botStatusPresentation(
    status: BotRunStatus,
    colors: GoatColorTokens,
): BotBadgePresentation? = when (status) {
    BotRunStatus.ONLINE,
    BotRunStatus.IDLE,
    -> null
    BotRunStatus.RUNNING -> BotBadgePresentation(
        label = "Running",
        containerColor = colors.groupedCard,
        contentColor = colors.foregroundMuted,
        dotColor = colors.foreground,
    )
    BotRunStatus.NEEDS_ATTENTION -> BotBadgePresentation(
        label = "Needs you",
        containerColor = colors.attentionSurface,
        contentColor = colors.attention,
        dotColor = colors.attention,
    )
    BotRunStatus.OFFLINE -> BotBadgePresentation(
        label = "Offline",
        containerColor = colors.groupedCard,
        contentColor = colors.foregroundTertiary,
    )
}

/**
 * Pure presentation mapping for schedule outcomes (`PHIL-02` Default Is Silent, `PHIL-03`):
 * - `SUCCESS` is silent (omits redundant success badge or green check).
 * - `RUNNING` is monochrome neutral (no green tint).
 * - `FAILED` surfaces `danger`; `PAUSED` surfaces quiet monochrome.
 */
internal fun botScheduleOutcomePresentation(
    outcome: BotScheduleOutcome,
    colors: GoatColorTokens,
): BotBadgePresentation? = when (outcome) {
    BotScheduleOutcome.SUCCESS -> null
    BotScheduleOutcome.RUNNING -> BotBadgePresentation(
        label = "Running",
        containerColor = colors.groupedCard,
        contentColor = colors.foregroundMuted,
    )
    BotScheduleOutcome.FAILED -> BotBadgePresentation(
        label = "Failed",
        containerColor = colors.dangerSurface,
        contentColor = colors.danger,
    )
    BotScheduleOutcome.PAUSED -> BotBadgePresentation(
        label = "Paused",
        containerColor = colors.groupedCard,
        contentColor = colors.foregroundTertiary,
    )
}

/**
 * Formats the secondary bot metadata line without repeating redundant default-state prefixes
 * (e.g., strips a leading idle prefix from `statusDetail` per `PHIL-02` Default Is Silent).
 */
internal fun formatBotStatusSubtitle(bot: BotSummary): String {
    val cleanedDetail = if (bot.status == BotRunStatus.IDLE) {
        bot.statusDetail
            .trim()
            .replace(Regex("""^idle\s*[·:\-]?\s*""", RegexOption.IGNORE_CASE), "")
            .trim()
    } else {
        bot.statusDetail.trim()
    }
    return if (cleanedDetail.isNotEmpty()) {
        "${bot.environmentName} · $cleanedDetail"
    } else {
        bot.environmentName
    }
}

@Composable
internal fun BotRosterCard(
    bot: BotSummary,
    onOpenThread: (() -> Unit)?,
    onQuickPrompt: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val statusPresentation = botStatusPresentation(bot.status, colors)
    val cardShape = RoundedCornerShape(GoatTokens.CardRadius)

    // Without a destination (GoatBot unregistered) the card is not a tap target.
    Surface(
        shape = cardShape,
        color = colors.card,
        border = BorderStroke(GoatTokens.BorderWidth, colors.border),
        modifier = modifier
            .fillMaxWidth()
            .clip(cardShape)
            .then(if (onOpenThread != null) Modifier.clickable(role = Role.Button, onClick = onOpenThread) else Modifier),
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
                        val dotColor = statusPresentation?.dotColor
                        if (dotColor != null) {
                            Box(
                                modifier = Modifier
                                    .size(7.dp)
                                    .clip(CircleShape)
                                    .background(dotColor)
                                    .semantics {
                                        contentDescription = statusPresentation.label
                                    },
                            )
                        }
                        Text(
                            text = formatBotStatusSubtitle(bot),
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.foregroundMuted,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                }

                if (statusPresentation != null) {
                    GoatSemanticBadge(
                        label = statusPresentation.label,
                        containerColor = statusPresentation.containerColor,
                        contentColor = statusPresentation.contentColor,
                    )
                }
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
                    HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                    bot.schedules.forEachIndexed { index, schedule ->
                        if (index > 0) {
                            HorizontalDivider(thickness = GoatTokens.BorderWidth, color = colors.divider)
                        }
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
                Button(
                    onClick = onQuickPrompt,
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.secondarySurface,
                        contentColor = colors.onSecondarySurface,
                    ),
                    elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                    modifier = Modifier.height(GoatTokens.MinTouchTarget),
                ) {
                    Icon(
                        imageVector = Icons.Outlined.PlayArrow,
                        contentDescription = null,
                        tint = colors.onSecondarySurface,
                        modifier = Modifier.size(16.dp),
                    )
                    Text(
                        text = "Quick prompt",
                        color = colors.onSecondarySurface,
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
    val outcomePresentation = botScheduleOutcomePresentation(schedule.lastOutcome, colors)

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(vertical = 4.dp),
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
        if (outcomePresentation != null) {
            GoatSemanticBadge(
                label = outcomePresentation.label,
                containerColor = outcomePresentation.containerColor,
                contentColor = outcomePresentation.contentColor,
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
                Button(
                    onClick = onDismiss,
                    shape = RoundedCornerShape(GoatTokens.CardRadius),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = colors.secondarySurface,
                        contentColor = colors.onSecondarySurface,
                    ),
                    elevation = ButtonDefaults.buttonElevation(0.dp, 0.dp),
                    modifier = Modifier
                        .weight(1f)
                        .height(GoatTokens.MinTouchTarget),
                ) {
                    Text(text = "Cancel", color = colors.onSecondarySurface)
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
