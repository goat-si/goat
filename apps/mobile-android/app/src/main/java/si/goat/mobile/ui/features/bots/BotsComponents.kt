package si.goat.mobile.ui.features.bots

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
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
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.outlined.PlayArrow
import androidx.compose.material.icons.outlined.PushPin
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
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.R
import si.goat.mobile.core.BotRunStatus
import si.goat.mobile.core.BotScheduleOutcome
import si.goat.mobile.core.BotScheduleSummary
import si.goat.mobile.core.BotSummary
import si.goat.mobile.ui.components.GoatSemanticBadge
import si.goat.mobile.ui.theme.GoatColorTokens
import si.goat.mobile.ui.theme.GoatLayout
import si.goat.mobile.ui.theme.GoatTheme
import si.goat.mobile.ui.theme.GoatTokens
import si.goat.mobile.ui.theme.GoatType
import si.goat.mobile.ui.theme.iconMuted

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

/**
 * Hero single-line status mirroring `Home--bots-paired-default.png`
 * (`"Running (2) Running Gradle verification"` when running with active threads,
 * else clean [formatBotStatusSubtitle]).
 */
internal fun formatBotHeroStatus(bot: BotSummary): String {
    if (bot.status == BotRunStatus.RUNNING && bot.activeThreadCount > 0) {
        val detail = bot.statusDetail.trim()
        return if (detail.isNotEmpty()) {
            "Running (${bot.activeThreadCount}) $detail"
        } else {
            "Running (${bot.activeThreadCount})"
        }
    }
    return formatBotStatusSubtitle(bot)
}

/**
 * Pinned hero grid mirroring `Home--bots-paired-default.png` and RN `BotsTabScreen.tsx`
 * `bots-pinned-grid`: centered `66.dp` GOAT Bot face + name + single-line status (when sole
 * pinned bot), zero box borders (`PHIL-01`).
 */
@OptIn(ExperimentalLayoutApi::class, ExperimentalFoundationApi::class)
@Composable
internal fun BotsPinnedHeroGrid(
    pinnedBots: List<BotSummary>,
    showHeroStatus: Boolean,
    onSelectBot: (BotSummary) -> Unit,
    onQuickPrompt: (BotSummary) -> Unit,
    onUnpin: (String) -> Unit,
) {
    val colors = GoatTheme.colors
    FlowRow(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 16.dp, vertical = 14.dp),
        horizontalArrangement = Arrangement.spacedBy(16.dp, Alignment.CenterHorizontally),
        verticalArrangement = Arrangement.spacedBy(16.dp),
    ) {
        pinnedBots.forEachIndexed { index, bot ->
            val isMain = index == 0
            val needsYou = bot.status == BotRunStatus.NEEDS_ATTENTION
            val statusText = formatBotHeroStatus(bot)
            Column(
                modifier = Modifier.widthIn(min = 96.dp, max = if (showHeroStatus) 300.dp else 112.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(16.dp))
                        .combinedClickable(
                            role = Role.Button,
                            onClickLabel = "Open ${bot.name}",
                            onLongClickLabel = "Quick prompt ${bot.name}",
                            onClick = { onSelectBot(bot) },
                            onLongClick = { onQuickPrompt(bot) },
                        )
                        .padding(horizontal = 8.dp, vertical = 6.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    BotFaceAvatar(
                        bot = bot,
                        isMain = isMain,
                        size = 66.dp,
                        needsYou = needsYou,
                    )
                    Column(
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(3.dp),
                    ) {
                        Text(
                            text = bot.name,
                            style = GoatType.SectionTitle.copy(
                                fontSize = if (showHeroStatus) 15.sp else 14.sp,
                                fontWeight = FontWeight.SemiBold,
                            ),
                            color = colors.foreground,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            textAlign = TextAlign.Center,
                        )
                        if (showHeroStatus) {
                            Text(
                                text = statusText,
                                style = GoatType.Caption.copy(
                                    fontSize = 13.sp,
                                    fontFeatureSettings = GoatTokens.TabularFontFeature,
                                ),
                                color = colors.foregroundMuted,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                textAlign = TextAlign.Center,
                            )
                        }
                    }
                }
                if (!isMain) {
                    Box(
                        modifier = Modifier
                            .sizeIn(minWidth = GoatLayout.MinTouchTarget, minHeight = GoatLayout.MinTouchTarget)
                            .semantics(mergeDescendants = true) {
                                contentDescription = "Unpin ${bot.name}"
                            }
                            .clickable(role = Role.Button, onClick = { onUnpin(bot.id) }),
                        contentAlignment = Alignment.Center,
                    ) {
                        Row(
                            modifier = Modifier
                                .heightIn(min = 36.dp)
                                .clip(CircleShape)
                                .background(colors.groupedCard, CircleShape)
                                .border(GoatLayout.BorderWidth, colors.border, CircleShape)
                                .padding(horizontal = 10.dp, vertical = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.PushPin,
                                contentDescription = null,
                                tint = colors.iconMuted,
                                modifier = Modifier.size(13.dp),
                            )
                            Text(
                                text = "Unpin",
                                style = GoatType.DockLabel,
                                color = colors.foregroundMuted,
                            )
                        }
                    }
                }
            }
        }
    }
}

