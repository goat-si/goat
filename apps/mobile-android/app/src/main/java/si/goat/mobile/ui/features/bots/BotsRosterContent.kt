package si.goat.mobile.ui.features.bots

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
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
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import si.goat.mobile.core.BotRosterEntry
import si.goat.mobile.core.RosterSections
import si.goat.mobile.core.GoatBotRosterClient
import si.goat.mobile.ui.components.GoatRosterRow
import si.goat.mobile.ui.components.GoatRosterPin
import si.goat.mobile.ui.components.GoatRosterSectionHeader
import si.goat.mobile.ui.theme.GoatTheme

/** RN features/workspace/BotsTabScreen.tsx:700-760 and modules/goat-bot-roster/src/layout.ts:32-58. */
@Composable
internal fun BotsRosterContent(sections: RosterSections, computer: String, nowMs: Long, showAll: Boolean,
    enabled: Boolean = true, canOpenBot: Boolean = true, canOpenEntry: (BotRosterEntry) -> Boolean = { canOpenBot }, onOpen: (BotRosterEntry) -> Unit, onPin: (BotRosterEntry) -> Unit,
    onUnpin: (BotRosterEntry) -> Unit, onToggleShowAll: () -> Unit,
    imageClient: GoatBotRosterClient? = null, environmentId: String? = null) {
    val allCount = sections.pinned.size + sections.unpinned.size
    Column(if (enabled) Modifier else Modifier.clearAndSetSemantics { }) {
        sections.pinned.chunked(3).forEach { line ->
            Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 8.dp), horizontalArrangement = Arrangement.SpaceEvenly) {
                line.forEach { bot ->
                    val status = localizedBotStatus(bot, computer, nowMs)
                    val unpinLabel = stringResource(R.string.bot_roster_unpin_name, bot.name)
                    val openLabel = if (allCount == 1) stringResource(R.string.bot_roster_open_name_status, bot.name, status.subtitle)
                        else if (status.needsYou) stringResource(R.string.bot_roster_open_name_needs, bot.name)
                        else stringResource(R.string.bot_roster_open_name, bot.name)
                    Column(Modifier.weight(1f, fill = false).widthIn(min = if (allCount == 1) 66.dp else 96.dp, max = if (allCount == 1) 280.dp else 112.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                        Column((if (canOpenEntry(bot)) Modifier.clickable(enabled = enabled, role = Role.Button) { onOpen(bot) } else Modifier).semantics(mergeDescendants = true) { contentDescription = openLabel }.padding(horizontal = 4.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                            val colors = GoatTheme.colors
                            BotRosterAvatar(bot, 66.dp, status.needsYou, status.working, imageClient, environmentId)
                            Text(bot.name, Modifier.padding(top = 10.dp), color = colors.foreground, fontSize = 14.sp,
                                fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis, textAlign = TextAlign.Center)
                            if (allCount == 1) Text(status.subtitle, fontSize = 13.sp, color = colors.foregroundMuted, maxLines = 1)
                        }
                        if (!bot.isMain) GoatRosterPin(unpinLabel, stringResource(R.string.bot_roster_unpin), enabled) { onUnpin(bot) }
                    }
                }
            }
        }
        if (sections.unpinned.isNotEmpty()) {
            GoatRosterSectionHeader(stringResource(R.string.bot_roster_bots))
            sections.visibleUnpinned.forEach { bot ->
                val status = localizedBotStatus(bot, computer, nowMs)
                val pinLabel = stringResource(R.string.bot_roster_pin_name, bot.name)
                val openLabel = stringResource(R.string.bot_roster_open_name_status, bot.name, status.subtitle)
                GoatRosterRow(name = bot.name, subtitle = status.subtitle, openLabel = openLabel, needsYou = status.needsYou, working = status.working, enabled = enabled, canOpen = canOpenEntry(bot),
                    avatar = { BotRosterAvatar(bot, 34.dp, status.needsYou, status.working, imageClient, environmentId) },
                    onOpen = { onOpen(bot) }, trailing = {
                        GoatRosterPin(pinLabel, null, enabled && sections.canPinMore) { onPin(bot) }
                    })
            }
            if (sections.collapsible) TextButton(onClick = onToggleShowAll, enabled = enabled, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
                Text(if (showAll) stringResource(R.string.bot_roster_show_less) else stringResource(R.string.bot_roster_show_more, sections.hiddenCount))
            }
        }
    }
}
