package si.goat.mobile.features.bots

import java.util.Locale
import kotlinx.coroutines.flow.StateFlow
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.features.bots.chat.GoatBotReplySanitizer
import si.goat.mobile.features.bots.face.BotFaceInput
import si.goat.mobile.features.devtools.CoreValueResult

/** RN features/workspace/BotsTabScreen.tsx:480-510 and BotsTabScreen.rosterStatus.ts:105-133. */
data class BotRosterEntry(
    val id: String,
    val name: String,
    val isMain: Boolean = false,
    val purpose: String? = null,
    val avatar: String = "",
    val avatarColor: String? = null,
    val avatarImageUrl: String? = null,
    val avatarCrop: String? = null,
    val hasSession: Boolean = false,
    val sessionArchived: Boolean = false,
    val sessionDeleted: Boolean = false,
    val waiting: Boolean = false,
    val working: Boolean = false,
    val startedAtMs: Long? = null,
    val latestAnswer: String? = null,
    val ownedAsks: Int = 0,
    val hidden: Boolean = false,
    val unread: Boolean = false,
    /** What the bot's face reads. Null when only [waiting] and [working] are known. */
    val face: BotFaceInput? = null,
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
    val refusedBy: String? = null,
    val reading: Boolean = false,
    val connecting: Boolean = false,
    val displayOnlyRefresh: Boolean = false,
    val canRetry: Boolean = false,
) {
    init { require(phase != BotRosterPhase.REFUSED || !refusedBy.isNullOrBlank()) }
}

/** RN features/workspace/BotsTabScreen.tsx:625-676, 822-917 and useBotCreationMachine.tsx (#6860). */
data class BotCreationAvailability(
    val canCreate: Boolean,
    val reason: String? = null,
    val targetEnvironmentId: String? = null,
    val selectableDirectEnvironmentIds: Set<String>? = null,
    val poolTarget: PoolBotCreationTarget = PoolBotCreationTarget.Standalone,
)

data class BotCreationResult(val id: String, val sessionThreadId: String)

data class BotCreationCapabilities(
    val models: Boolean = false,
    val accent: Boolean = false,
    val generateAvatar: Boolean = false,
    val uploadAvatar: Boolean = false,
)

data class BotCreationModel(val id: String, val label: String)
data class BotCreationProfile(
    val name: String, val purpose: String, val avatar: String,
    val color: String? = null, val avatarImageUrl: String? = null, val modelId: String? = null, val avatarCrop: String? = null,
)

interface GoatBotRosterClient {
    fun botCreationCapabilities(environmentId: String): BotCreationCapabilities = BotCreationCapabilities()
    fun botCreationModels(environmentId: String): List<BotCreationModel> = throw UnsupportedOperationException("Bot models unavailable")
    suspend fun generateBotAvatar(environmentId: String, prompt: String): String = throw UnsupportedOperationException("Avatar generation unavailable")
    suspend fun uploadBotAvatar(environmentId: String, bytes: ByteArray, mimeType: String): String = throw UnsupportedOperationException("Avatar upload unavailable")
    suspend fun botAvatarImage(environmentId: String, url: String): ByteArray = throw UnsupportedOperationException("Avatar image unavailable")
    suspend fun createBotWithProfile(environmentId: String, profile: BotCreationProfile, requestId: String): CoreValueResult<BotCreationResult> {
        if (profile.color != null || profile.avatarImageUrl != null || profile.modelId != null || profile.avatarCrop != null) throw UnsupportedOperationException("Bot profile options unavailable")
        return createBot(environmentId, profile.name, profile.purpose, profile.avatar, requestId)
    }

    val botRoster: StateFlow<BotRosterSnapshot>
    fun selectBotRosterMachine(id: String?): CoreActionResult
    fun botCreationAvailability(id: String): BotCreationAvailability
    suspend fun retryBotRoster(): CoreActionResult
    suspend fun createBot(environmentId: String, name: String, purpose: String, avatar: String,
        requestId: String = java.util.UUID.randomUUID().toString()): CoreValueResult<BotCreationResult>
}

