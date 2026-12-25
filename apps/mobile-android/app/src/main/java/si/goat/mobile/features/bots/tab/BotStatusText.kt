package si.goat.mobile.features.bots.tab

import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import si.goat.mobile.R
import si.goat.mobile.features.bots.BotCreateBlock
import si.goat.mobile.features.bots.BotRosterEntry
import si.goat.mobile.features.bots.BotStatusLine
import si.goat.mobile.features.bots.awaitsNewBotAnswer
import si.goat.mobile.features.bots.botStatusLine
import si.goat.mobile.features.bots.botRosterExcerpt

/** RN features/workspace/BotsTabScreen.rosterStatus.ts:70-133. */
@Composable
internal fun localizedBotStatus(bot: BotRosterEntry, computer: String, nowMs: Long): BotStatusLine {
    val answer = remember(bot.latestAnswer) { botRosterExcerpt(bot.latestAnswer) }
    val status = botStatusLine(bot, computer, nowMs, answer)
    val active = !bot.sessionArchived && !bot.sessionDeleted
    val subtitle = when {
        active && bot.waiting -> stringResource(R.string.bot_roster_needs_computer, computer)
        bot.ownedAsks > 0 -> pluralStringResource(R.plurals.bot_roster_asks, bot.ownedAsks, bot.ownedAsks)
        status.working -> {
            val minutes = bot.startedAtMs?.let { ((nowMs - it) / 60_000).coerceAtLeast(0) } ?: 0
            when {
                minutes < 1 -> stringResource(R.string.bot_roster_working_computer, computer)
                minutes < 60 -> stringResource(R.string.bot_roster_working_minutes, minutes, computer)
                minutes % 60 == 0L -> stringResource(R.string.bot_roster_working_hours, minutes / 60, computer)
                else -> stringResource(R.string.bot_roster_working_hours_minutes, minutes / 60, minutes % 60, computer)
            }
        }
        active && answer != null -> status.subtitle
        bot.isMain -> stringResource(R.string.bot_roster_main)
        !bot.purpose.isNullOrBlank() -> bot.purpose.trim()
        else -> stringResource(R.string.bot_roster_member)
    }
    return status.copy(subtitle = subtitle)
}

/** RN features/workspace/BotsTabScreen.tsx:625-635. */
@Composable
internal fun localizedNewBotUnavailable(roster: si.goat.mobile.features.bots.BotRosterSnapshot): String {
    val computer = roster.computerLabel ?: stringResource(R.string.bot_roster_its_computer)
    return when {
        roster.awaitsNewBotAnswer -> stringResource(R.string.bot_roster_sync)
        roster.environmentId == null -> stringResource(R.string.bot_roster_no_computer)
        !roster.connected -> stringResource(R.string.bot_roster_computer_offline, computer)
        !roster.supportsMembers && !roster.membersUnknown -> stringResource(R.string.bot_roster_update_computer, computer)
        !roster.canCreate -> localizedCreateBlock(roster.createBlock ?: BotCreateBlock.NO_PERMISSION, computer)
        else -> error("New bot alert has no unavailable reason")
    }
}

@Composable
internal fun localizedCreateBlock(block: BotCreateBlock, computer: String): String = when (block) {
    BotCreateBlock.NOT_KNOWN -> stringResource(R.string.bot_roster_sync)
    BotCreateBlock.NO_PERMISSION -> stringResource(R.string.bot_roster_no_permission, computer)
    BotCreateBlock.NO_MODEL -> stringResource(R.string.b34_bot_no_model, computer)
}
