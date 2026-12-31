package si.goat.mobile.features.bots.chat

import si.goat.mobile.R
import si.goat.mobile.features.threads.PendingUserInput
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle
import java.time.temporal.ChronoUnit
import java.util.Locale
import si.goat.mobile.core.ffi.QuotedMessage
import si.goat.mobile.core.rpc.isHistoryGapId
import si.goat.mobile.features.bots.face.BotFaceInput
import si.goat.mobile.features.bots.GoatBotHostLink
import si.goat.mobile.features.threads.detail.CrossThreadBot
import si.goat.mobile.features.threads.ComposerModelOption
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.features.threads.detail.ComposerDispatchMode
import si.goat.mobile.features.threads.detail.ThreadHtmlRenderReference
import si.goat.mobile.features.threads.find.ConversationFindEntry
import si.goat.mobile.features.threads.find.ConversationFindMatch
import si.goat.mobile.features.threads.find.findConversationMatches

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

data class GoatBotUserAttachment(
    val id: String,
    val name: String,
    val mimeType: String = "application/octet-stream",
    val sizeLabel: String = "",
    val isImage: Boolean = mimeType.startsWith("image/", ignoreCase = true),
    val sizeBytes: Long = 0L,
    /**
     * The file on this phone while its message waits here (queued, or failed and not sent). The computer does not know
     * [id] yet, so the preview reads this instead.
     */
    val localUri: String? = null,
)

/** A failure in the chat: one sentence for the person, and what the computer reported behind Details. */
enum class GoatBotFailureKind { RUN, STEP, USAGE_LIMIT }
data class GoatBotFailure(val kind: GoatBotFailureKind, val detail: String? = null)

enum class GoatBotWorkResultState { DONE, FAILED, STOPPED, ENDED }

/** How one worker or scheduled task of the bot ended. */
data class GoatBotWorkResult(
    val id: String,
    val title: String,
    /** The report as Markdown. Blank when there is none. */
    val body: String,
    val state: GoatBotWorkResultState,
    val atMillis: Long,
    val isSchedule: Boolean = false,
    /** Null when the log does not say for certain which thread did the work. */
    val threadId: String? = null,
    /** The report asks the person something, so it is never folded away. */
    val needsAnswer: Boolean = false,
)

sealed interface GoatBotEntry {
    val id: String
    /** Stays the same while an entry stands in the chat, also when its [id] changes. */
    val rowKey: String get() = id
    val createdAtMillis: Long
    val side: GoatBotSide

    data class User(
        override val id: String,
        val text: String,
        override val createdAtMillis: Long,
        val delivery: GoatBotDelivery,
        val failureReason: GoatBotFailureReason? = null,
        val readTimeLabel: String? = null,
        val attachments: List<GoatBotUserAttachment> = emptyList(),
        /** The other bot a waiting message is written to. */
        val routedTo: GoatBotComposerTarget? = null,
        /** What the message quotes. [text] is only what the person wrote. */
        val quote: QuotedMessage? = null,
        /** What the computer calls the message, or the request that sent it while it has no name there yet. */
        val hostMessageId: String? = null,
    ) : GoatBotEntry {
        override val side: GoatBotSide = GoatBotSide.USER
    }

    /** What another bot wrote into this chat; several in a row are one entry (GoatBotPeerMessages). */
    data class PeerMessage(
        override val id: String,
        override val createdAtMillis: Long,
        val bot: CrossThreadBot,
        val senderThreadId: String,
        val updates: List<GoatBotPeerUpdate>,
    ) : GoatBotEntry {
        override val side: GoatBotSide = GoatBotSide.BOT
    }

