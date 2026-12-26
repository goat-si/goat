package si.goat.mobile.features.threads.detail

import org.json.JSONObject
import si.goat.mobile.core.auth.CoreActionResult
import si.goat.mobile.core.models.GoatCoreClient
import si.goat.mobile.core.models.HostScopedThreadId
import si.goat.mobile.core.rpc.LiveGoatCoreClientProjections
import si.goat.mobile.features.bots.work.BotChatApprovalCodec
import si.goat.mobile.features.devtools.CoreValueResult
import si.goat.mobile.features.threads.PendingApproval
import si.goat.mobile.features.threads.codeCellApproval
import si.goat.mobile.features.threads.ThreadExtendedActionsClient

/** What became of a "yes" or "no" typed over an open approval. */
internal sealed interface TypedApprovalAnswer {
    data object Sent : TypedApprovalAnswer

    /** Chat cannot answer this card, only a tap can. */
    data object NeedsTap : TypedApprovalAnswer
    data object CardChanged : TypedApprovalAnswer
    data class Refused(val message: String) : TypedApprovalAnswer
}

/**
 * Web's rule (apps/web/src/requests/chatApproval.ts): one of a few exact words, alone in the message, answers the one open
 * request, if that is a plain approval on this computer. The host compares the content of the card with its own.
 */
internal object ThreadTypedApproval {
    private const val NEWEST = 9_007_199_254_740_991L
    private const val PAGE_LINES = 100

    suspend fun answer(
        coreClient: GoatCoreClient, threadKey: String, text: String, shown: PendingApproval, isStillOpen: () -> Boolean,
    ): TypedApprovalAnswer {
        val actions = coreClient as? ThreadExtendedActionsClient ?: return TypedApprovalAnswer.NeedsTap
        val environment = HostScopedThreadId.parse(threadKey).environmentId.ifBlank { null }
        val isRelayed = ThreadRequestWireParser.resolveFleetTransportAndMachine(coreClient, environment).second != null
        if (isRelayed || shown.computerUseApp != null || shown.isTextCut) return TypedApprovalAnswer.NeedsTap
        val read = callThreadHost(coreClient, threadKey, "read_page", JSONObject().put("before", NEWEST).put("limit", PAGE_LINES))
        val page = when (read) {
            is CoreValueResult.Failure -> return TypedApprovalAnswer.Refused(read.message)
            is CoreValueResult.Success -> read.value.toString()
        }
        val open = BotChatApprovalCodec.openRequests(page)
        if (open.none { it.optString("requestId") == shown.requestId }) return TypedApprovalAnswer.CardChanged
        val opened = open.singleOrNull() ?: return TypedApprovalAnswer.NeedsTap
        if (BotChatApprovalCodec.contentChanged(opened) || !isWhatIsShown(shown, opened, page)) return TypedApprovalAnswer.CardChanged
        val binding = BotChatApprovalCodec.binding(opened) ?: return TypedApprovalAnswer.NeedsTap
        if (!isStillOpen()) return TypedApprovalAnswer.CardChanged
        return when (val result = actions.sendChatApproval(threadKey, text, binding)) {
            CoreActionResult.Accepted -> TypedApprovalAnswer.Sent
            is CoreActionResult.QueuedOffline -> TypedApprovalAnswer.Refused(result.message)
            is CoreActionResult.Unavailable -> TypedApprovalAnswer.Refused(result.reason)
            // A computer that does not know typed answers yet.
            is CoreActionResult.Rejected -> if (result.reason == "invalid_params") TypedApprovalAnswer.NeedsTap else TypedApprovalAnswer.Refused(result.message)
        }
    }

    /** The card draws the request's own text or, for an engine's request, the one of its item. */
    private fun isWhatIsShown(shown: PendingApproval, opened: JSONObject, page: String): Boolean {
        if (opened.codeCellApproval() != shown.codeCell) return false
        val item = opened.optJSONObject("item")
        val parsed = LiveGoatCoreClientProjections.parseThreadPage(page).items.firstOrNull { it.approval?.approvalId == shown.requestId }?.approval
        val texts = listOf(opened.optString("context"), opened.optString("summary"), item?.optString("prompt"), item?.optString("detail"), parsed?.request?.detail, parsed?.command)
        val detail = shown.detail?.trim().orEmpty()
        return detail.isEmpty() || texts.any { it?.trim() == detail }
    }
}
