package si.goat.mobile.features.threads

import org.json.JSONObject
import si.goat.mobile.core.rpc.InboxResolutionMeta
import si.goat.mobile.core.rpc.LoggedRequest
import si.goat.mobile.core.rpc.ThreadLogNotes
import si.goat.mobile.features.inbox.InboxApprovalOption
import si.goat.mobile.features.inbox.InboxApprovalRequestKind
import si.goat.mobile.features.inbox.InboxDecisionOption
import si.goat.mobile.features.inbox.InboxHandoffKind
import si.goat.mobile.features.inbox.InboxQuestion
import si.goat.mobile.features.inbox.InboxQuestionOption
import si.goat.mobile.features.inbox.InboxQueueItem
import si.goat.mobile.features.inbox.InboxResponseCapability
import si.goat.mobile.features.inbox.InboxSecretKind

/** A request as its own thread has it, with everything the person needs to answer it. */
internal data class InboxThreadRequest(
    val requestId: String,
    /** The kinds it can be. A question and a decision look the same in the messages of a thread. */
    val kinds: Set<String>,
    /** The texts a summary of it can carry, with its own title first. */
    val texts: List<String>,
    /** False while its content is not known. Then it is never offered for an answer. */
    val isComplete: Boolean,
    val isResumable: Boolean = true,
    val detail: String? = null,
    val approval: PendingApproval? = null,
    val questions: List<InboxQuestion> = emptyList(),
    val options: List<InboxDecisionOption> = emptyList(),
    val recommended: String? = null,
    val handoffKind: InboxHandoffKind? = null,
    val handoffLocation: String? = null,
    val secretKind: InboxSecretKind? = null,
    val secretPlaceholder: String? = null,
) {
    /** The card with this request in place of its summary. The summary can already be about a newer one, so its title goes too. */
    fun fill(item: InboxQueueItem): InboxQueueItem = item.copy(
        title = texts.firstOrNull { it.isNotBlank() }?.let(LiveInboxThreadRequests::plain) ?: item.title,
        requestId = requestId,
        responseCapability = if (isResumable) InboxResponseCapability.LIVE else InboxResponseCapability.NOT_RESUMABLE,
        detail = detail ?: approval?.detail,
        approvalOptions = approval?.offered() ?: item.approvalOptions,
        approvalReason = if (approval != null) approval.reason else item.approvalReason,
        approvalAppName = approval?.let { it.computerUseApp?.let { app -> "Computer use: ${app}" } ?: it.appName?.ifBlank { null } } ?: item.approvalAppName,
        approvalRequestKind = approval?.kind?.inbox() ?: item.approvalRequestKind,
        questions = questions,
        decisionOptions = options.ifEmpty { item.decisionOptions },
        decisionRecommended = recommended ?: item.decisionRecommended,
        handoffKind = handoffKind ?: item.handoffKind,
        handoffLocation = item.handoffHuman?.location ?: handoffLocation ?: item.handoffLocation,
        secretKind = secretKind ?: item.secretKind,
        secretPlaceholder = secretPlaceholder ?: item.secretPlaceholder,
    )
}

/** The request's own answers. One that lists none may not allow a session grant, so that answer is left out. */
private fun PendingApproval.offered(): List<InboxApprovalOption> {
    val offered = options?.takeIf { it.isNotEmpty() }
        ?: resolveApprovalPresentation(this).options.filter { computerUseApp != null || it.decision != ProviderApprovalDecision.ACCEPT_FOR_SESSION }
    return offered.map { InboxApprovalOption(it.decision.wire(), it.label, it.warning) }
}

private fun ProviderApprovalDecision.wire(): String = when (this) {
    ProviderApprovalDecision.ACCEPT -> "accept"
    ProviderApprovalDecision.ACCEPT_FOR_SESSION -> "acceptForSession"
    ProviderApprovalDecision.ACCEPT_ALWAYS -> "acceptAlways"
    ProviderApprovalDecision.DECLINE -> "decline"
    ProviderApprovalDecision.CANCEL -> "cancel"
}

