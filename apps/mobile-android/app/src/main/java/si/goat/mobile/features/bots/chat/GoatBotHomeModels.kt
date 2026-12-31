package si.goat.mobile.features.bots.chat

import java.time.Instant
import java.time.ZoneId
import java.util.Locale
import si.goat.mobile.core.ffi.QuotedMessage
import si.goat.mobile.features.pairing.pairing.ConnectHubIntent
import si.goat.mobile.features.threads.detail.ComposerDispatchMode
import si.goat.mobile.features.threads.find.ConversationFindMatch
import si.goat.mobile.navigation.GoatRoute
import si.goat.mobile.navigation.GoatRouteName
import si.goat.mobile.navigation.GoatRouteParams
import si.goat.mobile.navigation.GoatThreadRef
import si.goat.mobile.navigation.GoatThreadTarget

/**
 * Suggested-action identifiers matching RN `MobileBotSuggestionId`
 * (`apps/mobile/src/features/goat-bot/mobileBotSuggestions.ts:18`).
 */
enum class GoatBotSuggestionId(val wire: String) {
    PAIR_COMPUTER("pair-computer"),
    NEW_ROUTINE("new-routine"),
    CUSTOMIZE("customize"),
}

/** One suggested next step shown on GOAT Bot Home (`mobileBotSuggestions.ts:20-26`). */
data class GoatBotSuggestion(
    val id: GoatBotSuggestionId,
    val title: String,
    val body: String,
    val action: String,
)

/** A thread followed by the bot (`MobileBotFollowedThread.tsx:29-73`). */
data class GoatBotFollowedThread(
    val environmentId: String,
    val threadId: String,
    val title: String? = null,
    val status: String? = null,
    val pullRequest: String? = null,
    val canStopFollowing: Boolean = false,
)

/** Work list bucket order matching RN `MobileBotTaskList.tsx:208-217`. */
enum class GoatBotWorkSection { RUNNING, WAITING, FINISHED }

/** Work kind badge matching RN `MobileBotWorkRow.tsx:75,136-142`. */
enum class GoatBotWorkKind(val label: String) {
    CODING("Coding"),
    CHORE("Task"),
}

/** Reference to a work thread started by a task (`MobileBotPeek.tsx:59-86`). */
data class GoatBotWorkThreadRef(
    val environmentId: String,
    val threadId: String,
    val title: String? = null,
)

/** Step glyph kind inside Task Peek (`MobileBotPeek.tsx:160-171`). */
enum class GoatBotPeekStepKind { READ, EDIT, RUN, FAILED }

/** One humanized step row inside a Task Peek work fold (`MobileBotPeek.tsx:173-205`). */
data class GoatBotPeekStep(
    val key: String,
    val kind: GoatBotPeekStepKind,
    val label: String,
)

/** Activity item inside Task Peek (`MobileBotPeek.tsx:207-265,367-391`). */
sealed interface GoatBotPeekActivityItem {
    val key: String

    data class WorkFold(
        override val key: String,
        val isRunning: Boolean,
        val interrupted: Boolean = false,
        val durationLabel: String? = null,
        val completedSteps: List<GoatBotPeekStep> = emptyList(),
        val liveStep: GoatBotPeekStep? = null,
    ) : GoatBotPeekActivityItem {
        /** [copy] translates the two parts one after the other, since a sentence with a duration could also take in the steps. */
        fun headingLabel(copy: (String) -> String = { it }): String {
            val base = copy(when {
                isRunning -> if (!durationLabel.isNullOrBlank()) "Working for $durationLabel" else "Working"
                interrupted -> if (!durationLabel.isNullOrBlank()) "Stopped after $durationLabel" else "Stopped"
                else -> if (!durationLabel.isNullOrBlank()) "Worked for $durationLabel" else "Worked"
            })
            val count = completedSteps.size
            return if (count > 0) copy("$base · $count ${if (count == 1) "step" else "steps"}") else base
        }
    }

    data class Message(
        override val key: String,
        val text: String,
    ) : GoatBotPeekActivityItem
}

