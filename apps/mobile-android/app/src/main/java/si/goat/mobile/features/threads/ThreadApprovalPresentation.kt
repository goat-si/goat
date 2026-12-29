package si.goat.mobile.features.threads

data class ApprovalPresentation(val title: String, val badge: String, val options: List<ProviderApprovalOption>)
private fun option(decision: ProviderApprovalDecision, label: String) = ProviderApprovalOption(decision, label)
private val once = option(ProviderApprovalDecision.ACCEPT, "Allow once")
private val alwaysThisSession = option(ProviderApprovalDecision.ACCEPT_FOR_SESSION, "Always allow this session")
private val decline = option(ProviderApprovalDecision.DECLINE, "Decline")
private val pausedPattern = Regex(
    "paused,\\s*you\\s+used\\s+the\\s+screen|" +
        "stopped\\s+sending\\s+input\\s+to\\s+apps\\s+when\\s+you\\s+used\\s+the\\s+mouse\\s+or\\s+keyboard",
    RegexOption.IGNORE_CASE,
)
private val permissionPattern = Regex(
    "accessibility|screen\\s*(?:&|and)?\\s*(?:system\\s+audio\\s+)?recording|" +
        "computer[\\s-]use\\s+permission|helper\\s+(?:did\\s+not|didn't)\\s+(?:answer|respond)|" +
        "wayland[_\\s-]*portal|desktop\\s+portal|at[\\s_-]*spi|toolkit-accessibility|" +
        "uac[_\\s-]*secure[_\\s-]*desktop|secure\\s+desktop|session[\\s_-]*0|uia[_\\s-]*helper|ui\\s+automation",
    RegexOption.IGNORE_CASE,
)
private val singleCallPattern = Regex(
    "this\\s+exact\\s+single\\s+call\\s+only|code[\\s_-]*cell", RegexOption.IGNORE_CASE,
)

/** RN `apps/mobile/src/features/threads/PendingApprovalCard.tsx:46-145`. */
fun resolveApprovalPresentation(approval: PendingApproval): ApprovalPresentation {
    val name = approval.appName?.trim().orEmpty()
    val text = "$name ${approval.detail.orEmpty()} ${approval.reason.orEmpty()}"
    val cua = approval.requestId.startsWith("cua_")
    val presentation = when {
        // First, as on Web: what this request says about the app can read like one of the notices below.
        approval.computerUseApp != null -> ApprovalPresentation(
            approval.computerUseApp, "Computer use approval",
            if (approval.isSingleCall) listOf(once, decline) else listOf(once, alwaysThisSession, decline),
        )
        name == SIGN_IN_NAME -> ApprovalPresentation(
            "Sign in", "Sign-in required",
            listOf(
                option(ProviderApprovalDecision.ACCEPT, "Continue"), option(ProviderApprovalDecision.CANCEL, "Cancel"),
            ),
        )
        name == "Computer use paused" || (cua && pausedPattern.containsMatchIn(text)) -> ApprovalPresentation(
            "Resume computer use", "Computer use paused",
            listOf(
                option(ProviderApprovalDecision.ACCEPT, "Resume"),
                option(ProviderApprovalDecision.DECLINE, "Keep paused"),
            ),
        )
        name == "Computer use permission" || (cua && permissionPattern.containsMatchIn(text)) -> ApprovalPresentation(
            "Permission required", "Computer use permission",
            listOf(
                option(ProviderApprovalDecision.ACCEPT, "Check again"),
                option(ProviderApprovalDecision.CANCEL, "Not now"),
            ),
        )
        name.startsWith("Computer use") || cua -> ApprovalPresentation(
            name.removePrefix("Computer use:").trim().ifEmpty { "Computer use" },
            "Computer use approval", listOf(once, decline),
        )
        else -> {
            val title = name.ifEmpty {
                when (approval.kind) {
                    ProviderRequestKind.COMMAND -> "Run a command"
                    ProviderRequestKind.FILE_READ -> "Read a file"
                    ProviderRequestKind.FILE_CHANGE -> "Change files"
                    ProviderRequestKind.MCP_ELICITATION -> "App access"
                    ProviderRequestKind.PERMISSION -> "App permission"
                }
            }
            val options = if (approval.isSingleCall || singleCallPattern.containsMatchIn(text)) {
                listOf(once, decline)
            } else {
                listOf(once, option(ProviderApprovalDecision.ACCEPT_FOR_SESSION, "Allow session"), decline)
            }
            ApprovalPresentation(title, "Approval needed", options)
        }
    }
    val rawOffered = approval.options?.takeIf { it.isNotEmpty() } ?: presentation.options
    val capabilityFiltered = if (approval.isSingleCall && !approval.options.isNullOrEmpty()) {
        val allowed = rawOffered.filter {
            it.decision == ProviderApprovalDecision.ACCEPT ||
                it.decision == ProviderApprovalDecision.DECLINE ||
                it.decision == ProviderApprovalDecision.CANCEL
        }
        allowed.ifEmpty { listOf(option(ProviderApprovalDecision.CANCEL, "Dismiss")) }
    } else {
        rawOffered
    }
    return presentation.copy(
        options = if (approval.isTextCut) capabilityFiltered.filterNot { it.decision.approves }.ifEmpty { listOf(decline) } else capabilityFiltered,
    )
}
