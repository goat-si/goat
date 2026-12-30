package si.goat.mobile.features.bots.tab

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyItemScope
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
import androidx.compose.ui.unit.dp
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.RosterSections
import si.goat.mobile.features.bots.GoatBotRosterClient
import si.goat.mobile.designsystem.components.GoatRosterSectionHeader
import si.goat.mobile.designsystem.components.rememberSystemReduceMotionEnabled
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
    val reduceMotion = rememberSystemReduceMotionEnabled()
    LazyColumn(modifier = if (enabled) Modifier.fillMaxWidth() else Modifier.fillMaxWidth().clearAndSetSemantics { }) {
        botsRosterItems(
            sections = sections,
            computer = computer,
            nowMs = nowMs,
            showAll = showAll,
            hiddenOpen = hiddenOpen,
            enabled = enabled,
            reduceMotion = reduceMotion,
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

internal fun LazyListScope.botsRosterItems(
    sections: RosterSections,
    /** Every bot's place in the tab. A search shows other [sections]. */
    places: RosterSections = sections,
    computer: String,
    nowMs: Long,
    showAll: Boolean,
    hiddenOpen: Boolean = false,
    enabled: Boolean = true,
    reduceMotion: Boolean,
    canOpenEntry: (BotRosterEntry) -> Boolean,
    onOpen: (BotRosterEntry) -> Unit,
    onPin: (BotRosterEntry) -> Unit,
    onUnpin: (BotRosterEntry) -> Unit,
    onToggleShowAll: () -> Unit,
    onToggleHidden: () -> Unit = {},
    imageClient: GoatBotRosterClient? = null,
    environmentId: String? = null,
) {
    val itemSemantics = if (enabled) Modifier else Modifier.clearAndSetSemantics { }

    if (sections.pinned.isNotEmpty()) {
        item(key = "pinned-strip", contentType = "pinned-strip") {
            PinnedBotsStrip(
                sections, computer, nowMs, enabled, reduceMotion, canOpenEntry, onOpen, onUnpin,
                itemSemantics.fillMaxWidth(),
                imageClient, environmentId,
            )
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
            val unread = stringResource(R.string.bot_home_task_unread)
            val displaySubtitle = if (bot.unread && !status.needsYou && !status.working) "$unread · ${status.subtitle}" else status.subtitle
            val openLabel = stringResource(R.string.bot_roster_open_name_status, bot.name, displaySubtitle)
            val offer = botPinOffer(bot, places)
            BotPinMenu(
                offer = offer,
                enabled = enabled,
                onOpen = { onOpen(bot) }.takeIf { canOpenEntry(bot) },
                onPinChange = { if (offer?.pins == true) onPin(bot) else onUnpin(bot) },
                modifier = itemSemantics.then(movesInList(reduceMotion)),
            ) { tap ->
                BotRosterRow(
                    name = bot.name,
                    subtitle = displaySubtitle,
                    openLabel = openLabel,
                    needsYou = status.needsYou,
                    working = status.working,
                    tap = tap,
                    avatar = { BotRosterAvatar(bot, 34.dp, status.needsYou, status.working, imageClient, environmentId) },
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
            val isKo = java.util.Locale.getDefault().language.equals("ko", ignoreCase = true)
            val label = if (isKo) "숨긴 봇 (${sections.hidden.size})" else "Hidden bots (${sections.hidden.size})"
            Row(
                modifier = itemSemantics
                    .fillMaxWidth()
                    .heightIn(min = 48.dp)
                    .clickable(enabled = enabled, role = Role.Button, onClick = onToggleHidden)
                    .semantics(mergeDescendants = true) {
                        contentDescription = label
                        stateDescription = if (hiddenOpen) {
                            if (isKo) "펼쳐짐" else "Expanded"
                        } else {
                            if (isKo) "접힘" else "Collapsed"
                        }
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
                        tap = if (canOpenEntry(bot)) Modifier.clickable(enabled = enabled, role = Role.Button) { onOpen(bot) } else Modifier,
                        avatar = { BotRosterAvatar(bot, 34.dp, status.needsYou, status.working, imageClient, environmentId) },
                    )
                }
            }
        }
    }
}

/** A row fades and slides when a bot is pinned or unpinned, and jumps when the phone removes animations. */
private fun LazyItemScope.movesInList(reduceMotion: Boolean): Modifier =
    if (reduceMotion) Modifier.animateItem(fadeInSpec = null, placementSpec = null, fadeOutSpec = null) else Modifier.animateItem()