/**
 * Flat dividerless bot roster row matching RN `BotsTabScreen.tsx` `BotRow`:
 * `34.dp` bot face, `16.sp` SemiBold name, single-line quiet status subtitle (with amber dot
 * when needing attention or neutral dot when running), trailing chevron `>`, and pin action.
 */
@OptIn(ExperimentalFoundationApi::class)
@Composable
internal fun BotPairedListRow(
    bot: BotSummary,
    canPin: Boolean,
    onOpen: () -> Unit,
    onQuickPrompt: () -> Unit,
    onPin: () -> Unit,
) {
    val colors = GoatTheme.colors
    val statusPresentation = botStatusPresentation(bot.status, colors)
    val needsYou = bot.status == BotRunStatus.NEEDS_ATTENTION

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(end = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(
            modifier = Modifier
                .weight(1f)
                .heightIn(min = 64.dp)
                .combinedClickable(
                    role = Role.Button,
                    onClickLabel = "Open ${bot.name}",
                    onLongClickLabel = "Quick prompt ${bot.name}",
                    onClick = onOpen,
                    onLongClick = onQuickPrompt,
                )
                .padding(start = 20.dp, end = 8.dp, top = 12.dp, bottom = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            BotFaceAvatar(
                bot = bot,
                isMain = false,
                size = 34.dp,
                needsYou = needsYou,
            )
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(3.dp),
            ) {
                Text(
                    text = bot.name,
                    style = GoatType.RowTitle.copy(fontWeight = FontWeight.SemiBold),
                    color = colors.foreground,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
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
                                .background(dotColor),
                        )
                    }
                    Text(
                        text = formatBotHeroStatus(bot),
                        style = GoatType.Caption.copy(
                            fontWeight = if (needsYou) FontWeight.Medium else FontWeight.Normal,
                            fontFeatureSettings = GoatTokens.TabularFontFeature,
                        ),
                        color = if (needsYou) colors.foreground else colors.foregroundMuted,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
            Icon(
                imageVector = Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                contentDescription = null,
                tint = colors.iconMuted,
                modifier = Modifier.size(18.dp),
            )
        }

        Box(
            modifier = Modifier
                .size(GoatLayout.MinTouchTarget)
                .clip(CircleShape)
                .semantics { contentDescription = "Pin ${bot.name}" }
                .clickable(enabled = canPin, role = Role.Button, onClick = onPin),
            contentAlignment = Alignment.Center,
        ) {
            Icon(
                imageVector = Icons.Outlined.PushPin,
                contentDescription = null,
                tint = if (canPin) colors.iconMuted else colors.border,
                modifier = Modifier.size(16.dp),
            )
        }
    }
}

@Composable
internal fun BotsListSectionTitle(title: String) {
    val colors = GoatTheme.colors
    Text(
        text = title,
        style = GoatType.Caption.copy(fontWeight = FontWeight.Medium, fontSize = 13.sp),
        color = colors.foregroundMuted,
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 20.dp, vertical = 6.dp)
            .semantics { heading() },
    )
}

@Composable
private fun BotFaceAvatar(
    bot: BotSummary,
    isMain: Boolean,
    size: Dp,
    needsYou: Boolean,
) {
    val colors = GoatTheme.colors
    Box(modifier = Modifier.size(size)) {
        if (isMain) {
            Icon(
                painter = painterResource(R.drawable.ic_goat_bots),
                contentDescription = null,
                tint = colors.foreground,
                modifier = Modifier.size(size),
            )
        } else {
            val initial = bot.name.trim().firstOrNull()?.uppercaseChar()?.toString() ?: "G"
            Box(
                modifier = Modifier
                    .size(size)
                    .clip(CircleShape)
                    .background(colors.groupedCard),
                contentAlignment = Alignment.Center,
            ) {
                Text(
                    text = initial,
                    style = if (size >= 48.dp) GoatType.HeaderTitle else GoatType.SectionTitle,
                    color = colors.foreground,
                )
            }
        }
        if (needsYou) {
            val dotSize = if (size >= 48.dp) 12.dp else 10.dp
            Box(
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .size(dotSize)
                    .clip(CircleShape)
                    .background(colors.attention)
                    .border(2.dp, colors.screen, CircleShape)
                    .semantics { contentDescription = "Needs you" },
            )
        }
    }
}

@Composable
internal fun BotRosterCard(
    bot: BotSummary,
    onOpenThread: () -> Unit,
    onQuickPrompt: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val colors = GoatTheme.colors
    val statusPresentation = botStatusPresentation(bot.status, colors)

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
