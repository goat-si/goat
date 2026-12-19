package si.goat.mobile.features.goatbotfull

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
    )
}

class PreviewGoatBotFullService(
    initial: GoatBotFullSnapshot = GoatBotFullFixtures.snapshot(),
    private val clock: () -> Long = System::currentTimeMillis,
) : GoatBotFullService {
    private var current = initial
    private var sequence = 0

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

    private fun approval(requestId: String): GoatBotEntry.Approval? =
        current.entries.filterIsInstance<GoatBotEntry.Approval>().firstOrNull { it.request.requestId == requestId }

    private fun nextId(prefix: String): String {
        sequence += 1
        return "$prefix-$sequence"
    }
}