/** One task row in GOAT Bot Home's Work section (`MobileBotWorkRow.tsx`, `MobileBotTaskList.tsx`). */
data class GoatBotWorkTask(
    val taskId: String,
    val title: String,
    val section: GoatBotWorkSection,
    val statusLabel: String,
    val lastActivityLabel: String = "",
    val startedLabel: String? = null,
    val unread: Boolean = false,
    val pinned: Boolean = false,
    val done: Boolean = false,
    val attemptLabel: String? = null,
    val workKind: GoatBotWorkKind? = null,
    val remoteHosts: List<String> = emptyList(),
    val threads: List<GoatBotWorkThreadRef> = emptyList(),
    val ownThread: GoatBotWorkThreadRef? = null,
    val activityPreview: List<GoatBotPeekActivityItem> = emptyList(),
    val summary: String? = null,
    val snoozed: Boolean = false,
    /** The host's work state (BotWorkState) when it sent no label of its own; the row names it in the app's language. */
    val state: String? = null,
)

/** One hit from `channel.searchBotTasks` (`MobileBotTaskSearch.tsx:95-116`). */
data class GoatBotTaskSearchHit(
    val taskId: String,
    val title: String,
    val startedLabel: String? = null,
    val ownThread: GoatBotWorkThreadRef? = null,
)

/** Result page from `channel.searchBotTasks` (`useMobileBotTaskSearch.ts:17-26`). */
data class GoatBotTaskSearchResult(
    val tasks: List<GoatBotTaskSearchHit>,
    val partial: Boolean = false,
    val endedEarly: Boolean = false,
    val capped: Boolean = false,
)

/** Live search UI state inside Home's Work card (`MobileBotTaskSearch.tsx:21-31`). */
data class GoatBotTaskSearchUiState(
    val query: String = "",
    val tooLong: Boolean = false,
    val loading: Boolean = false,
    val failed: Boolean = false,
    val result: GoatBotTaskSearchResult? = null,
)

/** Loaded Task Peek payload (`MobileBotPeek.tsx:40-158`). */
data class GoatBotTaskPeek(
    val taskId: String,
    val activity: List<GoatBotPeekActivityItem> = emptyList(),
    val threads: List<GoatBotWorkThreadRef> = emptyList(),
)

/** The words a task line adds to the task. The screens pass them in the app language. */
data class GoatBotTaskWords(val unread: String = "Unread", val pinned: String = "Pinned", val kind: String? = null)

/** Partitioned work tasks for Home (`MobileBotTaskList.tsx:208-217,430`). */
data class GoatBotWorkPartition(
    val running: List<GoatBotWorkTask>,
    val waiting: List<GoatBotWorkTask>,
    val visibleFinished: List<GoatBotWorkTask>,
    val totalFinishedCount: Int,
    val snoozed: List<GoatBotWorkTask> = emptyList(),
) {
    val isEmpty: Boolean
        get() = running.isEmpty() && waiting.isEmpty() && totalFinishedCount == 0 && snoozed.isEmpty()

    val hasHiddenFinished: Boolean
        get() = totalFinishedCount > GoatBotHomeWorkLogic.COLLAPSED_FINISHED_LIMIT
}

/** Navigator target resolved from Home sheet controls (`MobileBotWork.tsx:528-548,887`). */
sealed interface GoatBotHomeActionTarget {
    data class OpenSettingsGoatBot(val route: GoatRoute) : GoatBotHomeActionTarget
    data class PairComputer(val intent: ConnectHubIntent, val route: GoatRoute) : GoatBotHomeActionTarget
    data class OpenThread(val route: GoatRoute.Thread) : GoatBotHomeActionTarget
    data object DraftNewRoutine : GoatBotHomeActionTarget
}

/**
 * Pure suggested-action resolver mirroring RN `mobileBotSuggestions` (`mobileBotSuggestions.ts:36-87`),
 * `MobileBotSuggested.tsx:42-52`, and `MobileBotWork.tsx:520-539`.
 */
object GoatBotHomeSuggestions {
    const val MAX_VISIBLE: Int = 2

