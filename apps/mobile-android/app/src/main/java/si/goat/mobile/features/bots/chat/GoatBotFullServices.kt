package si.goat.mobile.features.bots.chat

import si.goat.mobile.core.rpc.currentQuote
import si.goat.mobile.features.threads.ComposerSelection
import si.goat.mobile.preview.PreviewFixtures
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.preview.PREVIEW_STUDIO_LABEL
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskModelSelection
import si.goat.mobile.features.settings.scheduledtasks.ScheduledTaskUpsertRequest
import si.goat.mobile.features.settings.scheduledtasks.SettingsScheduledTaskPreviewStore
import si.goat.mobile.preview.SettingsSuiteFixtures
import si.goat.mobile.features.settings.scheduledtasks.SettingsTaskPatch
import si.goat.mobile.features.settings.pages.section
import si.goat.mobile.features.settings.pages.threads
import si.goat.mobile.features.settings.M4CServiceError

interface GoatBotFullService {
    suspend fun saveCheckIn(context: BotRoutineContext, request: ScheduledTaskUpsertRequest): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("upsertScheduledTask"))

    suspend fun deleteRoutine(context: BotRoutineContext, routineId: String): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("deleteScheduledTask"))

    suspend fun loadSnapshot(): M4CResult<GoatBotFullSnapshot>

    /** The chat as this phone saved it, without asking the computer. Null when nothing is saved. */
    suspend fun loadSavedSnapshot(): GoatBotFullSnapshot? = null

    suspend fun sendMessage(text: String): M4CResult<GoatBotFullSnapshot>

    suspend fun resetSession(): M4CResult<GoatBotFullSnapshot>

    suspend fun readApproval(requestId: String): M4CResult<GoatBotApprovalRequest?>

    suspend fun respondToApproval(requestId: String, optionId: String): M4CResult<GoatBotFullSnapshot>

    suspend fun resolveProposal(proposalId: String, accept: Boolean): M4CResult<GoatBotFullSnapshot>

    suspend fun answerQuestion(messageId: String, optionIndex: Int): M4CResult<GoatBotFullSnapshot>

    /** Submits a freeform custom answer to an open bot question (`S1-03`, `GoatBotMessageParts.tsx:473`). */
    suspend fun answerQuestionFreeform(messageId: String, text: String): M4CResult<GoatBotFullSnapshot> =
        sendMessage(text)

    /** Answers all questions of one request together. The answers go by question id, each with the values of its options or the person's own words. */
    suspend fun answerQuestionForm(messageId: String, answers: Map<String, List<String>>): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("answerQuestionForm"))

    /** Persists the user's visit/read cursor for the active bot conversation (`S1-02`). */
    suspend fun markVisited(threadId: String, visitedAtMillis: Long) {}

    suspend fun setRoutineEnabled(routineId: String, enabled: Boolean): M4CResult<GoatBotFullSnapshot>

    suspend fun runRoutineNow(routineId: String): M4CResult<GoatBotFullSnapshot>

    /** Opens a fresh chat tab for this bot (`MobileBotChatSwitcher.tsx:119-122`, `channel.botChatTab` op=open). */
    suspend fun openNewChat(): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("openNewChat"))

    /** Reopens the most recently closed chat tab (`MobileBotChatSwitcher.tsx:129`, `channel.botChatTab` op=reopen). */
    suspend fun reopenClosedChat(): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("reopenClosedChat"))

    /** Closes an open chat tab (`MobileBotChatSwitcher.tsx:140`, `bot_chat_tab` op=close; `S3-04`). */
    suspend fun closeChatTab(threadId: String): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("closeChatTab"))

    /** Gives a chat a title of the person's own. */
    suspend fun renameChatTab(threadId: String, title: String): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("rename_thread"))

    /** Switches to a specific bot chat tab (supports >32 tabs). */
    suspend fun selectChatTab(tabId: String, threadId: String): M4CResult<GoatBotFullSnapshot> =
        loadSnapshot()

    /** Shows the chat a thread is, while the bot has that chat open. Else the current chat stays. */
    suspend fun openChat(threadId: String): M4CResult<GoatBotFullSnapshot> = loadSnapshot()

    /** Proactive bot actions (`proactive_action`; `S3-08`). */
    suspend fun loadProactiveBriefings(limit: Int = 10): M4CResult<GoatBotProactiveState> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("proactive_action"))

    suspend fun runProactiveNow(forceIncludeRecent: Boolean = false): M4CResult<GoatBotProactiveState> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("proactive_action"))

    suspend fun dismissProactiveBriefing(briefingId: String): M4CResult<GoatBotProactiveState> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("proactive_action"))

    suspend fun markProactiveBriefingRead(briefingId: String): M4CResult<GoatBotProactiveState> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("proactive_action"))

    suspend fun snoozeProactiveItem(causeKey: String, untilMs: Long): M4CResult<GoatBotProactiveState> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("proactive_action"))

    suspend fun muteProactiveSource(
        kind: GoatBotProactiveSourceKind,
        sourceId: String,
        muted: Boolean,
    ): M4CResult<GoatBotProactiveState> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("proactive_action"))

    suspend fun prepareProactiveDraftSend(draftId: String): M4CResult<GoatBotProactiveDraftChallenge> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("proactive_action"))

    suspend fun sendProactiveDraftConfirmed(
        draftId: String,
        approvalNonce: String,
        expectedChannelId: String,
        expectedThreadTs: String? = null,
        text: String,
    ): M4CResult<GoatBotProactiveState> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("proactive_action"))

    suspend fun discardProactiveDraft(draftId: String): M4CResult<GoatBotProactiveState> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("proactive_action"))

    /** Loads an earlier page of conversation history (`read_page` with `before` cursor). */
    suspend fun loadOlderHistory(): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("loadOlderHistory"))

    /** Uploads staged composer attachments (`GoatBotComposerAttachments.tsx`, `useMobileGoatBotSession.ts`). */
    suspend fun uploadAttachments(
        attachments: List<GoatBotDraftAttachment>,
    ): M4CResult<List<GoatBotDraftAttachment>> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("uploadAttachments"))

    /** Sends a message with uploaded attachments (`GoatBotComposerPane.tsx:456`, `channel.sendInput`). */
    suspend fun sendMessageWithAttachments(
        text: String,
        attachments: List<GoatBotDraftAttachment>,
    ): M4CResult<GoatBotFullSnapshot> =
        if (attachments.isEmpty()) {
            sendMessage(text)
        } else {
            M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("sendMessageWithAttachments"))
        }

    /** [uploadAttachments] for a message with a [context]: a file is bound to the thread that takes the message. */
    suspend fun uploadAttachments(attachments: List<GoatBotDraftAttachment>, context: GoatBotSendContext): M4CResult<List<GoatBotDraftAttachment>> =
        if (context.isRouted) M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("uploadAttachments")) else uploadAttachments(attachments)

    /** Sends a message with its [context]. A service that cannot carry the context refuses, so no recipient is dropped. */
    suspend fun sendMessageWithContext(text: String, attachments: List<GoatBotDraftAttachment>, context: GoatBotSendContext): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("sendMessageWithContext"))

    /** Wipes bot-scoped memory (`GoatBotScreen.tsx:1358`, `goat2SessionActions.ts:48-70`, `GOAT2_MEMORY_METHODS.resetBotMemory`). */
    suspend fun resetBotMemory(): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("resetBotMemory"))

    /** Interrupts the bot's active turn (`useGoatBotTurnStop.ts:138`, `thread.interrupt`). */
    suspend fun stopActiveRun(): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("stopActiveRun"))

    /** Creates a new routine on the host (`GoatBotComposerMenu.tsx:47,91`, `MobileBotWork.tsx:407-411`). */
    suspend fun createRoutine(prompt: String): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("createRoutine"))

    /** Updates the bot's model selection (`GoatBotModelPill.tsx:37`, `useGoatBotSettingsSheet.ts:68`). */
    suspend fun selectModel(selection: ComposerSelection): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("selectModel"))

    /** Searches this bot's tasks by title (`useMobileBotTaskSearch.ts:97-110`, `channelEnvironment.searchBotTasks`). */
    suspend fun searchBotTasks(query: String): M4CResult<GoatBotTaskSearchResult> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("searchBotTasks"))

    /** Stops following a thread from Home Work (`MobileBotFollowedThread.tsx:37-47`, `channelEnvironment.stopFollowingThread`). */
    suspend fun stopFollowingThread(environmentId: String, threadId: String): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("stopFollowingThread"))

    /** Persists a hidden Home suggestion for this bot (`MobileBotSuggested.tsx:62`, `hideMobileBotSuggestion`). */
    suspend fun hideSuggestion(suggestionId: GoatBotSuggestionId): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("hideSuggestion"))

    /** Loads Task Peek thread activity and child threads (`MobileBotWork.tsx:229-233`, `MobileBotPeek.tsx:281-284`). */
    suspend fun loadTaskPeek(taskId: String): M4CResult<GoatBotTaskPeek?> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("loadTaskPeek"))

    /** Fetches cached bytes for a host-managed custom bot avatar path (`/api/bots/avatars/av_<32hex>.<ext>`). */
    suspend fun loadAvatarImage(url: String): ByteArray? = null

    /** Emits ticks when live thread events, streaming deltas, bot profiles, or provider catalogs change. */
    fun observeUpdates(): kotlinx.coroutines.flow.Flow<Unit> = kotlinx.coroutines.flow.emptyFlow()

    /** What a chat that could not load waits for. A service that says nothing here is not asked again by itself. */
    fun observeLink(): kotlinx.coroutines.flow.Flow<GoatBotLink> = kotlinx.coroutines.flow.emptyFlow()

    /** Rebuilds the snapshot from live in-memory state (thread events, deltas, roster) with zero extra RPCs. */
    suspend fun refreshFromLocalState(): M4CResult<GoatBotFullSnapshot> = loadSnapshot()

    /** Forces a fresh host reload (`read_page` + roster/metadata) for Pull-to-Refresh (`S2-P1-13`). */
    suspend fun refreshSnapshot(): M4CResult<GoatBotFullSnapshot> = loadSnapshot()

    /** Lists real bot files via `list_bot_artifacts` (with hydrated `artifact_list`/`artifact_get` fallback, `S2-P1-8`). */
    suspend fun loadBotFiles(): M4CResult<GoatBotFilesListingResult> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("loadBotFiles"))

    /** Reads an inline preview for a bot file via `read_bot_artifact` or `artifact_read_text` (`S2-P1-8`). */
    suspend fun readBotFilePreview(file: GoatBotLibraryFile): M4CResult<GoatBotFilePreview> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("readBotFilePreview"))
}

