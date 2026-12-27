package si.goat.mobile.features.bots.tab

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.KeyboardArrowRight
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import si.goat.mobile.R
import androidx.compose.ui.res.stringResource
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.RosterSections
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.designsystem.components.GoatRosterPin
import si.goat.mobile.designsystem.components.GoatRosterSectionHeader
import si.goat.mobile.designsystem.theme.GoatTheme

/** RN features/workspace/BotsTabScreen.tsx:700-760 and modules/goat-bot-roster/src/layout.ts:32-58. */
@Composable
internal fun BotsRosterContent(
    sections: RosterSections,
    computer: String,
    nowMs: Long,
    showAll: Boolean,
    hiddenOpen: Boolean = false,
    enabled: Boolean = true,
    canOpenBot: Boolean = true,
    canOpenEntry: (BotRosterEntry) -> Boolean = { canOpenBot },
    onOpen: (BotRosterEntry) -> Unit,
    onPin: (BotRosterEntry) -> Unit,
    onUnpin: (BotRosterEntry) -> Unit,
    onToggleShowAll: () -> Unit,
    onToggleHidden: () -> Unit = {},
    imageClient: GoatBotRosterClient? = null,
    environmentId: String? = null,
) {
    LazyColumn(modifier = if (enabled) Modifier.fillMaxWidth() else Modifier.fillMaxWidth().clearAndSetSemantics { }) {
        botsRosterItems(
            sections = sections,
            computer = computer,
            nowMs = nowMs,
            showAll = showAll,
            hiddenOpen = hiddenOpen,
            enabled = enabled,
            canOpenEntry = canOpenEntry,
            onOpen = onOpen,
            onPin = onPin,
            onUnpin = onUnpin,
            onToggleShowAll = onToggleShowAll,
            onToggleHidden = onToggleHidden,
            imageClient = imageClient,
            environmentId = environmentId,
        )
    }
}

/**
 * Partitions pinned bots into visually balanced centered rows (Build 5 parity):
 * - 1 bot -> [1] (centered hero)
 * - 2 bots -> [2] (balanced pair)
 * - 3 bots -> [3]
 * - 4 bots -> [2, 2] (balanced 2x2 instead of lopsided 3+1)
 * - 5 bots -> [3, 2] (centered second row)
 * - 6 bots -> [3, 3]
 */
internal fun pinnedBotRows(pinned: List<BotRosterEntry>): List<List<BotRosterEntry>> = when {
    pinned.isEmpty() -> emptyList()
    pinned.size <= 3 -> listOf(pinned)
    pinned.size == 4 -> listOf(pinned.subList(0, 2), pinned.subList(2, 4))
    else -> pinned.chunked(3)
}

/** The key of one row of pinned bots in the roster's LazyColumn. A bot is in one row only, and ids joined could read alike. */
internal fun pinnedBotRowKey(line: List<BotRosterEntry>): String = "pinned-row:${line.firstOrNull()?.id.orEmpty()}"

