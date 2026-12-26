package si.goat.mobile.features.threads

import org.json.JSONObject

/** The computer cuts a request's summary at this length and sets no mark (goat2-contracts limits.rs, NEEDS_YOU_SUMMARY_MAX_CHARS). */
private const val SUMMARY_MAX_CHARS = 200

/** Text for an approval that names nothing itself. */
internal const val APPROVAL_WITHOUT_TEXT = "Approval requested"

/** [raw] as it came: the cut can leave a space at the end. */
internal fun mayBeCutSummary(raw: String): Boolean = raw.codePointCount(0, raw.length) >= SUMMARY_MAX_CHARS

internal val ProviderApprovalDecision.approves: Boolean
    get() = this != ProviderApprovalDecision.DECLINE && this != ProviderApprovalDecision.CANCEL

/**
 * The approval a "request.opened" line asks for. The one of an engine has its text, its reason and its answers in an item of its own, and the
 * line then has only a summary. An agent's approval, and one outside a turn, is all in the line.
 */
internal fun JSONObject.openedApproval(id: String): PendingApproval {
    fun JSONObject.words(key: String) = if (isNull(key)) "" else optString(key, "")
    val item = optJSONObject("item")
    val summary = words("summary")
    val context = words("context").trim()
    val prompt = item?.words("prompt").orEmpty().trim()
    val details = (item ?: this).approvalDetails(id, context.ifEmpty { prompt.ifEmpty { summary.trim() } })
    // What an agent asks stands in the summary, and the context explains it. A newer computer repeats a long summary there.
    val asked = summary.trim().takeIf { item == null && context.isNotEmpty() && words("origin") == "agent" && it.removeSuffix("…") !in context }
    return details.copy(
        reason = details.reason ?: asked,
        computerUseApp = details.computerUseApp ?: optJSONObject("computerUseApp")?.words("app")?.trim()?.ifEmpty { null },
        isSingleCall = details.isSingleCall || optJSONObject("codeCellApproval") != null,
        isItemMissing = item == null && words("itemId").isNotBlank(),
        hasOwnText = context.isNotEmpty(),
        isTextCut = mayBeCutSummary(summary) && (asked != null || details.detail == summary.trim() && context.isEmpty() && prompt.isEmpty()),
    )
}

/** This request, which came without its item, with that [item]. */
internal fun PendingApproval.withItem(item: PendingApproval): PendingApproval {
    val itemText = item.detail?.takeIf { it.isNotBlank() && it != APPROVAL_WITHOUT_TEXT }
    val shown = if (hasOwnText) detail else itemText ?: detail
    return item.copy(
        requestId = requestId, detail = shown, appName = appName?.takeIf(String::isNotBlank) ?: item.appName,
        reason = listOf(item.reason, itemText).filter { !it.isNullOrBlank() && it != shown }.distinct().joinToString("\n\n").ifEmpty { null },
        responseCapability = if (responseCapability == RequestResponseCapability.LIVE) item.responseCapability else responseCapability,
        computerUseApp = computerUseApp ?: item.computerUseApp, isSingleCall = isSingleCall || item.isSingleCall,
        isItemMissing = false, hasOwnText = hasOwnText, isTextCut = isTextCut && itemText == null,
    )
}

/** Two rows of one request: its line in the log and its item, in either order. */
internal fun InlineApprovalPayload.joinedRequest(next: InlineApprovalPayload): PendingApproval? {
    val mine = request ?: return next.request
    val theirs = next.request ?: return mine
    if (itemId != null && next.itemId != null && itemId != next.itemId) return theirs
    return when {
        mine.isItemMissing == theirs.isItemMissing -> theirs
        mine.isItemMissing -> mine.withItem(theirs)
        else -> theirs.withItem(mine)
    }
}