data class RosterSections(
    val defaultPinnedIds: List<String>,
    val pinned: List<BotRosterEntry>,
    val unpinned: List<BotRosterEntry>,
    val visibleUnpinned: List<BotRosterEntry>,
    val hiddenCount: Int,
    val canPinMore: Boolean,
    val collapsible: Boolean,
    val hidden: List<BotRosterEntry> = emptyList(),
)

/** RN modules/goat-bot-roster/src/layout.ts:32-58 and MobileBotRosterView.tsx:270-296. */
fun rosterSections(entries: List<BotRosterEntry>, customPinnedIds: List<String>?, showAll: Boolean): RosterSections {
    val hidden = entries.filter { it.hidden && !it.isMain }
    val activeEntries = entries.filterNot { it.hidden && !it.isMain }
    val defaults = activeEntries.take(3).map { it.id }
    val active = (customPinnedIds ?: defaults).toSet()
    val pinned = activeEntries.filter { it.isMain || it.id in active }.take(6)
    val ids = pinned.map { it.id }.toSet()
    val unpinned = activeEntries.filterNot { it.id in ids }
    val visible = if (showAll) unpinned else unpinned.take(6)
    return RosterSections(defaults, pinned, unpinned, visible, unpinned.size - visible.size, pinned.size < 6, unpinned.size > 6, hidden)
}

data class BotStatusLine(val needsYou: Boolean, val working: Boolean, val subtitle: String)