    fun resolve(
        snapshot: GoatBotFullSnapshot?,
        botName: String,
        canPairDestination: Boolean,
        canDraftRoutine: Boolean,
        canCustomizeDestination: Boolean,
    ): List<GoatBotSuggestion> {
        if (snapshot == null || snapshot.environmentId == null) return emptyList()
        val hidden = snapshot.hiddenSuggestions ?: return emptyList()
        val routinesCount = if (snapshot.isOnline && snapshot.routinesKnown) snapshot.routines.size else null
        val customizeEligible = if (snapshot.isMember) {
            canCustomizeDestination && !snapshot.memberDeleted && snapshot.canEditBot && snapshot.isOnline
        } else {
            snapshot.goatBotHomeSupported && canCustomizeDestination
        }
        val candidates = buildList {
            if (canPairDestination && snapshot.computersCount != null && snapshot.computersCount <= 1) {
                add(
                    GoatBotSuggestion(
                        id = GoatBotSuggestionId.PAIR_COMPUTER,
                        title = "Add another computer",
                        body = "Pair a computer so $botName can run work there. You'll scan a code shown on that computer.",
                        action = "Pair a computer",
                    ),
                )
            }
            if (canDraftRoutine && routinesCount == 0) {
                add(
                    GoatBotSuggestion(
                        id = GoatBotSuggestionId.NEW_ROUTINE,
                        title = "Set up a routine",
                        body = "Ask $botName to do something on a schedule. The request waits in your message box until you send it.",
                        action = "Start in chat",
                    ),
                )
            }
            if (customizeEligible) {
                add(
                    GoatBotSuggestion(
                        id = GoatBotSuggestionId.CUSTOMIZE,
                        title = "Customize $botName",
                        body = if (snapshot.isMember) {
                            "Change its name, look and instructions."
                        } else {
                            "Change its profile, home computer and alerts."
                        },
                        action = if (snapshot.isMember) "Edit bot" else "Open settings",
                    ),
                )
            }
        }
        return candidates.filterNot { it.id in hidden }.take(MAX_VISIBLE)
    }
}

/**
 * Pure destination resolution for GOAT Bot Home header Edit, Suggested actions, and Work thread rows.
 * Any control whose destination cannot open returns null so the UI hides it instead of drawing a dead control.
 */
object GoatBotHomeTargets {
    /**
     * RN `MobileNewBotNameRow.tsx:20,51`, `useMobileBotManage.ts:82`, `GoatBotScreen.tsx:1032-1039`: the chat opens its own
     * editor sheet for an online, editable member bot that was not deleted. The main bot is edited in Settings.
     */
    fun canEditBot(snapshot: GoatBotFullSnapshot?): Boolean =
        snapshot != null && snapshot.isMember && snapshot.isOnline && snapshot.canEditBot && !snapshot.memberDeleted

    /**
     * RN `MobileBotWork.tsx:531-535`: the main bot's Customize opens `SettingsGoatBot` when
     * `capabilities.goatBotHome` is true and the route is registered. A member's Customize opens its editor sheet.
     */
    fun customizeTarget(
        snapshot: GoatBotFullSnapshot?,
        canOpenSettingsGoatBot: Boolean,
    ): GoatBotHomeActionTarget.OpenSettingsGoatBot? {
        if (snapshot == null || snapshot.isMember || !snapshot.goatBotHomeSupported || !canOpenSettingsGoatBot) return null
        return GoatRoute.settingsPageRoute(GoatRouteName.SettingsGoatBot)?.let { GoatBotHomeActionTarget.OpenSettingsGoatBot(it) }
    }

    /**
     * RN `MobileBotWork.tsx:529` & `mobileBotSuggestions.ts:14-15`: pairing from Home always adds a computer
     * (`intent: "add-server"` -> [ConnectHubIntent.ADD_SERVER]) so an existing hub is never replaced.
     */
    fun pairComputerTarget(canOpenSettingsEnvironmentNew: Boolean): GoatBotHomeActionTarget.PairComputer? {
        if (!canOpenSettingsEnvironmentNew) return null
        val intent = ConnectHubIntent.ADD_SERVER
        val route = GoatRoute.settingsPageRoute(
            GoatRouteName.SettingsEnvironmentNew,
            GoatRouteParams(mapOf("intent" to intent.wire)),
        ) ?: return null
        return GoatBotHomeActionTarget.PairComputer(intent = intent, route = route)
    }

    /**
     * Opens a followed thread or task work thread only when [canDraw] confirms the Thread route is registered.
     */
    fun threadRoute(
        environmentId: String?,
        threadId: String?,
        canDraw: (GoatRoute) -> Boolean,
    ): GoatRoute.Thread? {
        if (environmentId.isNullOrBlank() || threadId.isNullOrBlank()) return null
        val route = GoatRoute.Thread(GoatThreadTarget.Existing(GoatThreadRef(environmentId, threadId)))
        return route.takeIf(canDraw)
    }
}