class UnconfiguredGoatBotFullService : GoatBotFullService {
    override suspend fun loadSnapshot() = missing<GoatBotFullSnapshot>("loadSnapshot")

    override suspend fun sendMessage(text: String) = missing<GoatBotFullSnapshot>("sendMessage")

    override suspend fun resetSession() = missing<GoatBotFullSnapshot>("resetSession")

    override suspend fun readApproval(requestId: String) = missing<GoatBotApprovalRequest?>("readApproval")

    override suspend fun respondToApproval(requestId: String, optionId: String) =
        missing<GoatBotFullSnapshot>("respondToApproval")

    override suspend fun resolveProposal(proposalId: String, accept: Boolean) =
        missing<GoatBotFullSnapshot>("resolveProposal")

    override suspend fun answerQuestion(messageId: String, optionIndex: Int) =
        missing<GoatBotFullSnapshot>("answerQuestion")

    override suspend fun setRoutineEnabled(routineId: String, enabled: Boolean) =
        missing<GoatBotFullSnapshot>("setRoutineEnabled")

    override suspend fun runRoutineNow(routineId: String) = missing<GoatBotFullSnapshot>("runRoutineNow")

    override suspend fun openNewChat() = missing<GoatBotFullSnapshot>("openNewChat")

    override suspend fun reopenClosedChat() = missing<GoatBotFullSnapshot>("reopenClosedChat")