private fun ProviderRequestKind.inbox(): InboxApprovalRequestKind = when (this) {
    ProviderRequestKind.COMMAND -> InboxApprovalRequestKind.COMMAND
    ProviderRequestKind.FILE_READ -> InboxApprovalRequestKind.FILE_READ
    ProviderRequestKind.FILE_CHANGE -> InboxApprovalRequestKind.FILE_CHANGE
    ProviderRequestKind.MCP_ELICITATION -> InboxApprovalRequestKind.MCP_ELICITATION
    ProviderRequestKind.PERMISSION -> InboxApprovalRequestKind.PERMISSION
}

/** Finds the request behind an Inbox summary in what the phone knows about its thread. */
internal object LiveInboxThreadRequests {
    private const val ESCALATION = "escalation_"

    /** Full access is allowed only in GOAT on the computer that asks (crates/goat2-host-core `execute_4_5.rs`). */
    fun isOwnerOnly(requestId: String?): Boolean = requestId?.startsWith(ESCALATION) == true

    /** The open requests of a thread, oldest first: what the log lists, then what only its messages or its state show. */
    fun of(rawThreadId: String, snapshot: ThreadDetailSnapshot?): List<InboxThreadRequest> {
        val logged = ThreadLogNotes.openRequests(rawThreadId)
        val approvals = snapshot?.openApprovals().orEmpty()
        val questions = snapshot?.openQuestions().orEmpty()
        val resends = snapshot?.pendingResends.orEmpty()
        val known = HashSet<String>()
        val fromLog = logged.mapNotNull { request ->
            known += request.requestId
            // A live question can show under its item's id before its request arrives.
            val itemId = request.line.text("itemId").also { if (it.isNotEmpty()) known += it }
            fun isIt(id: String) = id == request.requestId || (itemId.isNotEmpty() && id == itemId)
            when (request.kind) {
                "resend" -> resend(request.requestId, request.line.text("summary"), resends.firstOrNull { it.requestId == request.requestId }?.heldInputs.orEmpty().map { it.text })
                "question" -> question(request, questions.firstOrNull { isIt(it.requestId) })
                "decision" -> decision(request)
                "handoff", "signin" -> handoff(request)
                "secret" -> secret(request)
                "approval", "permission" -> approval(request, approvals.firstOrNull { isIt(it.requestId) })
                else -> null
            }
        }
        fun isOpen(id: String) = id !in known && !ThreadLogNotes.isResolved(rawThreadId, id)
        val fromThread = resends.filter { isOpen(it.requestId) }.map { resend(it.requestId, it.summary, it.heldInputs.map { input -> input.text }) } +
            approvals.filter { isOpen(it.requestId) }.map { it.asRequest() } +
            questions.filter { isOpen(it.requestId) }.map { it.asRequest() }
        return fromThread + fromLog
    }

    /** The request [meta] summarizes: the one with the same words, or else the newest of its kind, as the computer lists that one. */
    fun match(meta: InboxResolutionMeta, title: String, summary: String, requests: List<InboxThreadRequest>): InboxThreadRequest? {
        if (meta.requestId.isNotBlank()) return requests.firstOrNull { it.requestId == meta.requestId }
        val kind = meta.rawKind.ifBlank { "approval" }
        val sameKind = requests.filter { kind in it.kinds }
        val words = listOf(title, summary).map(::plain).filter(String::isNotEmpty)
        return sameKind.lastOrNull { request -> request.texts.map(::plain).any { text -> words.any { isSame(it, text) } } } ?: sameKind.lastOrNull()
    }

    /** [summary] can be cut at its end. */
    private fun isSame(summary: String, text: String): Boolean =
        summary == text || (summary.endsWith('…') && summary.length > 8 && text.startsWith(summary.dropLast(1).trimEnd()))