    data class Bot(
        override val id: String,
        val text: String,
        override val createdAtMillis: Long,
        val tone: GoatBotBotTone = GoatBotBotTone.REPLY,
        val proactive: Boolean = false,
        val options: List<String> = emptyList(),
        /** What answers each of [options]. Null when the words themselves do. */
        val optionValues: List<String>? = null,
        /** The whole request when one tap cannot answer it: several questions, several choices, or no options at all. */
        val form: PendingUserInput? = null,
        val answerIndex: Int? = null,
        val askId: String? = null,
        val questionId: String? = null,
        val answeredText: String? = null,
        /** False when [answeredText] names offered options, as with several choices. */
        val isOwnAnswer: Boolean = true,
        val allowsOwnAnswer: Boolean = true,
        /** False when the engine that asked is gone. An answer would reach nobody. */
        val isAwaited: Boolean = true,
        /** False while only the item of the turn is here. An option can be chosen then, and sent once the request came. */
        val isRequestHere: Boolean = true,
        /** The turn and the item of a question that was here before its request. The request brings a new [id], and what was chosen has to stay. */
        val questionKey: String? = null,
        /** Closed without an answer. */
        val isWithdrawn: Boolean = false,
        val failure: GoatBotFailure? = null,
        /** Files the bot delivered with this reply. */
        val attachments: List<GoatBotUserAttachment> = emptyList(),
        /** What the computer calls the message in its log. */
        val hostMessageId: String? = null,
    ) : GoatBotEntry {
        override val side: GoatBotSide = GoatBotSide.BOT
        override val rowKey: String get() = questionKey ?: id
        val isQuestionOpen: Boolean
            get() = isQuestion && !isWithdrawn && answerIndex == null && answeredText.isNullOrBlank()
        val isQuestion: Boolean get() = options.isNotEmpty() || form != null
    }

    data class WorkLog(
        override val id: String,
        override val createdAtMillis: Long,
        val title: String,
        val detail: String = "",
        val statusLabel: String = "",
        val isRunning: Boolean = false,
        val isFailed: Boolean = false,
        val isDiff: Boolean = false,
        val additions: Int? = null,
        val deletions: Int? = null,
        val diffLines: List<String> = emptyList(),
    ) : GoatBotEntry {
        override val side: GoatBotSide = GoatBotSide.BOT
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
        /** html, markdown and so on; null when nobody said. */
        val kind: String? = null,
        /** The mesh id of the computer a link names, when it may be another one than the bot's. */
        val host: String? = null,
    ) : GoatBotEntry {
        override val side: GoatBotSide = GoatBotSide.BOT

        /** The link's own way finds the computer by the id this phone paired it under. */
        val linkHref: String?
            get() = host?.let { "goat-artifact://v1/$artifactId?" + (version?.let { v -> "version=$v&" } ?: "") + "host=$it" }
        val displayTitle: String
            get() = title ?: "Artifact"
    }

    /** A page the bot made with html.render (GoatBotHtmlRender.tsx). */
    data class HtmlRender(
        override val id: String,
        override val createdAtMillis: Long,
        val itemId: String,
        val runId: String?,
        val reference: ThreadHtmlRenderReference?,
        val fallbackTitle: String,
        val allowProbedNoRender: Boolean = false,
    ) : GoatBotEntry {
        override val side: GoatBotSide = GoatBotSide.BOT
    }

    /** Results in a row, oldest first. Its id is the first one's, so the row stays the same when another joins. */
    data class WorkResult(
        override val id: String,
        override val createdAtMillis: Long,
        val results: List<GoatBotWorkResult>,
    ) : GoatBotEntry {
        override val side: GoatBotSide = GoatBotSide.BOT
    }

    data class Event(
        override val id: String,
        val text: String,
        override val createdAtMillis: Long,
        /** The computer wrote this line for the person, for example a webhook post. It is never filtered out. */
        val isNotice: Boolean = false,
    ) : GoatBotEntry {
        override val side: GoatBotSide = GoatBotSide.EVENT
    }
}

sealed interface GoatBotChatRow {
    val key: String

    data class DayStamp(override val key: String, val label: String, @get:androidx.annotation.StringRes val relativeDay: Int?) : GoatBotChatRow