    override suspend fun uploadAttachments(attachments: List<GoatBotDraftAttachment>) =
        missing<List<GoatBotDraftAttachment>>("uploadAttachments")

    override suspend fun sendMessageWithAttachments(text: String, attachments: List<GoatBotDraftAttachment>) =
        missing<GoatBotFullSnapshot>("sendMessageWithAttachments")

    override suspend fun resetBotMemory() = missing<GoatBotFullSnapshot>("resetBotMemory")

    override suspend fun stopActiveRun() = missing<GoatBotFullSnapshot>("stopActiveRun")

    override suspend fun createRoutine(prompt: String) = missing<GoatBotFullSnapshot>("createRoutine")

    override suspend fun selectModel(selection: ComposerSelection) = missing<GoatBotFullSnapshot>("selectModel")

    override suspend fun searchBotTasks(query: String) = missing<GoatBotTaskSearchResult>("searchBotTasks")

    override suspend fun stopFollowingThread(environmentId: String, threadId: String) =
        missing<GoatBotFullSnapshot>("stopFollowingThread")

    override suspend fun hideSuggestion(suggestionId: GoatBotSuggestionId) =
        missing<GoatBotFullSnapshot>("hideSuggestion")

    override suspend fun loadTaskPeek(taskId: String) = missing<GoatBotTaskPeek?>("loadTaskPeek")

