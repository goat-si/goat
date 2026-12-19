package si.goat.mobile.ui.features.thread

import si.goat.mobile.core.*

data class ApprovalPresentation(val title: String, val badge: String, val options: List<ProviderApprovalOption>)
private fun option(decision: ProviderApprovalDecision, label: String) = ProviderApprovalOption(decision, label)
private val once = option(ProviderApprovalDecision.ACCEPT, "Allow once")
private val decline = option(ProviderApprovalDecision.DECLINE, "Decline")

/** RN `apps/mobile/src/features/threads/PendingApprovalCard.tsx:46-145`. */
fun resolveApprovalPresentation(approval: PendingApproval): ApprovalPresentation {
    val name = approval.appName?.trim().orEmpty()
    val text = "$name ${approval.detail.orEmpty()} ${approval.reason.orEmpty()}"
    val cua = approval.requestId.startsWith("cua_")
    val presentation = when {
        name == "Sign in" -> ApprovalPresentation("Sign in", "Sign-in required", listOf(option(ProviderApprovalDecision.ACCEPT, "Continue"), option(ProviderApprovalDecision.CANCEL, "Cancel")))
        name == "Computer use paused" || (cua && Regex("paused,\\s*you\\s+used\\s+the\\s+screen|stopped\\s+sending\\s+input\\s+to\\s+apps\\s+when\\s+you\\s+used\\s+the\\s+mouse\\s+or\\s+keyboard", RegexOption.IGNORE_CASE).containsMatchIn(text)) -> ApprovalPresentation("Resume computer use", "Computer use paused", listOf(option(ProviderApprovalDecision.ACCEPT, "Resume"), option(ProviderApprovalDecision.DECLINE, "Keep paused")))
        name == "Computer use permission" || (cua && Regex("accessibility|screen\\s*(?:&|and)?\\s*(?:system\\s+audio\\s+)?recording|computer[\\s-]use\\s+permission|helper\\s+(?:did\\s+not|didn't)\\s+(?:answer|respond)|wayland[_\\s-]*portal|desktop\\s+portal|at[\\s_-]*spi|toolkit-accessibility|uac[_\\s-]*secure[_\\s-]*desktop|secure\\s+desktop|session[\\s_-]*0|uia[_\\s-]*helper|ui\\s+automation", RegexOption.IGNORE_CASE).containsMatchIn(text)) -> ApprovalPresentation("Permission required", "Computer use permission", listOf(option(ProviderApprovalDecision.ACCEPT, "Check again"), option(ProviderApprovalDecision.CANCEL, "Not now")))
        name.startsWith("Computer use") || cua -> ApprovalPresentation(name.removePrefix("Computer use:").trim().ifEmpty { "Computer use" }, "Computer use approval", listOf(once, decline))
        else -> {
            val title = name.ifEmpty { when (approval.kind) {
                ProviderRequestKind.COMMAND -> "Run a command"
                ProviderRequestKind.FILE_READ -> "Read a file"
                ProviderRequestKind.FILE_CHANGE -> "Change files"
                ProviderRequestKind.MCP_ELICITATION -> "App access"
                ProviderRequestKind.PERMISSION -> "App permission"
            } }
            val single = Regex("this\\s+exact\\s+single\\s+call\\s+only|code[\\s_-]*cell", RegexOption.IGNORE_CASE).containsMatchIn(text)
            ApprovalPresentation(title, "Approval needed", if (single) listOf(once, decline) else listOf(once, option(ProviderApprovalDecision.ACCEPT_FOR_SESSION, "Allow session"), decline))
        }
    }
    return if (approval.options.isNullOrEmpty()) presentation else presentation.copy(options = approval.options)
}

/** RN `PendingApprovalCard.tsx:153-170,253-285`; pending membership protects stale requests. */
fun canRespondToApproval(request: PendingApproval, canOperate: Boolean, responding: Boolean, closed: Boolean, pendingIds: Set<String>) =
    request.requestId in pendingIds && request.responseCapability == RequestResponseCapability.LIVE && canOperate && !responding && !closed

/** RN `packages/goat2-client/src/shared/userInputDraft.ts:34-206`. */
class ThreadPendingRequestsState {
    private data class Draft(val selected: List<String> = emptyList(), val custom: String? = null)
    private val drafts = mutableMapOf<Pair<String, String>, Draft>()
    fun selectUserInputOption(requestId: String, question: UserInputQuestion, value: String) {
        val resolved = question.options.firstOrNull { it.value == value }?.value
            ?: question.options.firstOrNull { it.value == null && it.label.trim() == value.trim() && value.isNotBlank() }?.label?.trim()
            ?: return
        val key = requestId to question.id
        val selected = drafts[key]?.selected.orEmpty()
        val next = if (!question.multiSelect) listOf(resolved) else if (resolved in selected) selected - resolved else selected + resolved
        drafts[key] = Draft(next, "")
    }
    fun changeUserInputCustomAnswer(requestId: String, questionId: String, answer: String) {
        val key = requestId to questionId
        drafts[key] = Draft(if (answer.isBlank()) drafts[key]?.selected.orEmpty() else emptyList(), answer)
    }
    fun answersOrNull(request: PendingUserInput): Map<String, List<String>>? {
        val result = linkedMapOf<String, List<String>>()
        for (question in request.questions) {
            val draft = drafts[request.requestId to question.id]
            val custom = if (!question.allowCustomAnswer) null else if (question.initialAnswer != null) draft?.custom ?: question.initialAnswer else draft?.custom?.trim()
            val answer = if (!custom.isNullOrEmpty()) listOf(custom) else draft?.selected.orEmpty()
            if (answer.isEmpty()) { if (question.required) return null else continue }
            result[question.id] = answer
        }
        return result
    }
}