/**
 * Pure Work-section visibility, partitioning, search validation/filtering and copy rules matching RN
 * `MobileBotWork.tsx:166-186,540-665`, `MobileBotTaskList.tsx`, `MobileBotTaskSearch.tsx`, `MobileBotPeek.tsx`.
 */
object GoatBotHomeWorkLogic {
    const val COLLAPSED_FINISHED_LIMIT: Int = 2
    const val TASK_SEARCH_MAX_BYTES: Int = 256
    const val TASK_SEARCH_MAX_RESULTS: Int = 50

    const val SEARCH_TOO_LONG = "Search text is too long for task titles."
    const val SEARCH_NONE = "No matching tasks."
    const val SEARCH_PARTIAL = "Some results could not be checked."
    const val SEARCH_CAPPED = "More tasks may exist. Narrow your search."
    const val SEARCH_ENDED_EARLY = "Search ended early."
    const val SEARCH_FAILED = "Couldn't search tasks."

    /** RN `mobileBotHomeListShown` (`goatBotHomeMode.ts:80-92`) + `!refused` (`MobileBotWork.tsx:183`). */
    fun isWorkListEnabled(snapshot: GoatBotFullSnapshot?): Boolean =
        snapshot != null &&
            snapshot.isOnline &&
            snapshot.refusedBy == null &&
            snapshot.taskThreadsSupported &&
            (!snapshot.isMember || snapshot.membersSupported)

    /** RN `MobileBotWork.tsx:550`: mounted only while connected, enabled and `goatBotTaskLookupSearch` is true. */
    fun showTaskSearch(snapshot: GoatBotFullSnapshot?): Boolean =
        snapshot != null &&
            snapshot.environmentId != null &&
            isWorkListEnabled(snapshot) &&
            snapshot.taskSearchSupported

    /** RN `MobileBotWork.tsx:542-549` & `MobileBotFollowedThread.tsx:91-97`. */
    fun visibleFollowedThreads(snapshot: GoatBotFullSnapshot?): List<GoatBotFollowedThread> =
        if (snapshot == null || snapshot.environmentId == null || !snapshot.threadFollowsSupported) {
            emptyList()
        } else {
            snapshot.followedThreads
        }

    /** RN `MobileBotWork.tsx:613-624`: offline or server-unsupported work notice. */
    fun workUnavailableMessage(snapshot: GoatBotFullSnapshot?, botName: String): String? {
        if (snapshot == null || isWorkListEnabled(snapshot) || snapshot.refusedBy != null) return null
        return if (!snapshot.isOnline) {
            "$botName's tasks are unavailable while the computer is offline."
        } else {
            "Tasks can't be listed from this server right now."
        }
    }

    /** RN `MobileBotTaskList.tsx:208-217`: running, waiting, finished (collapsed to 2), and snoozed. */
    fun partitionTasks(tasks: List<GoatBotWorkTask>, showAllFinished: Boolean): GoatBotWorkPartition {
        val snoozed = tasks.filter { it.snoozed }
        val active = tasks.filterNot { it.snoozed }
        val running = active.filter { it.section == GoatBotWorkSection.RUNNING }
        val waiting = active.filter { it.section == GoatBotWorkSection.WAITING }
        val finished = active.filter { it.section == GoatBotWorkSection.FINISHED }
        val visibleFinished = if (showAllFinished) finished else finished.take(COLLAPSED_FINISHED_LIMIT)
        return GoatBotWorkPartition(
            running = running,
            waiting = waiting,
            visibleFinished = visibleFinished,
            totalFinishedCount = finished.size,
            snoozed = snoozed,
        )
    }

    /** RN `taskSearchTooLong` (`useMobileBotTaskSearch.ts:52-54`). */
    fun isTaskSearchTooLong(text: String): Boolean =
        text.trim().toByteArray(Charsets.UTF_8).size > TASK_SEARCH_MAX_BYTES

    /** RN `taskSearchQuery` (`useMobileBotTaskSearch.ts:46-49`). */
    fun normalizedSearchQuery(text: String): String? {
        val trimmed = text.trim()
        return if (trimmed.isNotEmpty() && !trimmed.contains('\u0000') && !isTaskSearchTooLong(trimmed)) {
            trimmed
        } else {
            null
        }
    }

