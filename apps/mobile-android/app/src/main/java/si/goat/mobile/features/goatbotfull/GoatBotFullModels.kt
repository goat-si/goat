package si.goat.mobile.features.goatbotfull

import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle
import java.time.temporal.ChronoUnit
import java.util.Locale

enum class GoatBotDelivery {
    QUEUED,
    SENDING,
    SENT,
    DELIVERED,
    READ,
    FAILED,
    ;

    fun receiptLabel(@Suppress("UNUSED_PARAMETER") botName: String, readTime: String?): String? = when (this) {
        QUEUED -> "Waiting to send"
        SENDING -> "Sending…"
        SENT -> "Sent"
        DELIVERED -> "Delivered"
        READ -> if (readTime.isNullOrBlank()) "Read" else "Read $readTime"
        FAILED -> null
    }
}

enum class GoatBotFailureReason(val caption: String) {
    CONNECTION("Lost connection to the computer."),
    PREPARING("The bot is still getting ready."),
    PROVIDER("The provider is unavailable."),
    REJECTED("The computer rejected the message."),
    UNKNOWN_DELIVERY("Could not confirm delivery."),
    ;

    companion object {
        const val MISSING = "Not Delivered"
        const val WAITING = "Sends when back online"

        fun captionOrMissing(reason: GoatBotFailureReason?): String = reason?.caption ?: MISSING

        fun notAccepted(botName: String) = "$botName did not accept this message"
    }
}

enum class GoatBotGroupPosition { SINGLE, FIRST, MIDDLE, LAST }

enum class GoatBotBotTone { REPLY, STATUS, RESULT, QUESTION, FAILURE }

enum class GoatBotSide { USER, BOT, EVENT }

sealed interface GoatBotEntry {
    val id: String
    val createdAtMillis: Long
    val side: GoatBotSide

    data class User(
        override val id: String,
        val text: String,
        override val createdAtMillis: Long,
        val delivery: GoatBotDelivery,
        val failureReason: GoatBotFailureReason? = null,
        val readTimeLabel: String? = null,
    ) : GoatBotEntry {
        override val side: GoatBotSide = GoatBotSide.USER
    }

    data class Bot(
        override val id: String,
        val text: String,
        override val createdAtMillis: Long,
        val tone: GoatBotBotTone = GoatBotBotTone.REPLY,
        val proactive: Boolean = false,
        val options: List<String> = emptyList(),
        val answerIndex: Int? = null,
    ) : GoatBotEntry {
        override val side: GoatBotSide = GoatBotSide.BOT
        val isQuestionOpen: Boolean
            get() = options.isNotEmpty() && answerIndex == null
    }

    data class Approval(
        override val id: String,
        override val createdAtMillis: Long,
        val request: GoatBotApprovalRequest,
    ) : GoatBotEntry {
        override val side: GoatBotSide = GoatBotSide.BOT
    }

    data class Proposal(
        override val id: String,
        override val createdAtMillis: Long,
        val proposal: GoatBotProposal,
    ) : GoatBotEntry {
        override val side: GoatBotSide = GoatBotSide.EVENT
    }

    data class Artifact(
        override val id: String,
        override val createdAtMillis: Long,
        val artifactId: String,
        val title: String?,
        val version: Int?,
    ) : GoatBotEntry {
        override val side: GoatBotSide = GoatBotSide.BOT
        val displayTitle: String
            get() = title ?: "Artifact"
    }

    data class Event(
        override val id: String,
        val text: String,
        override val createdAtMillis: Long,
    ) : GoatBotEntry {
        override val side: GoatBotSide = GoatBotSide.EVENT
    }
}

sealed interface GoatBotChatRow {
    val key: String

    data class DayStamp(override val key: String, val label: String) : GoatBotChatRow

    data class Item(
        val entry: GoatBotEntry,
        val position: GoatBotGroupPosition,
        val showReceipt: Boolean,
    ) : GoatBotChatRow {
        override val key: String
            get() = entry.id
    }
}

object GoatBotTimeline {
    const val GROUP_GAP_MS = 300_000L
    const val STAMP_GAP_MS = 900_000L

    fun build(
        entries: List<GoatBotEntry>,
        zone: ZoneId,
        nowMillis: Long,
        locale: Locale,
    ): List<GoatBotChatRow> {
        if (entries.isEmpty()) return emptyList()
        val ordered = entries.sortedBy { it.createdAtMillis }
        val newestUserId = ordered.lastOrNull { it.side == GoatBotSide.USER }?.id
        val breaks = ordered.mapIndexed { index, entry ->
            if (index == 0) {
                true to true
            } else {
                val previous = ordered[index - 1]
                val gap = entry.createdAtMillis - previous.createdAtMillis
                val stamp = localDay(previous.createdAtMillis, zone) != localDay(entry.createdAtMillis, zone) ||
                    gap >= STAMP_GAP_MS
                val proactiveSplit = entry is GoatBotEntry.Bot &&
                    entry.proactive &&
                    (previous !is GoatBotEntry.Bot || !previous.proactive)
                val first = stamp || previous.side != entry.side || gap > GROUP_GAP_MS || proactiveSplit
                stamp to first
            }
        }
        val rows = ArrayList<GoatBotChatRow>(ordered.size * 2)
        ordered.forEachIndexed { index, entry ->
            val (stamp, first) = breaks[index]
            if (stamp) {
                rows += GoatBotChatRow.DayStamp(
                    key = "day:${localDay(entry.createdAtMillis, zone)}:${entry.id}",
                    label = stampLabel(entry.createdAtMillis, nowMillis, zone, locale),
                )
            }
            val last = index == ordered.lastIndex || breaks[index + 1].second
            rows += GoatBotChatRow.Item(
                entry = entry,
                position = when {
                    first && last -> GoatBotGroupPosition.SINGLE
                    first -> GoatBotGroupPosition.FIRST
                    last -> GoatBotGroupPosition.LAST
                    else -> GoatBotGroupPosition.MIDDLE
                },
                showReceipt = entry is GoatBotEntry.User && entry.id == newestUserId,
            )
        }
        return rows
    }

