package si.goat.mobile.features.threads

import org.json.JSONObject

/** Preserve #6558's event identity and resolution flags, preferring rich item payloads over fold fallbacks. */
internal fun ThreadDetailSnapshot.openQuestions(): List<PendingUserInput> =
    (items.mapNotNull { it.ask?.takeIf { ask -> ask.selectedAnswer == null }?.asRequest() } + pendingUserInputs)
        .distinctBy { it.requestId }

internal fun ThreadDetailSnapshot.openApprovals(): List<PendingApproval> =
    (items.mapNotNull {
        it.approval?.takeIf { approval -> approval.decisionState == InlineDecisionState.PENDING }?.asRequest()
    } + pendingApprovals).distinctBy { it.requestId }

internal fun InlineAskPayload.asRequest() = PendingUserInput(
    requestId = askId,
    questions = questions.ifEmpty {
        listOf(UserInputQuestion(questionId, "", question, options.map { UserInputOption(it) },
            allowCustomAnswer = allowCustomAnswer))
    },
    dismissible = dismissible,
    responseCapability = capability,
)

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
    val raw = optJSONArray("questions") ?: return emptyList()
    return buildList {
        for (i in 0 until raw.length()) {
            val question = raw.optJSONObject(i) ?: continue
            val id = question.optNonNullString("id").takeIf { it.isNotBlank() } ?: continue
            val options = question.optJSONArray("options")
            val choices = buildList {
                if (options != null) for (j in 0 until options.length()) {
                    val entry = options.optJSONObject(j)
                    val value = entry?.optNonNullString("value")?.takeIf(String::isNotBlank)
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
                "acceptForSession" -> ProviderApprovalDecision.ACCEPT_FOR_SESSION
                "acceptAlways" -> ProviderApprovalDecision.ACCEPT_ALWAYS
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
    )
}

private fun JSONObject.optNonNullString(key: String) = if (isNull(key)) "" else optString(key, "")