    data class Item(
        val entry: GoatBotEntry,
        val position: GoatBotGroupPosition,
        val showReceipt: Boolean,
        /** Whether the time and the "..." stand under this bubble, see [goatBotShownRows]. */
        val hasFooter: Boolean = true,
        /** On the last artifact card of a reply: the reply, whose time and "..." stand under this card. */
        val footerReply: GoatBotEntry.Bot? = null,
    ) : GoatBotChatRow {
        override val key: String
            get() = entry.rowKey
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
                rows += dayStamp(entry, nowMillis, zone, locale)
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
                showReceipt = entry is GoatBotEntry.User && (entry.id == newestUserId || entry.waitsOnThisPhone),
            )
        }
        return rows
    }

    private fun dayStamp(entry: GoatBotEntry, nowMillis: Long, zone: ZoneId, locale: Locale): GoatBotChatRow.DayStamp {
        val at = zoned(entry.createdAtMillis, zone)
        val now = zoned(nowMillis, zone)
        val days = ChronoUnit.DAYS.between(at.toLocalDate(), now.toLocalDate()).toInt()
        val relativeDay = when (days) {
            0 -> R.string.common_today
            1 -> R.string.common_yesterday
            else -> null
        }
        val time = DateTimeFormatter.ofLocalizedTime(FormatStyle.SHORT).withLocale(locale).format(at)
        val label = when (days) {
            0, 1 -> time
            in 2..6 -> "${DateTimeFormatter.ofPattern("EEEE", locale).format(at)} $time"
            else -> {
                val pattern = if (at.year != now.year) "EEE, MMM d, yyyy" else "EEE, MMM d"
                val day = DateTimeFormatter.ofPattern(pattern, locale).format(at)
                if (locale.language == "en") "$day at $time" else "$day $time"
            }
        }
        return GoatBotChatRow.DayStamp("day:${localDay(entry.createdAtMillis, zone)}:${entry.id}", label, relativeDay)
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

    fun canSubmit(text: String, attachmentCount: Int, canSend: Boolean): Boolean =
        canSend && (text.trim().isNotEmpty() || attachmentCount > 0) && !isOversize(text)

    fun isClearCommand(text: String): Boolean = text.trim().lowercase(Locale.ROOT) == "/clear"

    fun placeholder(botName: String): String = "Message $botName"
}

object GoatBotQuestionCopy {
    const val SENDING = "Sending…"

    fun choiceLetter(index: Int): String = if (index in 0..25) ('A' + index).toString() else (index + 1).toString()

    fun choiceLabel(index: Int, option: String): String = "${choiceLetter(index)}. $option"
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