    /** Pure case-insensitive title filter capped at [TASK_SEARCH_MAX_RESULTS] (`useMobileBotTaskSearch.ts:15,139-150`). */
    fun filterTasks(tasks: List<GoatBotWorkTask>, query: String): GoatBotTaskSearchResult {
        val needle = normalizedSearchQuery(query) ?: return GoatBotTaskSearchResult(tasks = emptyList())
        val matched = tasks.filter { it.title.contains(needle, ignoreCase = true) }
        val capped = matched.size > TASK_SEARCH_MAX_RESULTS
        val hits = matched.take(TASK_SEARCH_MAX_RESULTS).map { task ->
            GoatBotTaskSearchHit(
                taskId = task.taskId,
                title = task.title,
                startedLabel = task.startedLabel,
                ownThread = task.ownThread,
            )
        }
        return GoatBotTaskSearchResult(tasks = hits, capped = capped)
    }

    /** RN `statusLine` (`MobileBotTaskSearch.tsx:21-31`). */
    fun searchStatusLine(state: GoatBotTaskSearchUiState): String? {
        if (state.tooLong) return SEARCH_TOO_LONG
        if (state.loading) return null
        if (state.failed) return SEARCH_FAILED
        val result = state.result ?: return null
        val isComplete = !result.partial && !result.endedEarly
        val lines = buildList {
            if (isComplete && result.tasks.isEmpty()) add(SEARCH_NONE)
            if (result.partial) add(SEARCH_PARTIAL)
            if (result.capped) add(SEARCH_CAPPED) else if (result.endedEarly) add(SEARCH_ENDED_EARLY)
        }
        return lines.takeIf { it.isNotEmpty() }?.joinToString(" ")
    }

    /** RN `mobileBotTaskLabel` (`MobileBotWorkRow.tsx:38-56`). */
    fun taskAccessibilityLabel(task: GoatBotWorkTask, words: GoatBotTaskWords = GoatBotTaskWords()): String = buildList {
        add(task.title)
        add(task.statusLabel)
        if (task.lastActivityLabel.isNotBlank()) add(task.lastActivityLabel)
        if (task.unread) add(words.unread)
        if (task.pinned) add(words.pinned)
        task.workKind?.let { add(words.kind ?: it.label) }
    }.joinToString(", ")

    /** RN `MobileBotPeek.tsx:118-120`. */
    fun peekMetadataLine(task: GoatBotWorkTask, words: GoatBotTaskWords = GoatBotTaskWords()): String = buildList {
        add(task.statusLabel)
        task.attemptLabel?.takeIf { it.isNotBlank() }?.let { add(it) }
        if (task.unread) add(words.unread)
        if (task.pinned) add(words.pinned)
    }.joinToString(" · ")
}