internal fun LazyListScope.botsRosterItems(
    sections: RosterSections,
    computer: String,
    nowMs: Long,
    showAll: Boolean,
    hiddenOpen: Boolean = false,
    enabled: Boolean = true,
    canOpenEntry: (BotRosterEntry) -> Boolean,
    onOpen: (BotRosterEntry) -> Unit,
    onPin: (BotRosterEntry) -> Unit,
    onUnpin: (BotRosterEntry) -> Unit,
    onToggleShowAll: () -> Unit,
    onToggleHidden: () -> Unit = {},
    imageClient: GoatBotRosterClient? = null,
    environmentId: String? = null,
) {
    val allCount = sections.pinned.size + sections.unpinned.size
    val pinnedRows = pinnedBotRows(sections.pinned)
    val itemSemantics = if (enabled) Modifier else Modifier.clearAndSetSemantics { }

    items(
        items = pinnedRows,
        key = ::pinnedBotRowKey,
        contentType = { "pinned-row" },
    ) { line ->
        val arrangement = when (line.size) {
            1 -> Arrangement.Center
            2 -> Arrangement.spacedBy(24.dp, Alignment.CenterHorizontally)
            else -> Arrangement.SpaceEvenly
        }
        Row(
            // A face that flips needs the room above it.
            itemSemantics.fillMaxWidth().padding(start = 16.dp, top = 10.dp, end = 16.dp, bottom = 8.dp),
            horizontalArrangement = arrangement,
            verticalAlignment = Alignment.Top,
        ) {
            line.forEach { bot ->
                val status = localizedBotStatus(bot, computer, nowMs)
                val unpinLabel = stringResource(R.string.bot_roster_unpin_name, bot.name)
                val openLabel = if (allCount == 1) stringResource(R.string.bot_roster_open_name_status, bot.name, status.subtitle)
                    else if (status.needsYou) stringResource(R.string.bot_roster_open_name_needs, bot.name)
                    else stringResource(R.string.bot_roster_open_name, bot.name)
                val tileModifier = if (line.size == 1) {
                    Modifier.widthIn(min = 96.dp, max = if (allCount == 1) 280.dp else 140.dp)
                } else if (line.size == 2) {
                    Modifier.widthIn(min = 104.dp, max = 140.dp)
                } else {
                    Modifier.weight(1f).widthIn(min = 96.dp, max = 112.dp)
                }
                Column(
                    tileModifier,
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Column(
                        (if (canOpenEntry(bot)) Modifier.clickable(enabled = enabled, role = Role.Button) { onOpen(bot) } else Modifier)
                            .semantics(mergeDescendants = true) { contentDescription = openLabel }
                            .padding(horizontal = 4.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                    ) {
                        val colors = GoatTheme.colors
                        BotRosterAvatar(bot, 66.dp, status.needsYou, status.working, imageClient, environmentId)
                        Text(
                            bot.name,
                            Modifier.padding(top = 10.dp),
                            color = colors.foreground,
                            fontSize = rosterTextSize(14),
                            fontWeight = if (bot.unread) FontWeight.SemiBold else FontWeight.Medium,
                            maxLines = rosterTextLines(),
                            overflow = TextOverflow.Ellipsis,
                            textAlign = TextAlign.Center,
                        )
                        if (allCount == 1) {
                            Text(
                                status.subtitle, fontSize = rosterTextSize(13), color = colors.foregroundMuted,
                                maxLines = rosterTextLines(), overflow = TextOverflow.Ellipsis, textAlign = TextAlign.Center,
                            )
                        } else if (bot.unread && !status.needsYou && !status.working) {
                            Text(stringResource(R.string.bot_home_task_unread), fontSize = rosterTextSize(12), fontWeight = FontWeight.SemiBold, color = colors.foregroundMuted, maxLines = 1)
                        }
                    }
                    if (!bot.isMain) GoatRosterPin(unpinLabel, stringResource(R.string.bot_roster_unpin), enabled) { onUnpin(bot) }
                }
            }
        }
    }

    if (sections.unpinned.isNotEmpty()) {
        item(key = "unpinned-header", contentType = "header") {
            Box(itemSemantics) {
                GoatRosterSectionHeader(stringResource(R.string.bot_roster_bots))
            }
        }
        items(
            items = sections.visibleUnpinned,
            key = { bot -> "bot:${bot.id}" },
            contentType = { "bot-row" },
        ) { bot ->
            val status = localizedBotStatus(bot, computer, nowMs)
            val displaySubtitle = if (bot.unread && !status.needsYou && !status.working) "Unread · ${status.subtitle}" else status.subtitle
            val pinLabel = stringResource(R.string.bot_roster_pin_name, bot.name)
            val openLabel = stringResource(R.string.bot_roster_open_name_status, bot.name, displaySubtitle)
            Box(itemSemantics) {
                BotRosterRow(
                    name = bot.name,
                    subtitle = displaySubtitle,
                    openLabel = openLabel,
                    needsYou = status.needsYou,
                    working = status.working,
                    enabled = enabled,
                    canOpen = canOpenEntry(bot),
                    avatar = { BotRosterAvatar(bot, 34.dp, status.needsYou, status.working, imageClient, environmentId) },
                    onOpen = { onOpen(bot) },
                    trailing = {
                        GoatRosterPin(pinLabel, null, enabled && sections.canPinMore) { onPin(bot) }
                    },
                )
            }
        }
        if (sections.collapsible) {
            item(key = "show-all-toggle", contentType = "toggle") {
                Box(itemSemantics) {
                    TextButton(
                        onClick = onToggleShowAll,
                        enabled = enabled,
                        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                    ) {
                        Text(if (showAll) stringResource(R.string.bot_roster_show_less) else stringResource(R.string.bot_roster_show_more, sections.hiddenCount))
                    }
                }
            }
        }
    }

    // RN MobileBotRosterView.tsx:270-296: collapsible "Hidden bots (N)" fold (default collapsed).
    if (sections.hidden.isNotEmpty()) {
        item(key = "hidden-bots-toggle", contentType = "hidden-toggle") {
            val colors = GoatTheme.colors
            val label = "Hidden bots (${sections.hidden.size})"
            Row(
                modifier = itemSemantics
                    .fillMaxWidth()
                    .heightIn(min = 48.dp)
                    .clickable(enabled = enabled, role = Role.Button, onClick = onToggleHidden)
                    .semantics(mergeDescendants = true) {
                        contentDescription = label
                        stateDescription = if (hiddenOpen) "Expanded" else "Collapsed"
                    }
                    .padding(horizontal = 16.dp, vertical = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Icon(
                    imageVector = if (hiddenOpen) Icons.Rounded.KeyboardArrowDown else Icons.AutoMirrored.Rounded.KeyboardArrowRight,
                    contentDescription = null,
                    tint = colors.foregroundMuted,
                    modifier = Modifier.size(16.dp),
                )
                Text(
                    text = label,
                    color = colors.foregroundMuted,
                    fontSize = rosterTextSize(14),
                    fontWeight = FontWeight.Medium,
                )
            }
        }
        if (hiddenOpen) {
            items(
                items = sections.hidden,
                key = { bot -> "hidden-bot:${bot.id}" },
                contentType = { "bot-row" },
            ) { bot ->
                val status = localizedBotStatus(bot, computer, nowMs)
                val openLabel = stringResource(R.string.bot_roster_open_name_status, bot.name, status.subtitle)
                Box(itemSemantics) {
                    BotRosterRow(
                        name = bot.name,
                        subtitle = status.subtitle,
                        openLabel = openLabel,
                        needsYou = status.needsYou,
                        working = status.working,
                        enabled = enabled,
                        canOpen = canOpenEntry(bot),
                        avatar = { BotRosterAvatar(bot, 34.dp, status.needsYou, status.working, imageClient, environmentId) },
                        onOpen = { onOpen(bot) },
                    )
                }
            }
        }
    }
}