/** RN features/workspace/BotsTabScreen.rosterStatus.ts:70-133. */
fun botStatusLine(
    bot: BotRosterEntry,
    computer: String,
    nowMs: Long,
    answer: String? = botRosterExcerpt(bot.latestAnswer),
): BotStatusLine {
    val sessionActive = !bot.sessionArchived && !bot.sessionDeleted
    val waiting = sessionActive && bot.waiting
    val needs = waiting || bot.ownedAsks > 0
    val working = !needs && sessionActive && bot.working
    val excerpt = if (sessionActive) answer.orEmpty() else ""
    val subtitle = when {
        waiting -> "Needs you · $computer"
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
        excerpt.isNotEmpty() -> excerpt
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

/** RN features/workspace/BotsTabScreen.tsx:495-510 + Beta .11 P0-1 canonical scoped bot identity. */
fun botTapAction(bot: BotRosterEntry, error: String?, environmentId: String?): BotTapAction {
    val scopedEnv = environmentId?.trim()?.takeIf { it.isNotEmpty() }
    val canonicalBotId = bot.id.trim().takeIf { it.isNotEmpty() }
    return when {
        !bot.isMain && !bot.hasSession && error != null -> BotTapAction.Alert(bot.name, error)
        bot.isMain -> BotTapAction.Open(canonicalBotId, scopedEnv)
        else -> BotTapAction.Open(bot.id, scopedEnv)
    }
}

/** RN features/workspace/BotsTabScreen.tsx:625-635. */
fun newBotUnavailable(roster: BotRosterSnapshot): String? {
    val computer = roster.computerLabel ?: "its computer"
    return when {
        roster.phase == BotRosterPhase.PENDING || roster.displayOnlyRefresh || (roster.reading && !roster.canCreate) ->
            "Syncing your bots and recent activity."
        roster.environmentId == null -> "Unavailable until a computer with GOAT Bot connects"
        !roster.connected -> "Unavailable while $computer is offline"
        !roster.supportsMembers && !roster.membersUnknown -> "Update GOAT on $computer to add bots"
        !roster.canCreate -> "You don't have permission to add bots on $computer"
        else -> null
    }
}

private const val SILENT_MARKER = "[SILENT]"
private const val SILENT_WRAPPING = "`\"'()*[]<>_.-—–!…。"
private val SILENT_WORDS = setOf("NO_REPLY", "NOTHING_TO_DO", "SILENT")

/** One plain line of the bot's last answer, or null after a turn that had nothing to say (iOS BotStatusLine.sanitizedRosterExcerpt). */
fun botRosterExcerpt(answer: String?): String? {
    val text = answer?.trim().orEmpty()
    if (isSilentAnswer(text)) return null
    return botPlainLine(GoatBotReplySanitizer.sanitizeBotAssistantText(text)).takeUnless(::isSilentAnswer)
}

private fun isSilentAnswer(text: String): Boolean {
    val words = text.trim { it.isWhitespace() || it in SILENT_WRAPPING }
    return words.isEmpty() || words.uppercase(Locale.US) in SILENT_WORDS || text.startsWith(SILENT_MARKER, ignoreCase = true) ||
        GoatBotReplySanitizer.isSuppressedBotReply(text) || GoatBotReplySanitizer.isSuppressedBotReply(words)
}

private val BOT_PLAIN_FENCE_REGEX = Regex("```[^\\n]*\\n?")
private val BOT_PLAIN_LINK_REGEX = Regex("!?\\[([^\\]]*)]\\([^)]*\\)")
private val BOT_PLAIN_TABLE_SEP_LINE_REGEX = Regex("(?m)^\\s*\\|?\\s*:?-{3,}:?(?:\\s*\\|\\s*:?-{3,}:?)*\\s*\\|?\\s*$")
private val BOT_PLAIN_HR_LINE_REGEX = Regex("(?m)^\\s*(?:[-*_]\\s*){3,}$")
private val BOT_PLAIN_PREFIX_REGEX = Regex("(?m)^\\s{0,3}(#{1,6}\\s+|>\\s?|[-*+]\\s+|\\d+[.)]\\s+)")
private val BOT_PLAIN_EMPHASIS_REGEX = Regex("\\*\\*|__|~~|[*`]")
private val BOT_PLAIN_INLINE_RULE_REGEX = Regex("(?:^|\\s):?-{3,}:?(?:\\s+:?-{3,}:?)*(?=\\s|$)")
private val BOT_PLAIN_WHITESPACE_REGEX = Regex("\\s+")

/** RN features/goat-bot/goatBotPlainLine.ts:5-13 + markdown table separator / pipe cleanup. */
fun botPlainLine(markdown: String): String = markdown
    .replace(BOT_PLAIN_FENCE_REGEX, " ")
    .replace(BOT_PLAIN_TABLE_SEP_LINE_REGEX, " ")
    .replace(BOT_PLAIN_HR_LINE_REGEX, " ")
    .replace(BOT_PLAIN_LINK_REGEX, "$1")
    .replace(BOT_PLAIN_PREFIX_REGEX, "")
    .replace(BOT_PLAIN_EMPHASIS_REGEX, "")
    .replace('|', ' ')
    .replace(BOT_PLAIN_INLINE_RULE_REGEX, " ")
    .replace(BOT_PLAIN_WHITESPACE_REGEX, " ")
    .trim()

/** RN packages/goat2-client/src/shared/goatBotNames.ts:3-12. */
fun generatedBotName(names: List<String>): String {
    val used = names.toSet()
    var index = 1
    while (true) {
        val candidate = if (index == 1) "New bot" else "New bot $index"
        if (candidate !in used) return candidate
        index++
    }
}

/** RN features/workspace/BotsRosterPending.tsx:9-49. */
fun rosterWaitExpired(elapsedMs: Long, reading: Boolean, connecting: Boolean): Boolean =
    !reading && elapsedMs >= if (connecting) 45_000 else 3_000

/** RN features/workspace/BotsTabScreen.tsx:430. */
fun rosterFailure(roster: BotRosterSnapshot, timedOut: Boolean): String? = when {
    roster.refusedBy != null -> "GOAT on ${roster.refusedBy} did not accept this device"
    roster.error != null -> roster.error
    timedOut -> "Bots did not answer in time."
    else -> null
}