    fun plain(text: String): String = text.trim().replace(WHITESPACE, " ")

    private fun resend(id: String, reason: String, held: List<String>) = InboxThreadRequest(
        id, setOf("resend"), listOf(reason), isComplete = true,
        detail = (listOf(reason) + held.filter { it.isNotBlank() }.map { "> " + it.trim().replace("\n", "\n> ") }).filter { it.isNotBlank() }.joinToString("\n\n").ifEmpty { null },
    )

    private fun approval(request: LoggedRequest, shown: PendingApproval?): InboxThreadRequest {
        val line = request.line
        val summary = line.text("summary")
        val context = line.text("context")
        val prompt = request.item?.text("prompt").orEmpty()
        val body = when {
            request.item != null -> request.item.approvalDetails(request.requestId, context.ifEmpty { prompt.ifEmpty { summary } })
            shown != null && !shown.detail.isNullOrBlank() && shown.detail != summary -> shown.copy(requestId = request.requestId)
            else -> line.approvalDetails(request.requestId, context.ifEmpty { summary })
        }
        // As on a card of the phone's own computer, what is asked for shows beside the explanation.
        val reason = listOf(body.reason.orEmpty(), prompt).filter { it.isNotBlank() && it != body.detail }.distinct().joinToString("\n\n").ifEmpty { null }
        val hasBody = request.item != null || body.detail.orEmpty().trim().let { it.isNotEmpty() && it != summary } || line.saysAll()
        return InboxThreadRequest(
            request.requestId, setOf("approval"), listOf(summary, context, prompt), isComplete = hasBody && body.detail.orEmpty().isNotBlank(),
            isResumable = body.responseCapability == RequestResponseCapability.LIVE && line.isResumable(), approval = body.copy(reason = reason),
        )
    }

    private fun question(request: LoggedRequest, shown: PendingUserInput?): InboxThreadRequest {
        val line = request.line
        val summary = line.text("summary")
        val context = line.text("context")
        val asked = (request.item?.questionDetails().orEmpty().ifEmpty { line.questionDetails() }.ifEmpty { shown?.questions.orEmpty() }).map { it.inbox() }
        val hasOptions = (line.optJSONArray("options")?.length() ?: 0) > 0
        val questions = asked.ifEmpty {
            listOf(
                InboxQuestion(
                    request.requestId, listOf(summary, context.takeIf { it != summary }.orEmpty()).filter { it.isNotEmpty() }.joinToString("\n\n"),
                    line.decisionOptions().map { InboxQuestionOption(it.label, it.id, it.consequence) },
                ),
            )
        }
        return InboxThreadRequest(
            request.requestId, setOf("question"), listOf(summary, context, asked.joinToString("\n") { it.text }) + asked.map { it.text },
            isComplete = asked.isNotEmpty() || ((hasOptions || line.saysAll()) && questions.single().text.isNotBlank()),
            isResumable = line.isResumable() && request.item?.isResumable() != false && shown?.responseCapability != RequestResponseCapability.NOT_RESUMABLE,
            detail = context.ifEmpty { summary }, questions = questions,
        )
    }

    private fun decision(request: LoggedRequest): InboxThreadRequest {
        val line = request.line
        val options = line.decisionOptions()
        return InboxThreadRequest(
            request.requestId, setOf("decision"), listOf(line.text("summary"), line.text("context")), isComplete = options.isNotEmpty(), isResumable = line.isResumable(),
            detail = line.text("context").ifEmpty { line.text("summary") }, options = options, recommended = line.text("recommended").ifEmpty { null },
        )
    }