/** UI state owned by [GoatBotFullViewModel], including chat, composer, Home Work, Search and Task Peek. */
data class GoatBotFullUiState(
    val loadState: GoatBotLoadState = GoatBotLoadState.Idle,
    val composerText: String = "",
    /** The other bot the text is written to. It lives beside the text, so the two never part. */
    val composerTarget: GoatBotComposerTarget? = null,
    /** What the text quotes. It is kept with the unsent words of its chat, because the original is in that chat. */
    val composerQuote: QuotedMessage? = null,
    /** What the held message being edited quotes. The computer keeps it, so it cannot be taken off here. */
    val editingQueuedQuote: QuotedMessage? = null,
    val isSending: Boolean = false,
    val answeringMessageIds: Set<String> = emptySet(),
    val respondingApprovalId: String? = null,
    val closedApprovalIds: Set<String> = emptySet(),
    val savingProposalIds: Set<String> = emptySet(),
    val settledProposals: Map<String, GoatBotProposalStatus> = emptyMap(),
    val togglingRoutineIds: Set<String> = emptySet(),
    val runningRoutineIds: Set<String> = emptySet(),
    val pendingRunConfirmation: GoatBotRunConfirmation? = null,
    val showAllRoutines: Boolean = false,
    val actionErrorMessage: String? = null,
    val statusBannerMessage: String? = null,
    val rows: List<GoatBotChatRow> = emptyList(),
    val hasStreamingTail: Boolean = false,
    val canSubmit: Boolean = false,
    val visibleRoutines: List<GoatBotRoutine> = emptyList(),
    /** Injected-clock reading taken when this state was rendered; screens format relative times with it. */
    val nowMillis: Long = 0L,
    val homeSheetOpen: Boolean = false,
    val homeTab: GoatBotHomeTab = GoatBotHomeTab.HOME,
    val showAllFinishedTasks: Boolean = false,
    val expandedWorkTaskIds: Set<String> = emptySet(),
    val showSnoozedTasks: Boolean = false,
    val peekTaskId: String? = null,
    /** The search hit a Peek was opened from, so tasks outside the work list still open (RN MobileBotTaskSearch.tsx:95-103). */
    val peekSearchHit: GoatBotTaskSearchHit? = null,
    val peekLoading: Boolean = false,
    /** The Peek's messages failed to load (RN MobileBotPeek.tsx:352 "Couldn't load this thread's messages."). */
    val peekFailed: Boolean = false,
    val peekData: GoatBotTaskPeek? = null,
    val stoppingFollowedThreadKeys: Set<String> = emptySet(),
    val taskSearch: GoatBotTaskSearchUiState = GoatBotTaskSearchUiState(),
    val isSwitchingChat: Boolean = false,
    val isLoadingOlderHistory: Boolean = false,
    /** The last older page did not arrive. The chat offers to try again. */
    val olderHistoryFailed: Boolean = false,
    val isRefreshing: Boolean = false,
    val findOpen: Boolean = false,
    val findOpenId: Int = 0,
    val findQuery: String = "",
    val findMatchEntryIds: List<String> = emptyList(),
    val findMatches: List<ConversationFindMatch> = emptyList(),
    val findSelectedIndex: Int = -1,
    val focusedFindMatch: ConversationFindMatch? = null,
    val attachments: List<GoatBotDraftAttachment> = emptyList(),
    val preparingAttachments: Boolean = false,
    val pendingResetMemoryConfirmation: Boolean = false,
    val isResettingMemory: Boolean = false,
    val isResettingSession: Boolean = false,
    val isStoppingRun: Boolean = false,
    /** How often Stop was pressed in this chat. */
    val stopRequests: Int = 0,
    val draftOccupiedAlertVisible: Boolean = false,
    val modelPickerOpen: Boolean = false,
    val showsStopAction: Boolean = false,
    val composerMenuActions: List<GoatBotComposerMenuAction> = emptyList(),
    /** Steer or Queue as picked in this chat; null follows Settings. */
    val followUpChoice: ComposerDispatchMode? = null,
    val sendGeneration: Int = 0,
    /** The message the computer holds whose text is in the message box. */
    val editingQueuedId: String? = null,
    /** The chat that message belongs to. Its text must not reach another one. */
    val editingQueuedThreadId: String? = null,
    val botFilesPhase: GoatBotFilesLoadPhase = GoatBotFilesLoadPhase.IDLE,
    val botFiles: List<GoatBotLibraryFile> = emptyList(),
    val botFilesTruncated: Boolean = false,
    val botFilesSupported: Boolean = true,
    val botFilesError: String? = null,
    val botFilesFilter: GoatBotFilesFilter = GoatBotFilesFilter.ALL,
    val botFilesSearchQuery: String = "",
    val botFilesVisibleLimit: Int = GoatBotFilesFormatting.PAGE_SIZE,
    val presentedFilePreview: GoatBotPresentedFilePreview? = null,
) {
    val snapshot: GoatBotFullSnapshot?
        get() = (loadState as? GoatBotLoadState.Loaded)?.snapshot
}

