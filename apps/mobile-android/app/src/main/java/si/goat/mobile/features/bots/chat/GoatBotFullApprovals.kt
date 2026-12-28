package si.goat.mobile.features.bots.chat

import si.goat.mobile.features.settings.agentapprovals.HumanApprovalCardView
import si.goat.mobile.features.threads.CodeCellApproval

enum class GoatBotApprovalKind(val title: String) {
    COMMAND("Run a command"),
    FILE_READ("Read a file"),
    FILE_CHANGE("Change files"),
    APP_ACCESS("App access"),
    APP_PERMISSION("App permission"),
    SIGN_IN("Sign in"),
    COMPUTER_USE_PAUSED("Resume computer use"),
    COMPUTER_USE_PERMISSION("Permission required"),
    COMPUTER_USE("Computer use"),
}

data class GoatBotApprovalOption(
    val id: String,
    val label: String,
    val approves: Boolean,
)

data class GoatBotApprovalPresentation(
    val badge: String,
    val title: String,
    val fallbackOptions: List<GoatBotApprovalOption>,
)

data class GoatBotApprovalRequest(
    val requestId: String,
    val kind: GoatBotApprovalKind,
    val appName: String = "",
    val detail: String = "",
    val reason: String = "",
    val options: List<GoatBotApprovalOption> = emptyList(),
    val requiresBiometric: Boolean = true,
    /** The end of [detail] may be missing, so [options] has nothing that allows it. */
    val isTextCut: Boolean = false,
    /** The rest can be read from the computer. */
    val canLoadWhole: Boolean = false,
    /** The call of a script that waits, when it is one. */
    val codeCell: CodeCellApproval? = null,
    /** Structured `human_approval/1` signed display fields when present on the request. */
    val humanApproval: HumanApprovalCardView? = null,
) {
    val presentation: GoatBotApprovalPresentation
        get() = GoatBotApprovalOptions.presentation(this)

    val effectiveOptions: List<GoatBotApprovalOption>
        get() = options.ifEmpty { presentation.fallbackOptions }
}

object GoatBotApprovalOptions {
    private val allowOnce = GoatBotApprovalOption("accept", "Allow once", true)
    private val allowSession = GoatBotApprovalOption("acceptForSession", "Allow session", true)
    private val alwaysThisSession = GoatBotApprovalOption("acceptForSession", "Always allow this session", true)
    private val decline = GoatBotApprovalOption("decline", "Decline", false)
    private val defaultOptions = listOf(allowOnce, allowSession, decline)
    private val singleOptions = listOf(allowOnce, decline)

    private val humanPause = Regex(
        "paused,\\s*you\\s+used\\s+the\\s+screen|" +
            "stopped\\s+sending\\s+input\\s+to\\s+apps\\s+when\\s+you\\s+used\\s+the\\s+mouse\\s+or\\s+keyboard",
        RegexOption.IGNORE_CASE,
    )
    private val permissionText = Regex(
        "accessibility|screen\\s*(?:&|and)?\\s*(?:system\\s+audio\\s+)?recording|" +
            "computer[\\s-]use\\s+permission|helper\\s+(?:did\\s+not|didn't)\\s+(?:answer|respond)|" +
            "wayland[_\\s-]*portal|desktop\\s+portal|at[\\s_-]*spi|toolkit-accessibility|" +
            "uac[_\\s-]*secure[_\\s-]*desktop|secure\\s+desktop|session[\\s_-]*0|uia[_\\s-]*helper|ui\\s+automation",
        RegexOption.IGNORE_CASE,
    )
    private val singleCall = Regex(
        "this\\s+exact\\s+single\\s+call\\s+only|code[\\s_-]*cell",
        RegexOption.IGNORE_CASE,
    )

    fun fallback(request: GoatBotApprovalRequest): List<GoatBotApprovalOption> =
        presentation(request).fallbackOptions

