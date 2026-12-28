package si.goat.mobile.features.threads

import si.goat.mobile.core.rpc.LiveGoatCoreClientFeedParser
import si.goat.mobile.features.inbox.InboxQuestionOption
import si.goat.mobile.features.inbox.answerValue
import org.json.JSONObject

/** Preserve #6558's event identity and resolution flags, preferring rich item payloads over fold fallbacks. */
internal fun ThreadDetailSnapshot.openQuestions(): List<PendingUserInput> =
    (items.mapNotNull { it.ask?.takeIf { ask -> ask.selectedAnswer == null }?.asRequest() } + pendingUserInputs)
        .distinctBy { it.requestId }

internal fun ThreadDetailSnapshot.openApprovals(): List<PendingApproval> =
    (items.mapNotNull {
        it.approval?.takeIf(InlineApprovalPayload::isOpen)?.asRequest()
    } + pendingApprovals).distinctBy { it.requestId }

internal fun InlineAskPayload.asRequest() = PendingUserInput(
    requestId = askId,
    questions = questions.ifEmpty {
        listOf(UserInputQuestion(questionId, "", question, options.indices.mapNotNull(::optionAt), allowCustomAnswer = allowCustomAnswer, isFromSummary = isSummaryOnly))
    },
    dismissible = dismissible && !isItemOnly,
    responseCapability = capability,
    isDecision = isDecision,
    isItemOnly = isItemOnly,
    itemOnlyId = itemOnlyId,
)

/** The id of a request can come again. Then its turn or its item is another one. What one side does not say decides nothing. */
internal fun isAnotherRequest(runId: String?, itemId: String?, otherRunId: String?, otherItemId: String?): Boolean {
    if (!runId.isNullOrEmpty() && !otherRunId.isNullOrEmpty() && runId != otherRunId) return true
    val item = itemId?.removeSuffix("@$runId").orEmpty()
    val other = otherItemId?.removeSuffix("@$otherRunId").orEmpty()
    return item.isNotEmpty() && other.isNotEmpty() && item != other
}

internal val ThreadFeedItem.requestItemId: String? get() = approval?.itemId ?: ask?.itemId

internal fun ThreadFeedItem.isAnotherRequestThan(other: ThreadFeedItem): Boolean = isAnotherRequest(runId, requestItemId, other.runId, other.requestItemId)

/** What answers this option: its value, and its label only without one. As in the Inbox. */
internal fun UserInputOption.answerValue(): String = InboxQuestionOption(label, value).answerValue()

/** The option in row [index] of [InlineAskPayload.options], or null when there is no such row. */
internal fun InlineAskPayload.optionAt(index: Int): UserInputOption? {
    val label = options.getOrNull(index)?.trim() ?: return null
    val known = questions.firstOrNull()?.options ?: optionIdToLabel.map { (id, name) -> UserInputOption(name, id) }
    return known.getOrNull(index)?.takeIf { it.label.trim() == label } ?: known.firstOrNull { it.label.trim() == label } ?: UserInputOption(label)
}

/**
 * The log can have an answer before the reply to mine is here, or without one. True when it is the answer in [params], false when somebody
 * else gave another one first, and null when the log has none.
 */
internal fun ThreadDetailSnapshot?.isMyAnswerInLog(requestId: String, params: JSONObject): Boolean? {
    val logged = this?.items.orEmpty().firstOrNull { it.ask?.askId == requestId && it.ask.selectedAnswer != null && !it.ask.isWithdrawn }?.ask ?: return null
    val outcome = params.optString("outcome")
    if (outcome != "answered" && outcome != "decided") return false
    return logged.copy(selectedAnswer = LiveGoatCoreClientFeedParser.formatResolvedAnswer(params, outcome, logged)).shownAnswer() == logged.shownAnswer()
}

/** One answer to a request that asks a single question. */
internal fun InlineAskPayload.answeredWith(answer: String) = mapOf(asRequest().questions.first().id to listOf(answer))

/** What the bot chat shows of an answer. [row] is its option, and [isOwnWords] is true only when no option fits. */
internal data class ShownAnswer(val text: String, val row: Int?, val isOwnWords: Boolean)

/** The log keeps the values. An answer is matched by value first, then by label, so the value decides between two equal labels. */
internal fun InlineAskPayload.shownAnswer(): ShownAnswer? {
    val answer = selectedAnswer?.trim()?.takeIf { !isWithdrawn } ?: return null
    if (questions.size <= 1) {
        val rows = options.indices.map { optionAt(it) }
        val row = rows.indexOfFirst { it?.value?.trim() == answer }.takeIf { it >= 0 }
            ?: rows.indexOfFirst { it?.label?.trim().equals(answer, ignoreCase = true) }.takeIf { it >= 0 }
        if (row != null) return ShownAnswer(options[row], row, isOwnWords = false)
    }
    if (answer.isEmpty()) return null
    val offered = asRequest().questions.flatMap { it.options }
    fun label(part: String) = (offered.firstOrNull { it.value == part } ?: offered.firstOrNull { it.label.trim() == part })?.label
    // The choices of a question that takes several, or the answers of a form.
    val parts = answer.split(", ").map { it to label(it) }
    val fits = parts.all { it.second != null }
    return ShownAnswer(if (fits || questions.size > 1) parts.joinToString(", ") { it.second ?: it.first } else answer, row = null, isOwnWords = !fits)
}