/** Isolated transcript slice excluding composer text, streaming token deltas, and wall-clock churn. */
data class GoatBotTranscriptState(
    val settledRows: List<GoatBotChatRow> = emptyList(), val hasStreaming: Boolean = false,
    val streamingId: String? = null, val hasMoreHistory: Boolean = false,
    /** Where the reply that is being written stands in its group, so nothing moves when it is finished. */
    val streamingPosition: GoatBotGroupPosition = GoatBotGroupPosition.SINGLE,
    val isLoadingOlderHistory: Boolean = false, val olderHistoryFailed: Boolean = false, val canAnswer: Boolean = false,
    val isMember: Boolean = false, val avatar: String = "", val avatarColor: String? = null,
    val avatarImageUrl: String? = null, val avatarCrop: String? = null,
    val botId: String? = null, val environmentId: String? = null, val activeThreadId: String? = null,
    val answeringMessageIds: Set<String> = emptySet(), val respondingApprovalId: String? = null,
    val closedApprovalIds: Set<String> = emptySet(), val settledProposals: Map<String, GoatBotProposalStatus> = emptyMap(),
    val savingProposalIds: Set<String> = emptySet(), val proposalNowMillis: Long = 0L,
    val activityPlacement: GoatBotActivityPlacement = GoatBotActivityPlacement.EMPTY,
    val showsTaskSteps: Boolean = false, val editingQueuedId: String? = null,
) {
    val hasAnyRows: Boolean get() = settledRows.isNotEmpty() || hasStreaming
    internal fun toEntryBodyState(botName: String): GoatBotFullUiState = GoatBotFullUiState(
        loadState = GoatBotLoadState.Loaded(
            GoatBotFullSnapshot(
                botName = botName, machineName = "", isOnline = canAnswer, entries = emptyList(),
                routines = emptyList(), isMember = isMember, isTaskView = showsTaskSteps, avatar = avatar,
                avatarColor = avatarColor, avatarImageUrl = avatarImageUrl, avatarCrop = avatarCrop,
                botId = botId, environmentId = environmentId, activeThreadId = activeThreadId,
            ),
        ),
        answeringMessageIds = answeringMessageIds, respondingApprovalId = respondingApprovalId,
        closedApprovalIds = closedApprovalIds, settledProposals = settledProposals,
        savingProposalIds = savingProposalIds, nowMillis = proposalNowMillis, editingQueuedId = editingQueuedId,
    )
}

internal fun GoatBotFullUiState.extractStreamingEntry(): GoatBotEntry.Bot? =
    ((rows.lastOrNull() as? GoatBotChatRow.Item)?.entry as? GoatBotEntry.Bot)?.takeIf { it.id.startsWith("streaming-") }

internal fun GoatBotFullUiState.toTranscriptState(): GoatBotTranscriptState {
    val snap = snapshot
    val showsTaskSteps = snap?.showsTaskSteps == true
    val streaming = extractStreamingEntry()
    val placement = computeGoatBotActivityPlacement(
        entries = snap?.entries.orEmpty(),
        activeRunRunning = !snap?.activeRunId.isNullOrBlank(),
        taskId = snap?.taskId,
        isTaskView = snap?.isTaskView == true,
    )
    val shown = goatBotShownRows(rows) { row ->
        row.entry.id in placement.foldedWorkLogIds || (!showsTaskSteps && row.entry is GoatBotEntry.WorkLog)
    }
    val settled = if (streaming != null) shown.dropLast(1) else shown
    return GoatBotTranscriptState(
        settledRows = settled, hasStreaming = streaming != null, streamingId = streaming?.id, editingQueuedId = editingQueuedId,
        streamingPosition = (shown.lastOrNull() as? GoatBotChatRow.Item)?.position?.takeIf { streaming != null } ?: GoatBotGroupPosition.SINGLE,
        hasMoreHistory = snap?.hasMoreHistory == true, isLoadingOlderHistory = isLoadingOlderHistory,
        olderHistoryFailed = olderHistoryFailed && !isLoadingOlderHistory,
        canAnswer = snap?.isOnline == true, isMember = snap?.isMember == true,
        avatar = snap?.avatar.orEmpty(), avatarColor = snap?.avatarColor,
        avatarImageUrl = snap?.avatarImageUrl, avatarCrop = snap?.avatarCrop,
        botId = snap?.botId, environmentId = snap?.environmentId, activeThreadId = snap?.activeThreadId,
        answeringMessageIds = answeringMessageIds, respondingApprovalId = respondingApprovalId,
        closedApprovalIds = closedApprovalIds, settledProposals = settledProposals,
        savingProposalIds = savingProposalIds, proposalNowMillis = proposalBoundaryNowMillis(settled, nowMillis),
        activityPlacement = placement,
        showsTaskSteps = showsTaskSteps,
    )
}

