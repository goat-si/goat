package si.goat.mobile.features.threads

import org.json.JSONObject
import si.goat.mobile.core.ffi.DirectInboxUniFfi
import si.goat.mobile.core.ffi.InboxAction
import si.goat.mobile.core.ffi.InboxFacts
import si.goat.mobile.core.ffi.InboxKind
import si.goat.mobile.core.ffi.InboxOpenRequest
import si.goat.mobile.core.ffi.InboxPhase
import si.goat.mobile.features.inbox.InboxApprovalOption
import si.goat.mobile.features.inbox.InboxApprovalRequestKind
import si.goat.mobile.features.inbox.InboxDecisionOption
import si.goat.mobile.features.inbox.InboxHandoffKind
import si.goat.mobile.features.inbox.InboxQuestion
import si.goat.mobile.features.inbox.InboxQuestionOption
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxSecretKind
import si.goat.mobile.features.settings.agentapprovals.AgentApprovalsCore

/** The answer that an approval's `decision` stands for, or null for one this version does not know. */
internal fun inboxActionOf(decision: String): InboxAction? = when (decision) {
    "accept" -> InboxAction.ACCEPT
    "acceptForSession" -> InboxAction.ACCEPT_FOR_SESSION
    "acceptAlways" -> InboxAction.ACCEPT_ALWAYS
    "decline" -> InboxAction.DECLINE
    "cancel" -> InboxAction.CANCEL
    else -> null
}

/** Without the choices the computer refuses, such as "acceptAlways" for an approval. */
internal fun List<InboxApprovalOption>.answerable(facts: InboxFacts): List<InboxApprovalOption> {
    val actions = DirectInboxUniFfi.availableActions(facts, InboxPhase.READY, canOperate = true)
    return filter { inboxActionOf(it.decision) in actions }
}

/** What is left to answer when the text may be cut: nobody may allow what is not on screen. */
internal fun List<InboxApprovalOption>.withoutAllowing(): List<InboxApprovalOption> =
    filter { it.decision == "decline" || it.decision == "cancel" }.ifEmpty { listOf(InboxApprovalOption("decline", "Decline")) }

/** A question of the list as the cards of a thread know it. */
internal fun InboxQuestion.asAsked() = UserInputQuestion(id, "", text, options.map { UserInputOption(it.label, it.value) }, multiSelect)

/** The process that asked has ended, so no answer reaches it any more. */
internal val InboxOpenRequest.hasEnded: Boolean
    get() = listOfNotNull(JSONObject(openedJson), itemJson?.let(::JSONObject)).any { it.responseCapability() != RequestResponseCapability.LIVE }

/** The card with this request in place of its summary. The summary can already be about a newer one, so its title goes too. */
internal fun InboxOpenRequest.fill(card: InboxQueueItem, heldTexts: List<String>): InboxQueueItem {
    val line = JSONObject(openedJson)
    val item = itemJson?.let(::JSONObject)
    val summary = line.text("summary")
    val context = line.text("context")
    val prompt = item?.text("prompt").orEmpty()
    val shown = card.copy(
        title = texts.firstOrNull()?.trim()?.replace(WHITESPACE, " ") ?: card.title, requestId = requestId, detail = context.ifEmpty { summary }.ifEmpty { null },
    )
    return when (facts.kind) {
        InboxKind.APPROVAL -> {
            val body = (item ?: line).approvalDetails(requestId, context.ifEmpty { prompt.ifEmpty { summary } })
            // As on a card of the phone's own computer, what is asked for shows beside the explanation.
            val asked = if (item == null && context.isNotEmpty()) askedBeside(line.raw("summary"), line.raw("context")) else null
            val reason = listOf(body.reason.orEmpty(), asked.orEmpty(), prompt).filter { it.isNotBlank() && it != body.detail }.distinct().joinToString("\n\n").ifEmpty { null }
            shown.copy(
                detail = body.detail, approvalReason = reason, approvalOptions = body.offered().answerable(facts),
                approvalAppName = body.computerUseApp?.let { "Computer use: ${it}" } ?: body.appName?.ifBlank { null } ?: card.approvalAppName,
                approvalRequestKind = InboxApprovalRequestKind.valueOf(body.kind.name),
                codeCell = line.codeCellApproval(),
                humanApproval = body.humanApproval ?: AgentApprovalsCore.projectHumanApprovalCard(openedJson),
                isTextCut = isApprovalTextCut(
                    line.raw("summary"), line.raw("context"), item?.raw("prompt").orEmpty(), item?.raw("reason").orEmpty(),
                    isItemMissing = item == null && line.text("itemId").isNotEmpty(),
                ),
            )
        }
        InboxKind.QUESTION -> shown.copy(questions = questions(line))
        InboxKind.DECISION -> shown.copy(
            decisionOptions = line.decisionOptions().ifEmpty { card.decisionOptions }, decisionRecommended = line.text("recommended").ifEmpty { card.decisionRecommended },
        )
        InboxKind.RESEND -> shown.copy(
            detail = (listOf(summary) + heldTexts.filter { it.isNotBlank() }.map { "> " + it.trim().replace("\n", "\n> ") }).filter { it.isNotBlank() }.joinToString("\n\n").ifEmpty { null },
        )
        InboxKind.HANDOFF, InboxKind.SIGNIN -> {
            val handoff = line.optJSONObject("handoff") ?: item?.optJSONObject("handoff")
            shown.copy(
                detail = context.ifEmpty { prompt.ifEmpty { summary } },
                handoffKind = when {
                    facts.kind == InboxKind.SIGNIN -> InboxHandoffKind.PROVIDER
                    handoff?.optJSONObject("target")?.text("kind").equals("browser", ignoreCase = true) -> InboxHandoffKind.BROWSER
                    else -> InboxHandoffKind.STEP
                },
                handoffLocation = handoff?.text("location")?.ifEmpty { null } ?: card.handoffLocation,
                handoffNeed = handoff?.text("need")?.ifEmpty { null } ?: card.handoffNeed,
                handoffTabId = handoff?.optJSONObject("target")?.text("tabId")?.ifEmpty { null } ?: card.handoffTabId,
            )
        }
        InboxKind.SECRET -> {
            val secret = line.optJSONObject("secret") ?: item?.optJSONObject("secret")
            shown.copy(
                detail = secret?.text("reason").orEmpty().ifEmpty { shown.detail },
                secretKind = when (facts.secretKind?.lowercase()) {
                    "login" -> InboxSecretKind.LOGIN
                    "card" -> InboxSecretKind.CARD
                    else -> InboxSecretKind.SECRET
                },
                secretPlaceholder = secret?.text("placeholder")?.ifEmpty { null } ?: card.secretPlaceholder,
            )
        }
        InboxKind.UNSUPPORTED -> shown
    }
}