private fun InlineApprovalPayload.asRequest() = request ?: PendingApproval(
    approvalId, requestKind(riskLabel), detail = command,
)

private fun requestKind(kind: String) = when (kind) {
    "file-read", "file_read" -> ProviderRequestKind.FILE_READ
    "file-change", "file_change" -> ProviderRequestKind.FILE_CHANGE
    "mcp-elicitation", "mcp_elicitation" -> ProviderRequestKind.MCP_ELICITATION
    "command" -> ProviderRequestKind.COMMAND
    else -> ProviderRequestKind.PERMISSION
}

internal fun JSONObject.responseCapability(): RequestResponseCapability =
    when (optNonNullString("responseCapability")) {
        "", "live" -> RequestResponseCapability.LIVE
        else -> RequestResponseCapability.NOT_RESUMABLE
    }

internal fun JSONObject.questionDetails(): List<UserInputQuestion> {
    // A request that comes without its item has the questions under the second name.
    val raw = optJSONArray("questions") ?: optJSONArray("restartQuestions") ?: return emptyList()
    return buildList {
        for (i in 0 until raw.length()) {
            val question = raw.optJSONObject(i) ?: continue
            val id = question.optNonNullString("id").takeIf { it.isNotBlank() } ?: continue
            val options = question.optJSONArray("options")
            val choices = buildList {
                if (options != null) for (j in 0 until options.length()) {
                    val entry = options.optJSONObject(j)
                    // An empty text is a value too, as in "Submit empty value".
                    val value = (entry?.opt("value") as? String)?.takeIf { it.isNotBlank() || it.isEmpty() }
                        ?: entry?.optNonNullString("id")?.takeIf(String::isNotBlank)
                    val label = entry?.optNonNullString("label")?.ifBlank { value.orEmpty() }
                        ?: options.optString(j, "")
                    if (label.isNotBlank()) add(UserInputOption(
                        label, value, entry?.optNonNullString("description")?.takeIf(String::isNotBlank),
                        entry?.optNonNullString("preview")?.takeIf(String::isNotBlank),
                    ))
                }
            }
            add(UserInputQuestion(
                id, question.optNonNullString("header"), question.optNonNullString("question"), choices,
                multiSelect = question.optBoolean("multiSelect"),
                allowCustomAnswer = question.optBoolean("allowCustomAnswer", true),
                initialAnswer = question.optNonNullString("initialAnswer").takeIf(String::isNotEmpty),
                required = question.optBoolean("required", true),
            ))
        }
    }
}

internal fun JSONObject.approvalDetails(id: String, prompt: String): PendingApproval {
    val raw = optJSONArray("options")
    val choices = buildList {
        if (raw != null) for (i in 0 until raw.length()) {
            val option = raw.optJSONObject(i) ?: continue
            val decision = when (option.optNonNullString("decision")) {
                "accept" -> ProviderApprovalDecision.ACCEPT
                "acceptForSession", "accept_for_session" -> ProviderApprovalDecision.ACCEPT_FOR_SESSION
                "acceptAlways", "accept_always" -> ProviderApprovalDecision.ACCEPT_ALWAYS
                "decline" -> ProviderApprovalDecision.DECLINE
                "cancel" -> ProviderApprovalDecision.CANCEL
                else -> continue
            }
            val label = option.optNonNullString("label")
            if (label.isNotBlank()) add(ProviderApprovalOption(
                decision, label, option.optNonNullString("warning").takeIf(String::isNotBlank),
            ))
        }
    }
    return PendingApproval(
        id, requestKind(optNonNullString("requestKind")), appName = optNonNullString("appName"),
        detail = optNonNullString("detail").ifBlank { prompt },
        reason = optNonNullString("reason").takeIf { it != prompt && it.isNotBlank() },
        options = choices,
        responseCapability = if (raw != null && raw.length() > 0 && choices.isEmpty()) {
            RequestResponseCapability.NOT_RESUMABLE
        } else responseCapability(),
        computerUseApp = optJSONObject("computerUseApp")?.optNonNullString("app")?.trim()?.ifEmpty { null },
        isSingleCall = optJSONObject("codeCellApproval") != null,
        humanApproval = si.goat.mobile.features.settings.agentapprovals.AgentApprovalsCore.projectHumanApprovalCard(this.toString()),
    )
}

private fun JSONObject.optNonNullString(key: String) = if (isNull(key)) "" else optString(key, "")
