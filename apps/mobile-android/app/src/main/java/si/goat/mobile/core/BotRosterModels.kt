package si.goat.mobile.core

import kotlinx.coroutines.flow.StateFlow

/** RN features/workspace/BotsTabScreen.tsx:480-510 and BotsTabScreen.rosterStatus.ts:105-133. */
data class BotRosterEntry(
    val id: String,
    val name: String,
    val isMain: Boolean = false,
    val purpose: String? = null,
    val avatar: String = "squircle",
    val hasSession: Boolean = false,
    val waiting: Boolean = false,
    val working: Boolean = false,
    val startedAtMs: Long? = null,
    val latestAnswer: String? = null,
    val ownedAsks: Int = 0,
)

enum class BotRosterPhase { PENDING, READY, FAILED, REFUSED }

data class BotRosterSnapshot(
    val entries: List<BotRosterEntry> = emptyList(),
    val phase: BotRosterPhase = BotRosterPhase.PENDING,
    val environmentId: String? = null,
    val computerLabel: String? = null,
    val connected: Boolean = false,
    val canCreate: Boolean = false,
    val supportsMembers: Boolean = false,
    val membersUnknown: Boolean = false,
    val catalogLoading: Boolean = false,
    val error: String? = null,
    val displayOnlyRefresh: Boolean = false,
)

/** RN features/workspace/BotsTabScreen.tsx:625-676, 822-917. */
interface GoatBotRosterClient {
    val botRoster: StateFlow<BotRosterSnapshot>
    suspend fun retryBotRoster()
    suspend fun createBot(environmentId: String, name: String, purpose: String, avatar: String): CoreValueResult<BotRosterEntry>
}

data class RosterSections(
    val defaultPinnedIds: List<String>,
    val pinned: List<BotRosterEntry>,
    val unpinned: List<BotRosterEntry>,
    val visibleUnpinned: List<BotRosterEntry>,
    val hiddenCount: Int,
    val canPinMore: Boolean,
    val collapsible: Boolean,
)

/** RN modules/goat-bot-roster/src/layout.ts:32-58. */
fun rosterSections(entries: List<BotRosterEntry>, customPinnedIds: List<String>?, showAll: Boolean): RosterSections {
    val defaults = entries.take(3).map { it.id }
    val active = (customPinnedIds ?: defaults).toSet()
    val pinned = entries.filter { it.isMain || it.id in active }.take(6)
    val ids = pinned.map { it.id }.toSet()
    val unpinned = entries.filterNot { it.id in ids }
    val visible = if (showAll) unpinned else unpinned.take(6)
    return RosterSections(defaults, pinned, unpinned, visible, unpinned.size - visible.size, pinned.size < 6, unpinned.size > 6)
}

data class BotStatusLine(val needsYou: Boolean, val working: Boolean, val subtitle: String)

/** RN features/workspace/BotsTabScreen.rosterStatus.ts:70-133. */
fun botStatusLine(bot: BotRosterEntry, computer: String, nowMs: Long): BotStatusLine {
    val needs = bot.waiting || bot.ownedAsks > 0
    val working = !needs && bot.working
    val subtitle = when {
        bot.waiting -> "Needs you · $computer"
        bot.ownedAsks == 1 -> "1 item needs you"
        bot.ownedAsks > 1 -> "${bot.ownedAsks} items need you"
        working -> {
            val minutes = bot.startedAtMs?.let { ((nowMs - it) / 60000).coerceAtLeast(0) } ?: 0
            val duration = when {
                minutes < 1 -> ""
                minutes < 60 -> " ${minutes}m"
                minutes % 60 == 0L -> " ${minutes / 60}h"
                else -> " ${minutes / 60}h ${minutes % 60}m"
            }
            "Working$duration · $computer"
        }
        !bot.latestAnswer.isNullOrBlank() -> bot.latestAnswer.trim()
        bot.isMain -> "Main assistant"
        !bot.purpose.isNullOrBlank() -> bot.purpose.trim()
        else -> "Member bot"
    }
    return BotStatusLine(needs, working, subtitle)
}

sealed interface NewBotAction {
    data object NoOp : NewBotAction
    data object Pair : NewBotAction
    data class Alert(val reason: String) : NewBotAction
    data object OpenSheet : NewBotAction
}

/** RN features/workspace/BotsTabScreen.tsx:637-648. */
fun newBotAction(catalogLoading: Boolean, hasMachine: Boolean, unavailable: String?): NewBotAction = when {
    catalogLoading -> NewBotAction.NoOp
    !hasMachine -> NewBotAction.Pair
    unavailable != null -> NewBotAction.Alert(unavailable)
    else -> NewBotAction.OpenSheet
}

sealed interface BotTapAction {
    data class Alert(val title: String, val message: String) : BotTapAction
    data class Open(val botId: String?, val rosterEnvironmentId: String?) : BotTapAction
}

/** RN features/workspace/BotsTabScreen.tsx:495-510. */
fun botTapAction(bot: BotRosterEntry, error: String?, environmentId: String?): BotTapAction = when {
    !bot.isMain && !bot.hasSession && error != null -> BotTapAction.Alert(bot.name, error)
    bot.isMain -> BotTapAction.Open(null, null)
    else -> BotTapAction.Open(bot.id, if (bot.hasSession) null else environmentId)
}

/** RN features/workspace/BotsTabScreen.tsx:625-635. */
fun newBotUnavailable(roster: BotRosterSnapshot): String? {
    val computer = roster.computerLabel ?: "its computer"
    return when {
        roster.phase == BotRosterPhase.PENDING || roster.displayOnlyRefresh -> "Syncing your bots and recent activity."
        roster.environmentId == null -> "Unavailable until a computer with GOAT Bot connects"
        !roster.connected -> "Unavailable while $computer is offline"
        !roster.supportsMembers && !roster.membersUnknown -> "Update GOAT on $computer to add bots"
        !roster.canCreate -> "You don't have permission to add bots on $computer"
        else -> null
    }
}
