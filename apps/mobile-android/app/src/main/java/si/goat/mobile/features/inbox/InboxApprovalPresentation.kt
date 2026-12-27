package si.goat.mobile.features.inbox

import si.goat.mobile.features.threads.mayBeCutSummary

/** Focus defaults from RN features/threads/PendingApprovalCard.tsx:49-145, 150-156. */
fun inboxFocusApprovalOptions(item: InboxQueueItem): List<InboxApprovalOption> {
    item.approvalOptions?.takeIf { it.isNotEmpty() }?.let { return it }
    val app = item.approvalAppName.orEmpty().trim()
    val text = "$app ${item.detail.orEmpty()} ${item.approvalReason.orEmpty()}"
    val computer = item.requestId?.startsWith("cua_") == true
    val pause = Regex("paused,\\s*you\\s+used\\s+the\\s+screen|stopped\\s+sending\\s+input\\s+to\\s+apps\\s+when\\s+you\\s+used\\s+the\\s+mouse\\s+or\\s+keyboard", RegexOption.IGNORE_CASE)
    val permission = Regex("accessibility|screen\\s*(?:&|and)?\\s*(?:system\\s+audio\\s+)?recording|computer[\\s-]use\\s+permission|helper\\s+(?:did\\s+not|didn't)\\s+(?:answer|respond)|wayland[_\\s-]*portal|desktop\\s+portal|at[\\s_-]*spi|toolkit-accessibility|uac[_\\s-]*secure[_\\s-]*desktop|secure\\s+desktop|session[\\s_-]*0|uia[_\\s-]*helper|ui\\s+automation", RegexOption.IGNORE_CASE)
    val single = Regex("this\\s+exact\\s+single\\s+call\\s+only|code[\\s_-]*cell", RegexOption.IGNORE_CASE)
    return when {
        app == "Sign in" -> listOf(InboxApprovalOption("accept", "Continue"), InboxApprovalOption("cancel", "Cancel"))
        app == "Computer use paused" || computer && pause.containsMatchIn(text) ->
            listOf(InboxApprovalOption("accept", "Resume"), InboxApprovalOption("decline", "Keep paused"))
        app == "Computer use permission" || computer && permission.containsMatchIn(text) ->
            listOf(InboxApprovalOption("accept", "Check again"), InboxApprovalOption("cancel", "Not now"))
        single.containsMatchIn(text) -> listOf(InboxApprovalOption("accept", "Allow once"), InboxApprovalOption("decline", "Decline"))
        app.startsWith("Computer use") || computer -> listOf(
            InboxApprovalOption("accept", "Allow once"), InboxApprovalOption("acceptForSession", "Always allow this session"),
            InboxApprovalOption("decline", "Decline"),
        )
        else -> item.groupedApprovalOptions.ifEmpty {
            listOf(InboxApprovalOption("accept", "Allow once"), InboxApprovalOption("acceptForSession", "Allow session"), InboxApprovalOption("decline", "Decline"))
        }
    }
}

/** RN features/threads/PendingApprovalCard.tsx:95-145, 182-198. */
fun inboxFocusApprovalHeading(item: InboxQueueItem): Pair<String, String> {
    val app = item.approvalAppName.orEmpty().trim()
    val fallback = inboxFocusApprovalOptions(item.copy(approvalOptions = null))
    return when (fallback.firstOrNull()?.label) {
        "Continue" -> "Sign-in required" to "Sign in"
        "Resume" -> "Computer use paused" to "Resume computer use"
        "Check again" -> "Computer use permission" to "Permission required"
        else -> if (app.startsWith("Computer use") || item.requestId?.startsWith("cua_") == true) {
            val target = if (app.startsWith("Computer use:")) app.removePrefix("Computer use:").trim() else app
            "Computer use approval" to target.ifEmpty { "Computer use" }
        } else "Approval needed" to app.ifEmpty {
            when (item.approvalRequestKind) {
                InboxApprovalRequestKind.COMMAND -> "Run a command"
                InboxApprovalRequestKind.FILE_READ -> "Read a file"
                InboxApprovalRequestKind.FILE_CHANGE -> "Change files"
                InboxApprovalRequestKind.MCP_ELICITATION -> "App access"
                InboxApprovalRequestKind.PERMISSION -> "App permission"
                // The start of a longer text is no name for it, and the card has the text below.
                null -> if (mayBeCutSummary(item.title)) "Permission required" else item.title
            }
        }
    }
}

/** RN packages/client-runtime/src/state/threadRequests.ts:321-330. */
fun inboxFullAccessExplanation(reason: InboxApprovalFullAccessOverride): String = when (reason) {
    InboxApprovalFullAccessOverride.ASK_RULE -> "Full access skips approvals, but an ask rule in the agent's own settings matches this action, so it still asks. Remove or narrow that rule to stop these prompts."
    InboxApprovalFullAccessOverride.PROVIDER_CHECK -> "Full access skips approvals, but the agent still stops for a few safety checks of its own that no setting can skip, such as a delete whose path it can't verify. GOAT can't turn these off, so check the request and approve it if it's what you expect."
}