    private fun handoff(request: LoggedRequest): InboxThreadRequest {
        val handoff = request.line.optJSONObject("handoff") ?: request.item?.optJSONObject("handoff")
        return InboxThreadRequest(
            request.requestId, setOf(request.kind), listOf(request.line.text("summary"), request.line.text("context"), handoff?.text("title").orEmpty()),
            isComplete = handoff != null || request.kind == "signin", isResumable = request.line.isResumable(),
            detail = request.line.text("context").ifEmpty { request.item?.text("prompt").orEmpty().ifEmpty { request.line.text("summary") } },
            handoffKind = when {
                request.kind == "signin" -> InboxHandoffKind.PROVIDER
                handoff?.optJSONObject("target")?.text("kind").equals("browser", ignoreCase = true) -> InboxHandoffKind.BROWSER
                else -> InboxHandoffKind.STEP
            },
            handoffLocation = handoff?.text("location")?.ifEmpty { null },
        )
    }

    private fun secret(request: LoggedRequest): InboxThreadRequest {
        val secret = request.line.optJSONObject("secret") ?: request.item?.optJSONObject("secret")
        return InboxThreadRequest(
            request.requestId, setOf("secret"), listOf(request.line.text("summary"), secret?.text("label").orEmpty(), request.line.text("context")),
            isComplete = secret != null, isResumable = request.line.isResumable(),
            detail = secret?.text("reason").orEmpty().ifEmpty { request.line.text("context").ifEmpty { request.line.text("summary") } },
            secretKind = when (secret?.text("kind")?.lowercase()) {
                "login" -> InboxSecretKind.LOGIN
                "card" -> InboxSecretKind.CARD
                else -> InboxSecretKind.SECRET
            },
            secretPlaceholder = secret?.text("placeholder")?.ifEmpty { null },
        )
    }

    private fun PendingApproval.asRequest() = InboxThreadRequest(
        requestId, setOf("approval"), listOfNotNull(detail, reason, appName), isComplete = !detail.isNullOrBlank(),
        isResumable = responseCapability == RequestResponseCapability.LIVE, approval = this,
    )

    /** Without its request line nothing says whether this is a question or a decision, so its words have to. */
    private fun PendingUserInput.asRequest(): InboxThreadRequest {
        val asked = questions.map { it.inbox() }
        val single = questions.singleOrNull()?.takeIf { it.id == requestId && it.options.any { option -> option.value != null } }
        return InboxThreadRequest(
            requestId, if (single != null) setOf("decision") else setOf("question"), asked.map { it.text } + asked.joinToString("\n") { it.text },
            isComplete = asked.isNotEmpty() && asked.all { it.text.isNotBlank() }, isResumable = responseCapability == RequestResponseCapability.LIVE,
            detail = asked.joinToString("\n") { it.text }, questions = asked,
            options = single?.options.orEmpty().map { InboxDecisionOption(it.value ?: it.label, it.label, it.description) },
        )
    }

    private fun UserInputQuestion.inbox() = InboxQuestion(
        id, question.ifBlank { header }, options.map { InboxQuestionOption(it.label, it.value, it.description) }, multiSelect, allowCustomAnswer,
        optional = !required, initialAnswer = initialAnswer,
    )

    private fun JSONObject.decisionOptions(): List<InboxDecisionOption> {
        val raw = optJSONArray("options") ?: return emptyList()
        return (0 until raw.length()).mapNotNull { index ->
            val option = raw.optJSONObject(index) ?: return@mapNotNull null
            val id = option.text("id").ifEmpty { option.text("value") }
            val label = option.text("label").ifEmpty { id }
            if (label.isEmpty()) null else InboxDecisionOption(id.ifEmpty { label }, label, option.text("consequence").ifEmpty { option.text("description") }.ifEmpty { null })
        }
    }

    /** An agent's own request and one outside a run have no item of their own, so their line is all there is. */
    private fun JSONObject.saysAll(): Boolean = text("runId").isEmpty() || text("origin").equals("agent", ignoreCase = true)

    private fun JSONObject.isResumable(): Boolean = responseCapability() == RequestResponseCapability.LIVE
    private fun JSONObject.text(key: String): String = if (isNull(key)) "" else optString(key, "").trim()
    private val WHITESPACE = Regex("\\s+")
}