    fun dayLabel(atMillis: Long, nowMillis: Long, zone: ZoneId, locale: Locale): String {
        val at = zoned(atMillis, zone)
        val now = zoned(nowMillis, zone)
        val days = ChronoUnit.DAYS.between(at.toLocalDate(), now.toLocalDate()).toInt()
        return when (days) {
            0 -> "Today"
            1 -> "Yesterday"
            in 2..6 -> DateTimeFormatter.ofPattern("EEEE", locale).format(at)
            else -> {
                val pattern = if (at.year != now.year) "EEE, MMM d, yyyy" else "EEE, MMM d"
                DateTimeFormatter.ofPattern(pattern, locale).format(at)
            }
        }
    }

    fun stampLabel(atMillis: Long, nowMillis: Long, zone: ZoneId, locale: Locale): String {
        val at = zoned(atMillis, zone)
        val now = zoned(nowMillis, zone)
        val days = ChronoUnit.DAYS.between(at.toLocalDate(), now.toLocalDate()).toInt()
        val day = dayLabel(atMillis, nowMillis, zone, locale)
        val time = DateTimeFormatter.ofLocalizedTime(FormatStyle.SHORT).withLocale(locale).format(at)
        return if (days in 0..6) "$day $time" else "$day at $time"
    }

    private fun zoned(atMillis: Long, zone: ZoneId) = Instant.ofEpochMilli(atMillis).atZone(zone)

    private fun localDay(atMillis: Long, zone: ZoneId): String =
        DateTimeFormatter.ISO_LOCAL_DATE.format(zoned(atMillis, zone))
}

object GoatBotComposerRules {
    const val MAX_BYTES = 65_536

    fun utf8Bytes(text: String): Int = text.trim().toByteArray(Charsets.UTF_8).size

    fun isOversize(text: String): Boolean = utf8Bytes(text) > MAX_BYTES

    fun oversizeMessage(text: String): String {
        val kb = (utf8Bytes(text) + 1023) / 1024
        return "Message is too long ($kb KB / 64 KB max). Shorten it before sending."
    }

    fun canSubmit(text: String, canSend: Boolean): Boolean =
        canSend && text.trim().isNotEmpty() && !isOversize(text)

    fun isClearCommand(text: String): Boolean = text.trim().lowercase(Locale.ROOT) == "/clear"

    fun placeholder(botName: String): String = "Message $botName"
}

object GoatBotQuestionCopy {
    const val CHOICES = "Choices"
    const val SOMETHING_ELSE = "Something else"
    const val SOMETHING_ELSE_HINT = "Type your own answer in the message field"
    const val SENDING = "Sending…"

    fun choiceLetter(index: Int): String = if (index in 0..25) ('A' + index).toString() else (index + 1).toString()

    fun choiceLabel(index: Int, option: String): String = "${choiceLetter(index)}. $option"

    fun answeredLabel(index: Int, picked: String, sending: Boolean): String {
        val spoken = "You answered ${choiceLetter(index)}: $picked"
        return if (sending) "$spoken, sending" else spoken
    }
}

data class GoatBotStarter(val id: String, val label: String, val draft: String)

object GoatBotEmptyCopy {
    const val LOADING = "Loading messages…"
    const val LOADING_ACCESSIBLE = "Loading messages"
    const val STARTERS_LABEL = "Starter prompts"
    const val ROUTINES_LOADING = "Loading routines…"
    const val ROUTINES_ERROR = "Couldn't load routines. Try again."
    const val ROUTINES_EMPTY = "No routines yet"
    const val CONNECTING = "Connecting to machine…"
    const val NOT_READY = "No messages yet."
    const val TASK_VIEW = "Messages for this task will appear here."

    fun offline(name: String) = "Messages show here once $name's computer is back online."

    fun ready(name: String) = "Ask $name for anything. It answers here and starts work in its own threads."

    fun routinesOffline(name: String) = "Routines are unavailable while $name is offline."

    fun historyFailure(name: String) = "Couldn't load messages from $name."

    fun refused(machine: String) = "Pair this device with $machine again to send messages."

    val mainStarters = listOf(
        GoatBotStarter("research", "Research & summarize", "Research and summarize "),
        GoatBotStarter("plan", "Plan & draft", "Help me plan and draft "),
        GoatBotStarter("routine", "Set up a routine", "Set up a routine: "),
        GoatBotStarter("coding", "Start a coding task", "Start a coding task: "),
    )

    val memberStarters = listOf(
        GoatBotStarter("status", "Check status", "Give me a quick status update on "),
        GoatBotStarter("plan-next", "Plan next steps", "Help me plan the next steps for "),
        mainStarters[2],
        GoatBotStarter("member-coding", "Run a coding task", "Start a coding task: "),
    )
}

sealed interface GoatBotLoadState {
    data object Idle : GoatBotLoadState
    data object Loading : GoatBotLoadState
    data class Loaded(val snapshot: GoatBotFullSnapshot) : GoatBotLoadState
    data class Failed(val message: String) : GoatBotLoadState
}

data class GoatBotFullSnapshot(
    val botName: String,
    val machineName: String,
    val isOnline: Boolean,
    val entries: List<GoatBotEntry>,
    val routines: List<GoatBotRoutine>,
)