    fun startersFor(isMember: Boolean): List<GoatBotStarter> = if (isMember) memberStarters else mainStarters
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
    val routineContext: BotRoutineContext? = null,
    val isMember: Boolean = false,
    val chatTabsSupported: Boolean = false,
    val canReopenClosedChat: Boolean = false,
    val canFindInChat: Boolean = true,
    val libraryFiles: List<GoatBotLibraryFile> = emptyList(),
    val memoryNotes: List<GoatBotMemoryNote> = emptyList(),
    val librarySupported: Boolean = true,
    val libraryTruncated: Boolean = false,
    val notesSupported: Boolean = true,
    val attachmentsSupported: Boolean = true,
    val attachmentRelayUnavailable: Boolean = false,
    val maxUploadBytes: Long? = 25L * 1024L * 1024L,
    val canResetSession: Boolean = true,
    /** The computer passes a message only between its own bots, so a chat relayed from another one offers none. */
    val addressesBots: Boolean = true,
    val canResetBotMemory: Boolean = true,
    val activeRunId: String? = null,
    val availableModels: List<ComposerModelOption> = emptyList(),
    val selectedModel: ComposerSelection? = null,
    val deferredModelSwitch: GoatBotDeferredSwitchState? = null,
    val availability: GoatBotAvailability = if (isOnline) GoatBotAvailability.READY else GoatBotAvailability.OFFLINE,
    val refusedBy: String? = null,
    val isTaskView: Boolean = false,
    /** The machine the bot runs on; artifact rows open ArtifactViewer on it (RN GoatBotNativeFeed.tsx:690-698). */
    val environmentId: String? = null,
    /** Whether this user may edit this member bot (`MobileNewBotNameRow.tsx:20`, `useMobileBotManage.ts:82`). */
    val canEditBot: Boolean = false,
    /** Member bot has been deleted (`MobileNewBotNameRow.tsx:20`). */
    val memberDeleted: Boolean = false,
    /** Host advertises `capabilities.goatBotHome` (`MobileBotWork.tsx:533`). */
    val goatBotHomeSupported: Boolean = true,
    /** Number of computers known for this bot; null while unknown (`MobileBotSuggested.tsx:45`). */
    val computersCount: Int? = null,
    /** Routines list loaded without error (`MobileBotWork.tsx:527`). */
    val routinesKnown: Boolean = true,
    /** Why the routine list could not be read. The routines shown then are the last ones that were. */
    val routinesError: String? = null,
    /** The computer is connected but did not send its newest messages. [entries] then holds what the phone already had. */
    val historyFailed: Boolean = false,
    /** A message written while the computer is away is kept on this phone and sent when it is back. */
    val canQueueOffline: Boolean = false,
    /** What a message does while a turn runs, from Settings. */
    val followUpDefault: ComposerDispatchMode = ComposerDispatchMode.QUEUE,
    /** Suggested actions hidden on this device; null until read (`MobileBotSuggested.tsx:40,50`). */
    val hiddenSuggestions: Set<GoatBotSuggestionId>? = emptySet(),
    /** Host advertises `capabilities.goatBotTaskThreads` (`goatBotHomeMode.ts:89`). */
    val taskThreadsSupported: Boolean = true,
    /** Host advertises `capabilities.goatBotMembers` (`goatBotHomeMode.ts:90`). */
    val membersSupported: Boolean = true,
    /** Host advertises `capabilities.goatBotThreadFollows` (`MobileBotWork.tsx:546`). */
    val threadFollowsSupported: Boolean = false,
    /** Host advertises `capabilities.goatBotTaskLookupSearch` (`MobileBotWork.tsx:550`). */
    val taskSearchSupported: Boolean = false,
    /** Threads followed by this bot (`MobileBotWork.tsx:546`). */
    val followedThreads: List<GoatBotFollowedThread> = emptyList(),
    /** Tasks listed in Home's Work section (`MobileBotWork.tsx:634`). */
    val workTasks: List<GoatBotWorkTask> = emptyList(),
    /** Turns asking a question in chat outside the work list (`MobileBotWork.tsx:566`). */
    val turnsWaitingInChatCount: Int = 0,
    /** Error message from listing work threads (`MobileBotWork.tsx:585-608`). */
    val workErrorMessage: String? = null,
    /** Access denied reading this bot's work (`MobileBotWork.tsx:589`). */
    val workAccessDenied: Boolean = false,
    /** Whether earlier history pages are available via `read_page(before)` (Bug 10). */
    val hasMoreHistory: Boolean = false,
    /** Open chat tabs on this bot (`BotProfile.chatTabs`; zero 32-tab cap). */
    val chatTabs: List<GoatBotChatTab> = emptyList(),
    /** Currently active chat tab id. */
    val activeChatTabId: String? = null,
    /** Custom bot face shape preset (`cat`, `bean`, etc.), `"goat"`, or emoji picture (`crates/goat2-contracts/src/bot.rs`). */
    val avatar: String = "",
    /** Custom bot face hex color (`#RRGGBB`) for member bots. */
    val avatarColor: String? = null,
    /** Host-managed custom bot avatar path (`/api/bots/avatars/av_<32hex>.<ext>`). */
    val avatarImageUrl: String? = null,
    /** Custom avatar framing crop (`circle` | `rounded` | `square`). */
    val avatarCrop: String? = null,
    /** What the bot's face reads from the cards of this chat and its workers. */
    val face: BotFaceInput? = null,
    /** Canonical bot identifier (`goat` or member bot id), hashed for avatar/face identity instead of `botName`. */
    val botId: String? = null,
    /** Active conversation thread id for rich content scope and attachment resolution. */
    val activeThreadId: String? = null,
    /** Proactive bot briefings, contextual nudges, and reply drafts (`S3-08`). */
    val proactive: GoatBotProactiveState = GoatBotProactiveState(),
    /** Running background tasks and child worker threads surfaced as the Active Work pill (`Beta 15`). */
    val activeWork: List<GoatBotActiveWorkItem> = emptyList(),
    /** Bot instructions / purpose summary shown on Bot Home sheet (`Beta 15`). */
    val botPurpose: String? = null,
    /** Dedicated task id when inspecting a specific task/work thread; null in Main and Member Bot Chat (D3). */
    val taskId: String? = null,
    /** How the chat reaches the bot's host; null while no paired computer can. */
    val hostLink: GoatBotHostLink? = null,
) {
    /** True strictly when viewing a dedicated task/work thread; Main and Member Bot Chat use D3 Clean View. */
    val showsTaskSteps: Boolean
        get() = isTaskView || !taskId.isNullOrBlank()
}

/** Bot connection and chat readiness state matching RN `GoatBotEmptyChat.tsx:26,51-85`. */
enum class GoatBotAvailability {
    READY,
    CONNECTING,
    OFFLINE,
    HOME_OFFLINE,
    ERROR,
    NOT_READY,
}

/** Active tab inside the bot Home sheet (`MobileBotWork.tsx:286-288`). */
enum class GoatBotHomeTab(val label: String) {
    HOME("Home"),
    LIBRARY("Library"),
}

/** One open or closed chat tab on a bot (`BotProfile.chatTabs`; zero client-side cap). */
data class GoatBotChatTab(
    val tabId: String,
    val title: String,
    val threadId: String,
    val closedAt: String? = null,
)