    private fun <T> missing(operation: String): M4CResult<T> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached(operation))
}

object GoatBotFullFixtures {
    const val BOT_NAME = "GOAT Bot"
    val MACHINE_NAME: String get() = PREVIEW_STUDIO_LABEL
    const val PREVIEW_REPLY = "Noted."

    fun snapshot(nowMillis: Long = 0L): GoatBotFullSnapshot = GoatBotFullSnapshot(
        botName = BOT_NAME,
        machineName = MACHINE_NAME,
        environmentId = "env-studio",
        routineContext = BotRoutineContext("env-studio", "proj-goat", "bot-main", ScheduledTaskModelSelection("codex", "gpt-5"),
            goat2 = true, mobileRoutineCrud = true, canWrite = true, canOperate = true),
        isOnline = true,
        entries = listOf(
            GoatBotEntry.Bot(
                id = "welcome",
                text = "Ask me for anything.",
                createdAtMillis = nowMillis,
            ),
        ),
        routines = listOf(
            GoatBotRoutine(
                id = "routine-daily",
                title = "Morning digest",
                prompt = "Summarize overnight changes.",
                enabled = true,
                schedule = GoatBotRoutineSchedule.Calendar(emptySet(), 9, 0),
                nextRunAtMillis = nowMillis + 3_600_000L,
                lastRunAtMillis = null,
                lastRunLabel = null,
                lastFailed = false,
                lastError = null,
            ),
        ),
        chatTabsSupported = true,
        canReopenClosedChat = false,
        canFindInChat = true,
        libraryFiles = listOf(
            GoatBotLibraryFile(
                relativePath = "reports/morning-digest.md",
                sizeBytes = 4_200L,
                updatedAtMillis = nowMillis,
            ),
        ),
        memoryNotes = listOf(
            GoatBotMemoryNote(
                id = "note-1",
                text = "Keep daily summaries short and bulleted.",
                dateLabel = "Today",
            ),
        ),
        availableModels = PreviewFixtures.defaultModels,
        selectedModel = ComposerSelection(),
        computersCount = 1,
        threadFollowsSupported = true,
        taskSearchSupported = true,
        followedThreads = listOf(
            GoatBotFollowedThread(
                environmentId = "env-studio",
                threadId = "thr-release",
                title = "Release verification",
                status = "Running",
                pullRequest = "PR #4820",
                canStopFollowing = true,
            ),
        ),
        workTasks = listOf(
            GoatBotWorkTask(
                taskId = "task-build",
                title = "Audit Android Home parity",
                section = GoatBotWorkSection.RUNNING,
                statusLabel = "Running",
                lastActivityLabel = "2m ago",
                startedLabel = "Started Today, 2:00 PM",
                unread = true,
                workKind = GoatBotWorkKind.CODING,
                remoteHosts = listOf(MACHINE_NAME),
                threads = listOf(
                    GoatBotWorkThreadRef(
                        environmentId = "env-studio",
                        threadId = "thr-audit",
                        title = "Android parity audit",
                    ),
                ),
                activityPreview = listOf(
                    GoatBotPeekActivityItem.WorkFold(
                        key = "fold-1",
                        isRunning = true,
                        durationLabel = "1m 12s",
                        completedSteps = listOf(
                            GoatBotPeekStep("step-1", GoatBotPeekStepKind.READ, "Read MobileBotWork.tsx"),
                            GoatBotPeekStep("step-2", GoatBotPeekStepKind.EDIT, "Updated GoatBotHomeSheet.kt"),
                        ),
                        liveStep = GoatBotPeekStep("step-3", GoatBotPeekStepKind.RUN, "Running unit tests"),
                    ),
                    GoatBotPeekActivityItem.Message(
                        key = "msg-1",
                        text = "Checking suggested actions, followed threads, and task peek wiring.",
                    ),
                ),
            ),
            GoatBotWorkTask(
                taskId = "task-digest",
                title = "Morning digest summary",
                section = GoatBotWorkSection.FINISHED,
                statusLabel = "Done",
                lastActivityLabel = "1h ago",
                startedLabel = "Started Today, 9:00 AM",
                done = true,
                workKind = GoatBotWorkKind.CHORE,
                threads = listOf(
                    GoatBotWorkThreadRef(
                        environmentId = "env-studio",
                        threadId = "thr-digest",
                        title = "Morning digest",
                    ),
                ),
            ),
        ),
    )
}