private fun proposalBoundaryNowMillis(rows: List<GoatBotChatRow>, nowMillis: Long): Long {
    var hasProposal = false; var anyExpired = false; var maxExpired = Long.MIN_VALUE; var minFuture = Long.MAX_VALUE
    for (row in rows) {
        val exp = ((row as? GoatBotChatRow.Item)?.entry as? GoatBotEntry.Proposal)?.proposal?.expiresAtMillis ?: continue
        hasProposal = true
        if (exp <= nowMillis) { anyExpired = true; if (exp > maxExpired) maxExpired = exp } else if (exp < minFuture) minFuture = exp
    }
    return when { !hasProposal -> 0L; anyExpired -> maxExpired; minFuture > Long.MIN_VALUE -> minFuture - 1L; else -> Long.MIN_VALUE }
}

internal fun localDayEpoch(nowMillis: Long, zone: ZoneId): Long =
    Instant.ofEpochMilli(nowMillis).atZone(zone).toLocalDate().toEpochDay()

internal fun renderGoatBotUiState(
    state: GoatBotFullUiState,
    now: Long,
    zone: ZoneId,
    locale: Locale,
    reusableRows: List<GoatBotChatRow>? = null,
): GoatBotFullUiState {
    val snap = (state.loadState as? GoatBotLoadState.Loaded)?.snapshot
    val visibleEntries = GoatBotCleanView.filterEntries(snap)
    val sorted = GoatBotRoutineFormat.sort(snap?.routines.orEmpty())
    val findMatches = if (state.findOpen && state.findQuery.isNotBlank()) {
        GoatBotFindMatches.findMatches(visibleEntries, state.findQuery)
    } else {
        emptyList()
    }
    val findMatchEntryIds = findMatches.map { it.entryId }
    val selectedFind = when {
        findMatches.isEmpty() -> -1
        state.findSelectedIndex in findMatches.indices -> state.findSelectedIndex
        else -> findMatches.lastIndex
    }
    val resolvedFocusedFind = if (!state.findOpen || findMatches.isEmpty()) {
        null
    } else {
        state.focusedFindMatch?.takeIf { prev ->
            findMatches.any { it.entryId == prev.entryId && it.occurrence == prev.occurrence }
        } ?: findMatches.getOrNull(selectedFind)
    }
    val hasDraft = state.preparingAttachments || state.composerText.isNotBlank() || state.attachments.isNotEmpty()
    val hasActiveRun = !snap?.activeRunId.isNullOrBlank()
    val chatReady = snap?.isOnline == true &&
        snap.refusedBy == null &&
        snap.availability == GoatBotAvailability.READY
    val nextRows = reusableRows ?: GoatBotTimeline.build(visibleEntries, zone, now, locale)
    return state.copy(
        rows = nextRows,
        nowMillis = now,
        canSubmit = !state.preparingAttachments && snap?.canSubmitDraft(state.composerText, state.attachments.size) == true,
        visibleRoutines = if (state.showAllRoutines) sorted else sorted.take(GoatBotRoutineFormat.VISIBLE_LIMIT),
        findMatchEntryIds = findMatchEntryIds,
        findMatches = findMatches,
        findSelectedIndex = selectedFind,
        focusedFindMatch = resolvedFocusedFind,
        showsStopAction = !hasDraft && hasActiveRun,
        composerMenuActions = if (chatReady || snap?.attachmentRelayUnavailable == true) GoatBotComposerMenuResolver.actions(snap) else emptyList(),
    )
}

/**
 * The task the Peek shows: the work-list task with that id, or else the search hit it was opened from (RN opens a
 * task by id and title whether or not it is in the current work list, MobileBotWork.tsx:267).
 */
internal fun GoatBotFullUiState.peekTask(): GoatBotWorkTask? {
    val id = peekTaskId ?: return null
    val snapshot = snapshot ?: return null
    if (!GoatBotHomeWorkLogic.isWorkListEnabled(snapshot)) return null
    snapshot.workTasks.firstOrNull { it.taskId == id }?.let { return it }
    val hit = peekSearchHit?.takeIf { it.taskId == id } ?: return null
    return GoatBotWorkTask(
        taskId = hit.taskId,
        title = hit.title,
        section = GoatBotWorkSection.FINISHED,
        statusLabel = "",
        startedLabel = hit.startedLabel,
        ownThread = hit.ownThread,
    )
}

/**
 * The error to alert over the open Home sheet, so a failed Home action is not hidden in the chat under it
 * (RN MobileBotFollowedThread.tsx:48 alerts "Could not stop following this thread.").
 */
internal fun GoatBotFullUiState.homeSheetAlert(): String? = actionErrorMessage?.takeIf { homeSheetOpen }
