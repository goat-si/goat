package si.goat.mobile.features.goatbotfull

import si.goat.mobile.core.ComposerSelection
import si.goat.mobile.core.PreviewFixtures
import si.goat.mobile.features.settings.M4CResult
import si.goat.mobile.features.settings.M4CServiceError

interface GoatBotFullService {
    suspend fun loadSnapshot(): M4CResult<GoatBotFullSnapshot>

    suspend fun sendMessage(text: String): M4CResult<GoatBotFullSnapshot>

    suspend fun resetSession(): M4CResult<GoatBotFullSnapshot>

    suspend fun readApproval(requestId: String): M4CResult<GoatBotApprovalRequest?>

    suspend fun respondToApproval(requestId: String, optionId: String): M4CResult<GoatBotFullSnapshot>

    suspend fun resolveProposal(proposalId: String, accept: Boolean): M4CResult<GoatBotFullSnapshot>

    suspend fun answerQuestion(messageId: String, optionIndex: Int): M4CResult<GoatBotFullSnapshot>

    suspend fun setRoutineEnabled(routineId: String, enabled: Boolean): M4CResult<GoatBotFullSnapshot>

    suspend fun runRoutineNow(routineId: String): M4CResult<GoatBotFullSnapshot>

    /** Opens a fresh chat tab for this bot (`MobileBotChatSwitcher.tsx:119-122`, `channel.botChatTab` op=open). */
    suspend fun openNewChat(): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("openNewChat"))

    /** Reopens the most recently closed chat tab (`MobileBotChatSwitcher.tsx:129`, `channel.botChatTab` op=reopen). */
    suspend fun reopenClosedChat(): M4CResult<GoatBotFullSnapshot> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached("reopenClosedChat"))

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

    private fun <T> missing(operation: String): M4CResult<T> =
        M4CResult.Failure(M4CServiceError.CoreBindingNotAttached(operation))
}

object GoatBotFullFixtures {
    const val BOT_NAME = "GOAT Bot"
    const val MACHINE_NAME = "Studio Mac"
    const val PREVIEW_REPLY = "Noted."

    fun snapshot(nowMillis: Long = 0L): GoatBotFullSnapshot = GoatBotFullSnapshot(
        botName = BOT_NAME,
        machineName = MACHINE_NAME,
        environmentId = "env-studio",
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
    )
}

class PreviewGoatBotFullService(
    initial: GoatBotFullSnapshot = GoatBotFullFixtures.snapshot(),
    private val clock: () -> Long = System::currentTimeMillis,
) : GoatBotFullService {
    private var current = initial
    private var sequence = 0
    private val closedChats = ArrayDeque<List<GoatBotEntry>>()

    override suspend fun loadSnapshot(): M4CResult<GoatBotFullSnapshot> = M4CResult.Success(current)

    override suspend fun sendMessage(text: String): M4CResult<GoatBotFullSnapshot> {
        val now = clock()
        current = current.copy(
            entries = current.entries +
                GoatBotEntry.User(nextId("user"), text, now, GoatBotDelivery.SENT) +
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

    override suspend fun setRoutineEnabled(routineId: String, enabled: Boolean): M4CResult<GoatBotFullSnapshot> {
        if (current.routines.none { it.id == routineId }) {
            return M4CResult.Failure(M4CServiceError.NotFound("Routine"))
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
                GoatBotEntry.User(nextId("user"), body, now, GoatBotDelivery.SENT) +
                GoatBotEntry.Bot(nextId("bot"), GoatBotFullFixtures.PREVIEW_REPLY, now),
        )
        return M4CResult.Success(current)
    }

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

    private fun approval(requestId: String): GoatBotEntry.Approval? =
        current.entries.filterIsInstance<GoatBotEntry.Approval>().firstOrNull { it.request.requestId == requestId }

    private fun nextId(prefix: String): String {
        sequence += 1
        return "$prefix-$sequence"
    }
}