/** The request's own answers. One that lists none may not allow a session grant, so that answer is left out. */
private fun PendingApproval.offered(): List<InboxApprovalOption> {
    val offered = options?.takeIf { it.isNotEmpty() }
        ?: resolveApprovalPresentation(this).options.filter { computerUseApp != null || it.decision != ProviderApprovalDecision.ACCEPT_FOR_SESSION }
    return offered.map { InboxApprovalOption(it.decision.wireName, it.label, it.warning) }
}

internal val ProviderApprovalDecision.wireName: String
    get() = when (this) {
        ProviderApprovalDecision.ACCEPT -> "accept"
        ProviderApprovalDecision.ACCEPT_FOR_SESSION -> "acceptForSession"
        ProviderApprovalDecision.ACCEPT_ALWAYS -> "acceptAlways"
        ProviderApprovalDecision.DECLINE -> "decline"
        ProviderApprovalDecision.CANCEL -> "cancel"
    }

/** The questions the computer sent. Empty when it sent only a summary. */
internal fun InboxOpenRequest.askedQuestions(): List<UserInputQuestion> =
    itemJson?.let(::JSONObject)?.questionDetails().orEmpty().ifEmpty { JSONObject(openedJson).questionDetails() }

/** A request that lists no questions asks one, in its own words. */
private fun InboxOpenRequest.questions(line: JSONObject): List<InboxQuestion> {
    val asked = askedQuestions()
    if (asked.isEmpty()) {
        val words = listOf(line.text("summary"), line.text("context")).filter { it.isNotEmpty() }.distinct().joinToString("\n\n")
        return listOf(InboxQuestion(requestId, words, line.decisionOptions().map { InboxQuestionOption(it.label, it.id, it.consequence) }))
    }
    return asked.map { question ->
        InboxQuestion(
            question.id, question.question.ifBlank { question.header }, question.options.map { InboxQuestionOption(it.label, it.value, it.description) },
            question.multiSelect, question.allowCustomAnswer, optional = !question.required, initialAnswer = question.initialAnswer,
        )
    }
}

private fun JSONObject.decisionOptions(): List<InboxDecisionOption> {
    val raw = optJSONArray("options") ?: return emptyList()
    return (0 until raw.length()).mapNotNull(raw::optJSONObject).mapNotNull { option ->
        val id = option.text("id").ifEmpty { option.text("value") }
        val label = option.text("label").ifEmpty { id }
        if (label.isEmpty()) null else InboxDecisionOption(id.ifEmpty { label }, label, option.text("consequence").ifEmpty { option.text("description") }.ifEmpty { null })
    }
}

private fun JSONObject.raw(key: String): String = if (isNull(key)) "" else optString(key, "")
private fun JSONObject.text(key: String): String = raw(key).trim()
private val WHITESPACE = Regex("\\s+")