/** File saved by the bot's workers (`MobileBotLibrary.tsx:95-198`, `S2-P1-8`). */
data class GoatBotLibraryFile(
    val relativePath: String,
    val sizeBytes: Long,
    val updatedAtMillis: Long,
    val sizeKnown: Boolean = true,
    val mimeType: String? = null,
    val artifactId: String? = null,
    val artifactKind: String? = null,
    val latestVersion: Int? = null,
) {
    val fileName: String
        get() = GoatBotFilesFormatting.fileName(relativePath)

    val folderLabel: String
        get() = GoatBotFilesFormatting.folderName(relativePath)

    val isMedia: Boolean
        get() = GoatBotFilesFormatting.isMedia(relativePath, mimeType, artifactKind)

    val fileKind: GoatBotFileKind
        get() = GoatBotFilesFormatting.classifyKind(relativePath, mimeType, artifactKind)

    val sizeLabel: String
        get() = if (sizeKnown) GoatBotFilesFormatting.sizeLabel(sizeBytes) else ""
}

/** Standing note kept by the bot (`MobileBotMemory.tsx:161-247`). */
data class GoatBotMemoryNote(
    val id: String,
    val text: String,
    val dateLabel: String,
)

/**
 * Visibility rules for the Android GOAT Bot chat header and Home sheet
 * (`MobileBotHomeChip.tsx:27-79`, `GoatBotScreen.tsx:320-331,569-572,1007`, `MobileBotWork.tsx:878-889`).
 */
data class GoatBotHeaderVisibility(
    val showNewChat: Boolean,
    val showReopen: Boolean,
    val showFind: Boolean,
    val showEditBot: Boolean,
) {
    companion object {
        fun resolve(
            snapshot: GoatBotFullSnapshot?,
            hasEditBotDestination: Boolean,
        ): GoatBotHeaderVisibility {
            val tabs = snapshot?.chatTabsSupported == true
            return GoatBotHeaderVisibility(
                showNewChat = tabs,
                showReopen = tabs && snapshot?.canReopenClosedChat == true,
                showFind = snapshot?.canFindInChat == true,
                showEditBot = hasEditBotDestination,
            )
        }
    }
}

/** Multi-occurrence match finder across chat entries (`S2-P1-11`, `ConversationFindModels.kt`). */
object GoatBotFindMatches {
    fun searchableText(entry: GoatBotEntry): String = when (entry) {
        is GoatBotEntry.User -> GoatBotUserText.shown(entry.text)
        is GoatBotEntry.Bot -> entry.text
        is GoatBotEntry.Artifact -> entry.displayTitle
        is GoatBotEntry.HtmlRender -> entry.reference?.title.orEmpty().ifBlank { entry.fallbackTitle }
        // The row of a gap says something else than its entry holds.
        is GoatBotEntry.Event -> if (isHistoryGapId(entry.id)) "" else entry.text
        is GoatBotEntry.PeerMessage -> entry.updates.joinToString("\n\n") { it.text }
        is GoatBotEntry.Proposal -> "${entry.proposal.name} ${entry.proposal.purpose.orEmpty()}".trim()
        is GoatBotEntry.Approval -> "${entry.request.presentation.title} ${entry.request.detail}".trim()
        is GoatBotEntry.WorkLog -> "${entry.title} ${entry.detail}".trim()
        is GoatBotEntry.WorkResult -> entry.results.joinToString("\n") { "${it.title} ${it.body}".trim() }
    }

    fun toFindEntries(entries: List<GoatBotEntry>): List<ConversationFindEntry> =
        entries.sortedBy { it.createdAtMillis }.map { entry ->
            ConversationFindEntry(id = entry.id, text = searchableText(entry))
        }

    fun findMatches(entries: List<GoatBotEntry>, query: String): List<ConversationFindMatch> =
        findConversationMatches(toFindEntries(entries), query)

    fun matchingEntryIds(entries: List<GoatBotEntry>, query: String): List<String> =
        findMatches(entries, query).map { it.entryId }

    fun stepIndex(current: Int, count: Int, delta: Int): Int {
        if (count <= 0) return -1
        val base = if (current in 0 until count) current else count - 1
        return ((base + delta) % count + count) % count
    }
}