    fun presentation(request: GoatBotApprovalRequest): GoatBotApprovalPresentation {
        if (request.humanApproval != null) {
            // Never place untrusted root appName/detail/reason into the bold title of a structured human_approval/1 card.
            val options = if (singleCall.containsMatchIn("${request.detail} ${request.reason}")) singleOptions else defaultOptions
            return GoatBotApprovalPresentation(
                badge = "Approval needed",
                title = request.kind.title,
                fallbackOptions = options,
            )
        }
        val named = request.appName.trim().ifEmpty { synthesizedName(request.kind) }
        val combined = "$named ${request.detail} ${request.reason}"
        val cua = request.requestId.startsWith("cua_")
        if (named == "Sign in" || request.kind == GoatBotApprovalKind.SIGN_IN) {
            return presented(
                "Sign-in required",
                "Sign in",
                GoatBotApprovalOption("accept", "Continue", true),
                GoatBotApprovalOption("cancel", "Cancel", false),
            )
        }
        if (
            named == "Computer use paused" ||
            request.kind == GoatBotApprovalKind.COMPUTER_USE_PAUSED ||
            (cua && humanPause.containsMatchIn(combined))
        ) {
            return presented(
                "Computer use paused",
                "Resume computer use",
                GoatBotApprovalOption("accept", "Resume", true),
                GoatBotApprovalOption("decline", "Keep paused", false),
            )
        }
        if (
            named == "Computer use permission" ||
            request.kind == GoatBotApprovalKind.COMPUTER_USE_PERMISSION ||
            (cua && permissionText.containsMatchIn(combined))
        ) {
            return presented(
                "Computer use permission",
                "Permission required",
                GoatBotApprovalOption("accept", "Check again", true),
                GoatBotApprovalOption("cancel", "Not now", false),
            )
        }
        if (named.startsWith("Computer use") || request.kind == GoatBotApprovalKind.COMPUTER_USE || cua) {
            val target = if (named.startsWith("Computer use:")) named.removePrefix("Computer use:").trim() else named
            return GoatBotApprovalPresentation(
                badge = "Computer use approval",
                title = target.ifEmpty { "Computer use" },
                fallbackOptions = if (singleCall.containsMatchIn(combined)) singleOptions else listOf(allowOnce, alwaysThisSession, decline),
            )
        }
        val options = if (singleCall.containsMatchIn(combined)) singleOptions else defaultOptions
        return GoatBotApprovalPresentation(
            badge = "Approval needed",
            title = named.ifEmpty { request.kind.title },
            fallbackOptions = options,
        )
    }

    private fun synthesizedName(kind: GoatBotApprovalKind): String = when (kind) {
        GoatBotApprovalKind.SIGN_IN -> "Sign in"
        GoatBotApprovalKind.COMPUTER_USE_PAUSED -> "Computer use paused"
        GoatBotApprovalKind.COMPUTER_USE_PERMISSION -> "Computer use permission"
        GoatBotApprovalKind.COMPUTER_USE -> "Computer use"
        else -> ""
    }

    private fun presented(
        badge: String,
        title: String,
        first: GoatBotApprovalOption,
        second: GoatBotApprovalOption,
    ) = GoatBotApprovalPresentation(badge, title, listOf(first, second))
}

object GoatBotApprovalCopy {
    const val RESPONDING = "Waiting for thread update…"
    const val CLOSED_TITLE = "This request is no longer open"
    const val CLOSED_DETAIL =
        "Another device may have answered it, or the agent closed it. Nothing more to do here."
    const val BIOMETRIC_CANCELLED = "Biometric approval cancelled."

    fun unknown(id: String) = "Cannot resolve unknown or already-resolved approval $id."

    fun changed(id: String) = "Approval $id changed or was already resolved before authorization completed."

    fun reason(title: String) = "Authenticate to approve: $title"
}

enum class GoatBotProposalStatus { PENDING, ACCEPTED, DISMISSED }

data class GoatBotProposal(
    val proposalId: String,
    val name: String,
    val purpose: String?,
    val why: String,
    val instructions: String?,
    val status: GoatBotProposalStatus,
    val expiresAtMillis: Long,
) {
    fun isOpen(nowMillis: Long): Boolean = status == GoatBotProposalStatus.PENDING && expiresAtMillis > nowMillis

    fun closedLabel(nowMillis: Long): String = when {
        status == GoatBotProposalStatus.ACCEPTED -> "Accepted"
        status == GoatBotProposalStatus.DISMISSED -> "Dismissed"
        expiresAtMillis <= nowMillis -> "Expired"
        else -> "Awaiting review"
    }
}

object GoatBotProposalCopy {
    const val ACCEPT = "Accept"
    const val DISMISS = "Dismiss"
    const val INSTRUCTIONS = "Instructions"
    const val FAILURE_TITLE = "Couldn't resolve proposal"

    fun failure(detail: String) = "Couldn't resolve proposal: $detail"
}