open class PreviewGoatBotFullService(
    initial: GoatBotFullSnapshot = GoatBotFullFixtures.snapshot(),
    private val clock: () -> Long = System::currentTimeMillis,
) : GoatBotFullService {
    private var current = initial
    internal var sharedTasks: SettingsScheduledTaskPreviewStore? = null
    private val localTasks by lazy { SettingsScheduledTaskPreviewStore({ SettingsSuiteFixtures.snapshot() }, {}) }
    private val tasks get() = sharedTasks ?: localTasks

    override suspend fun saveCheckIn(context: BotRoutineContext, request: ScheduledTaskUpsertRequest): M4CResult<GoatBotFullSnapshot> {
        if (context != current.routineContext || !current.canCheckIn || request.id != context.checkInId ||
            request.threadId != context.threadId || request.projectId != context.projectId) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Cannot save this check-in."))
        }
        return when (val result = tasks.upsert(context.environmentId, request)) {
            is M4CResult.Failure -> result
            is M4CResult.Success -> {
                current = current.copy(routines = current.routines + result.value.toBotRoutine())
                loadSnapshot()
            }
        }
    }

    override suspend fun deleteRoutine(context: BotRoutineContext, routineId: String): M4CResult<GoatBotFullSnapshot> {
        if (current.routineContext != context || !context.canManage || current.routines.none { it.id == routineId }) {
            return M4CResult.Failure(M4CServiceError.NotFound("Routine"))
        }
        if (sharedTasks != null || routineId == context.checkInId) {
            val result = tasks.delete(context.environmentId, routineId)
            if (result is M4CResult.Failure) return result
        }
        current = current.copy(routines = current.routines.filterNot { it.id == routineId })
        return loadSnapshot()
    }
    private var sequence = 0
    private val closedChats = ArrayDeque<List<GoatBotEntry>>()

    override suspend fun loadSnapshot(): M4CResult<GoatBotFullSnapshot> {
        val ctx = current.routineContext
        if (sharedTasks != null && ctx != null) current = current.copy(routines = tasks.forBot(ctx.environmentId, ctx.threadId)
            .map { task -> task.toBotRoutine(current.routines.firstOrNull { it.id == task.id }) })
        return M4CResult.Success(current)
    }

    override suspend fun sendMessage(text: String): M4CResult<GoatBotFullSnapshot> {
        val now = clock()
        current = current.copy(
            entries = current.entries +
                GoatBotEntry.User(nextId("user"), text, now, GoatBotDelivery.SENT, quote = currentQuote()) +
                GoatBotEntry.Bot(nextId("bot"), GoatBotFullFixtures.PREVIEW_REPLY, now),
        )
        return M4CResult.Success(current)
    }

    override suspend fun resetSession(): M4CResult<GoatBotFullSnapshot> {
        current = current.copy(entries = emptyList())
        return M4CResult.Success(current)
    }

    override suspend fun readApproval(requestId: String): M4CResult<GoatBotApprovalRequest?> =
        M4CResult.Success(approval(requestId)?.request)

    override suspend fun respondToApproval(requestId: String, optionId: String): M4CResult<GoatBotFullSnapshot> {
        val request = approval(requestId)?.request
            ?: return M4CResult.Failure(M4CServiceError.NotFound("Approval request"))
        if (request.effectiveOptions.none { it.id == optionId }) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Unknown approval option."))
        }
        current = current.copy(
            entries = current.entries.filterNot { it is GoatBotEntry.Approval && it.request.requestId == requestId },
        )
        return M4CResult.Success(current)
    }

    override suspend fun resolveProposal(proposalId: String, accept: Boolean): M4CResult<GoatBotFullSnapshot> {
        if (current.entries.none { it is GoatBotEntry.Proposal && it.proposal.proposalId == proposalId }) {
            return M4CResult.Failure(M4CServiceError.NotFound("Proposal"))
        }
        val status = if (accept) GoatBotProposalStatus.ACCEPTED else GoatBotProposalStatus.DISMISSED
        current = current.copy(entries = current.entries.map { entry ->
            if (entry is GoatBotEntry.Proposal && entry.proposal.proposalId == proposalId) {
                entry.copy(proposal = entry.proposal.copy(status = status))
            } else {
                entry
            }
        })
        return M4CResult.Success(current)
    }

    override suspend fun answerQuestion(messageId: String, optionIndex: Int): M4CResult<GoatBotFullSnapshot> {
        val question = current.entries.filterIsInstance<GoatBotEntry.Bot>().firstOrNull { it.id == messageId }
            ?: return M4CResult.Failure(M4CServiceError.NotFound("Question"))
        if (!question.isQuestionOpen) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Question is already answered."))
        }
        if (optionIndex !in question.options.indices) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Unknown question option."))
        }
        current = current.copy(entries = current.entries.map { entry ->
            if (entry is GoatBotEntry.Bot && entry.id == messageId) entry.copy(answerIndex = optionIndex) else entry
        })
        return M4CResult.Success(current)
    }

    override suspend fun answerQuestionFreeform(messageId: String, text: String): M4CResult<GoatBotFullSnapshot> {
        val trimmed = text.trim()
        if (trimmed.isEmpty()) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Answer text is required."))
        }
        val question = current.entries.filterIsInstance<GoatBotEntry.Bot>().firstOrNull { it.id == messageId }
            ?: return M4CResult.Failure(M4CServiceError.NotFound("Question"))
        if (!question.isQuestionOpen) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Question is already answered."))
        }
        current = current.copy(entries = current.entries.map { entry ->
            if (entry is GoatBotEntry.Bot && entry.id == messageId) entry.copy(answeredText = trimmed) else entry
        })
        return M4CResult.Success(current)
    }

    override suspend fun setRoutineEnabled(routineId: String, enabled: Boolean): M4CResult<GoatBotFullSnapshot> {
        if (current.routines.none { it.id == routineId }) {
            return M4CResult.Failure(M4CServiceError.NotFound("Routine"))
        }
        current.routineContext?.let { ctx ->
            val result = sharedTasks?.patch(ctx.environmentId, routineId, SettingsTaskPatch(enabled = enabled))
            if (result is M4CResult.Failure) return result
        }
        current = current.copy(routines = current.routines.map { routine ->
            if (routine.id == routineId) routine.copy(enabled = enabled) else routine
        })
        return M4CResult.Success(current)
    }

    override suspend fun runRoutineNow(routineId: String): M4CResult<GoatBotFullSnapshot> {
        val routine = current.routines.firstOrNull { it.id == routineId }
            ?: return M4CResult.Failure(M4CServiceError.ValidationFailed("Unknown routine."))
        if (routine.schedule is GoatBotRoutineSchedule.Webhook) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("This routine starts from webhook deliveries."))
        }
        val now = clock()
        current = current.copy(routines = current.routines.map { item ->
            if (item.id != routineId) {
                item
            } else {
                item.copy(lastRunAtMillis = now, lastRunLabel = "Completed", lastFailed = false, lastError = null)
            }
        })
        return M4CResult.Success(current)
    }

    override suspend fun openNewChat(): M4CResult<GoatBotFullSnapshot> {
        if (current.entries.isNotEmpty()) {
            closedChats.addLast(current.entries)
        }
        current = current.copy(
            entries = emptyList(),
            canReopenClosedChat = closedChats.isNotEmpty(),
        )
        return M4CResult.Success(current)
    }

    override suspend fun reopenClosedChat(): M4CResult<GoatBotFullSnapshot> {
        val previous = closedChats.removeLastOrNull()
            ?: return M4CResult.Failure(M4CServiceError.NotFound("Closed chat"))
        current = current.copy(
            entries = previous,
            canReopenClosedChat = closedChats.isNotEmpty(),
        )
        return M4CResult.Success(current)
    }

    override suspend fun closeChatTab(threadId: String): M4CResult<GoatBotFullSnapshot> {
        val remaining = current.chatTabs.filterNot { it.threadId == threadId }
        current = current.copy(
            chatTabs = remaining,
            activeChatTabId = remaining.firstOrNull()?.tabId,
            canReopenClosedChat = true,
        )
        return M4CResult.Success(current)
    }

    override suspend fun uploadAttachments(
        attachments: List<GoatBotDraftAttachment>,
    ): M4CResult<List<GoatBotDraftAttachment>> {
        val limit = current.maxUploadBytes
        if (limit != null && attachments.any { it.sizeBytes > limit }) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Attachment exceeds upload limit."))
        }
        return M4CResult.Success(attachments)
    }

    override suspend fun sendMessageWithAttachments(
        text: String,
        attachments: List<GoatBotDraftAttachment>,
    ): M4CResult<GoatBotFullSnapshot> {
        val now = clock()
        val names = attachments.joinToString(", ") { it.name }
        val body = when {
            text.isNotBlank() && names.isNotBlank() -> "$text\n[$names]"
            text.isNotBlank() -> text
            else -> "[$names]"
        }
        current = current.copy(
            entries = current.entries +
                GoatBotEntry.User(nextId("user"), body, now, GoatBotDelivery.SENT, quote = currentQuote()) +
                GoatBotEntry.Bot(nextId("bot"), GoatBotFullFixtures.PREVIEW_REPLY, now),
        )
        return M4CResult.Success(current)
    }

    /** Another bot's chat is not on this screen, so a message written to it adds nothing here. */
    override suspend fun sendMessageWithContext(text: String, attachments: List<GoatBotDraftAttachment>, context: GoatBotSendContext): M4CResult<GoatBotFullSnapshot> =
        if (context.isRouted) M4CResult.Success(current) else sendMessageWithAttachments(context.text ?: text, attachments)

    override suspend fun uploadAttachments(attachments: List<GoatBotDraftAttachment>, context: GoatBotSendContext) = uploadAttachments(attachments)

    override suspend fun resetBotMemory(): M4CResult<GoatBotFullSnapshot> {
        current = current.copy(memoryNotes = emptyList())
        return M4CResult.Success(current)
    }

    override suspend fun stopActiveRun(): M4CResult<GoatBotFullSnapshot> {
        current = current.copy(activeRunId = null)
        return M4CResult.Success(current)
    }

    override suspend fun createRoutine(prompt: String): M4CResult<GoatBotFullSnapshot> {
        val trimmed = prompt.trim()
        if (trimmed.isEmpty()) {
            return M4CResult.Failure(M4CServiceError.ValidationFailed("Routine prompt is required."))
        }
        val now = clock()
        val created = GoatBotRoutine(
            id = nextId("routine"),
            title = trimmed.take(48),
            prompt = trimmed,
            enabled = true,
            schedule = GoatBotRoutineSchedule.Calendar(emptySet(), 9, 0),
            nextRunAtMillis = now + 3_600_000L,
            lastRunAtMillis = null,
            lastRunLabel = null,
            lastFailed = false,
            lastError = null,
        )
        current = current.copy(routines = current.routines + created)
        return M4CResult.Success(current)
    }

    override suspend fun selectModel(selection: ComposerSelection): M4CResult<GoatBotFullSnapshot> {
        current = current.copy(selectedModel = selection)
        return M4CResult.Success(current)
    }

    override suspend fun searchBotTasks(query: String): M4CResult<GoatBotTaskSearchResult> =
        M4CResult.Success(GoatBotHomeWorkLogic.filterTasks(current.workTasks, query))

    override suspend fun stopFollowingThread(environmentId: String, threadId: String): M4CResult<GoatBotFullSnapshot> {
        val next = current.followedThreads.filterNot {
            it.environmentId == environmentId && it.threadId == threadId
        }
        current = current.copy(followedThreads = next)
        return M4CResult.Success(current)
    }

    override suspend fun hideSuggestion(suggestionId: GoatBotSuggestionId): M4CResult<GoatBotFullSnapshot> {
        val nextHidden = (current.hiddenSuggestions ?: emptySet()) + suggestionId
        current = current.copy(hiddenSuggestions = nextHidden)
        return M4CResult.Success(current)
    }

    override suspend fun loadTaskPeek(taskId: String): M4CResult<GoatBotTaskPeek?> {
        val task = current.workTasks.firstOrNull { it.taskId == taskId } ?: return M4CResult.Success(null)
        return M4CResult.Success(
            GoatBotTaskPeek(
                taskId = task.taskId,
                activity = task.activityPreview,
                threads = task.threads,
            ),
        )
    }

    override suspend fun loadBotFiles(): M4CResult<GoatBotFilesListingResult> =
        M4CResult.Success(
            GoatBotFilesListingResult(
                files = current.libraryFiles,
                truncated = current.libraryTruncated,
                supported = current.librarySupported,
            ),
        )

    override suspend fun readBotFilePreview(file: GoatBotLibraryFile): M4CResult<GoatBotFilePreview> =
        M4CResult.Success(
            GoatBotFilePreview.Text(
                text = "Preview of ${file.relativePath} (${file.sizeLabel.ifBlank { "preview" }})",
                truncated = false,
            ),
        )

    private fun approval(requestId: String): GoatBotEntry.Approval? =
        current.entries.filterIsInstance<GoatBotEntry.Approval>().firstOrNull { it.request.requestId == requestId }

    private fun nextId(prefix: String): String {
        sequence += 1
        return "$prefix-$sequence"
    }
}