internal fun formatByteSize(bytes: Long): String = when {
    bytes < 1024L -> "$bytes B"
    bytes < 1024L * 1024L -> "${(bytes + 512L) / 1024L} KB"
    else -> String.format(Locale.US, "%.1f MB", bytes.toDouble() / (1024.0 * 1024.0))
}

/** Staged attachment in the GOAT Bot composer (`GoatBotComposerAttachments.tsx`). */
data class GoatBotDraftAttachment(
    val id: String,
    val name: String,
    val mimeType: String,
    val sizeBytes: Long,
    val uriString: String? = null,
    val isImage: Boolean = mimeType.startsWith("image/", ignoreCase = true),
) {
    val sizeLabel: String
        get() = formatByteSize(sizeBytes)
}

/**
 * Composer `+` menu actions in exact RN order (`GoatBotComposerMenu.tsx:37-61`).
 */
enum class GoatBotComposerMenuAction(
    @get:androidx.annotation.StringRes val label: Int,
    val destructive: Boolean = false,
) {
    PHOTO_LIBRARY(R.string.a8_composer_menu_photo_library),
    TAKE_PHOTO(R.string.a8_composer_menu_take_photo),
    CHOOSE_FILES(R.string.a8_composer_menu_choose_files),
    NEW_ROUTINE(R.string.bot_home_new_routine),
    RESET_SESSION(R.string.b23_bot_reset_session),
    RESET_BOT_MEMORY(R.string.b23_bot_reset_memory, destructive = true),
}

/** Resolves available `+` menu actions per RN availability rules (`GoatBotComposerMenu.tsx:37-82`). */
object GoatBotComposerMenuResolver {
    fun actions(snapshot: GoatBotFullSnapshot?): List<GoatBotComposerMenuAction> {
        if (snapshot == null) return emptyList()
        if (!snapshot.isOnline && !snapshot.attachmentRelayUnavailable && !snapshot.keepsUnsent("", 0)) return emptyList()
        return buildList {
            if (snapshot.attachmentsSupported || snapshot.attachmentRelayUnavailable) {
                add(GoatBotComposerMenuAction.PHOTO_LIBRARY)
                add(GoatBotComposerMenuAction.TAKE_PHOTO)
                if (snapshot.maxUploadBytes != null) {
                    add(GoatBotComposerMenuAction.CHOOSE_FILES)
                }
            }
            if (!snapshot.isOnline) return@buildList
            add(GoatBotComposerMenuAction.NEW_ROUTINE)
            if (snapshot.canResetSession) {
                add(GoatBotComposerMenuAction.RESET_SESSION)
            }
            if (snapshot.canResetBotMemory) {
                add(GoatBotComposerMenuAction.RESET_BOT_MEMORY)
            }
        }
    }
}

/**
 * Android voice dictation & LiveVoiceV2 availability (`S1-04`): wired via [si.goat.mobile.features.voice.VoiceInputBar]
 * + host WAV transcriber and empty-draft [si.goat.mobile.features.voice.live.LiveVoiceV2Overlay] trigger.
 */
object GoatBotVoiceSupport {
    const val TRANSCRIBER_AVAILABLE_ANDROID: Boolean = true
}

/** Exact RN copy for New routine and occupied-draft guard (`goatBotDraftRequests.ts:2`, `GoatBotComposerPane.tsx:345-348`). */
object GoatBotDraftGuardCopy {
    const val NEW_ROUTINE_DRAFT = "Set up a routine: "
    const val DRAFT_OCCUPIED_TITLE = "Your message is still in the box"
    const val DRAFT_OCCUPIED_MESSAGE = "Send or clear it, then try again to start this request."
}

/** Exact RN copy for destructive Reset bot memory confirm and results (`goat2SessionActions.ts:79-93`, `GoatBotScreen.tsx:1342,1359-1363`). */
object GoatBotResetMemoryCopy {
    const val CANCEL = "Cancel"
    const val CONFIRM = "Reset bot memory"
    const val RESULT_TITLE = "Reset bot memory"
    const val RESET_SUCCESS = "Bot memory reset. Active sessions will start fresh without prior memory."
    const val RESET_SESSION_FAILED = "Could not reset the bot session"

    fun title(botName: String) = "Reset $botName's memory?"

    fun message(botName: String) =
        "Wipes $botName's MEMORY.md, bot-scoped episodic and semantic memory records, search index entries, and live injected memory.\n\n" +
            "Keeps bot configuration, instructions, routines, shared global memory, other bots' memory, and your chat transcript."
}
