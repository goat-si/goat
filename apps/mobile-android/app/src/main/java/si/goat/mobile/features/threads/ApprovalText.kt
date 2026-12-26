package si.goat.mobile.features.threads

import org.json.JSONObject

/** The computer cuts a request's summary at this length (goat2-contracts limits.rs, NEEDS_YOU_SUMMARY_MAX_CHARS). An older one sets no mark. */
private const val SUMMARY_MAX_CHARS = 200

/** A newer one cuts at a space near the end and sets an ellipsis, so what is left can be shorter (attachments_requests.rs, cut_with_ellipsis). */
private const val MARKED_SUMMARY_MIN_CHARS = 100

/** The same for a context (REQUEST_CONTEXT_MAX_CHARS) and for a text in the list of the Inbox (DECISION_PROMPT_MAX_CHARS). */
private const val CONTEXT_MAX_CHARS = 4_000
private const val MARKED_CONTEXT_MIN_CHARS = 2_000
private const val MARK = "…"

/** Text for an approval that names nothing itself. */
internal const val APPROVAL_WITHOUT_TEXT = "Approval requested"

/** The log keeps the start and the end of a very long text and says what is missing between them (goat2-thread-store blob/fit.rs, head_and_tail). */
private val LEFT_OUT = Regex("""\n… \[\d+ bytes left out] …\n""")

/** [raw] as it came: the cut can leave a space at the end. Characters are counted as the computer does, and not in UTF-16 units. */
internal fun mayBeCutSummary(raw: String): Boolean = isCut(raw, SUMMARY_MAX_CHARS, MARKED_SUMMARY_MIN_CHARS)

internal fun hasLeftOutText(raw: String): Boolean = LEFT_OUT.containsMatchIn(raw)

private fun isCut(raw: String, max: Int, markedMin: Int): Boolean =
    raw.codePointCount(0, raw.length).let { it >= max || it >= markedMin && raw.trimEnd().endsWith(MARK) }

internal fun isContextCut(raw: String): Boolean = isCut(raw, CONTEXT_MAX_CHARS, MARKED_CONTEXT_MIN_CHARS)

/**
 * Whether [context] has all of the text that [summary] begins. Only a computer that marks its cut puts the whole text there, and always at the
 * beginning. An older one leaves the detail as the agent wrote it, which can repeat the start and go on in another way. Both as they came: other
 * white space is another command.
 */
internal fun contextHasAll(summary: String, context: String): Boolean {
    val marked = summary.trimEnd()
    if (!marked.endsWith(MARK) || !mayBeCutSummary(summary) || isContextCut(context)) return false
    val start = marked.removeSuffix(MARK).trimEnd()
    return start.isNotEmpty() && context.startsWith(start) && context.substring(start.length).isNotBlank()
}

/** The [summary] to show beside [context], or null when the context begins with all of it. A cut one is hidden only for the whole text. */
internal fun askedBeside(summary: String, context: String): String? {
    val asked = summary.trim().ifEmpty { return null }
    val said = context.trim()
    val isSaid = if (mayBeCutSummary(summary)) contextHasAll(summary, context) else said.startsWith(asked) && said.getOrNull(asked.length)?.isLetterOrDigit() != true
    return asked.takeUnless { isSaid }
}

internal val ProviderApprovalDecision.approves: Boolean
    get() = this != ProviderApprovalDecision.DECLINE && this != ProviderApprovalDecision.CANCEL

/**
 * Whether the end or the middle of what an approval asks for may be missing. All as the computer sent it. [prompt] is the text of the item and
 * blank without one.
 */
internal fun isApprovalTextCut(summary: String, context: String, prompt: String): Boolean = when {
    isContextCut(context) || hasLeftOutText(context) -> true
    prompt.isNotBlank() -> hasLeftOutText(prompt)
    else -> hasLeftOutText(summary) || mayBeCutSummary(summary) && !contextHasAll(summary, context)
}

/**
 * The approval a "request.opened" line asks for. The one of an engine has its text, its reason and its answers in an item of its own, and the
 * line then has only a summary. An agent's approval, and one outside a turn, is all in the line.
 */
internal fun JSONObject.openedApproval(id: String): PendingApproval {
    fun JSONObject.words(key: String) = if (isNull(key)) "" else optString(key, "")
    val item = optJSONObject("item")
    val summary = words("summary")
    val rawContext = words("context")
    val context = rawContext.trim()
    val rawPrompt = item?.words("prompt").orEmpty()
    val prompt = rawPrompt.trim()
    val details = (item ?: this).approvalDetails(id, context.ifEmpty { prompt.ifEmpty { summary.trim() } })
    // What an agent asks stands in the summary, and the context explains it. A newer computer puts all of a long summary in front of that.
    val asked = if (item == null && context.isNotEmpty()) askedBeside(summary, rawContext) else null
    val command = prompt.takeIf { it.isNotEmpty() && context.isNotEmpty() && it !in context }
    return details.copy(
        reason = listOfNotNull(details.reason ?: asked, command).distinct().joinToString("\n\n").ifEmpty { null },
        computerUseApp = details.computerUseApp ?: optJSONObject("computerUseApp")?.words("app")?.trim()?.ifEmpty { null },
        isSingleCall = details.isSingleCall || optJSONObject("codeCellApproval") != null,
        isItemMissing = item == null && words("itemId").isNotBlank(),
        isItemShortened = hasLeftOutText(rawPrompt) && words("itemId").isNotBlank(),
        hasOwnText = context.isNotEmpty(),
        isContextCut = isContextCut(rawContext) || hasLeftOutText(rawContext),
        isTextCut = isApprovalTextCut(summary, rawContext, rawPrompt),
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
        isItemMissing = false, isItemShortened = item.isItemShortened, hasOwnText = hasOwnText, isContextCut = isContextCut,
        isTextCut = isContextCut || if (itemText == null) isTextCut else hasLeftOutText(itemText),
    )
}

/** Two rows of one request: its line in the log and its item, in either order. */
internal fun InlineApprovalPayload.joinedRequest(next: InlineApprovalPayload): PendingApproval? {
    val mine = request ?: return next.request
    val theirs = next.request ?: return mine
    if (itemId != null && next.itemId != null && itemId != next.itemId) return theirs
    return when {
        // The whole item that was read stays when the log brings its short form again.
        theirs.isItemShortened && !mine.isItemMissing && !mine.isItemShortened -> mine
        mine.isItemShortened && !theirs.isItemMissing && !theirs.isItemShortened -> mine.withItem(theirs)
        mine.isItemMissing == theirs.isItemMissing -> theirs
        mine.isItemMissing -> mine.withItem(theirs)
        else -> theirs.withItem(mine)
    }
}
